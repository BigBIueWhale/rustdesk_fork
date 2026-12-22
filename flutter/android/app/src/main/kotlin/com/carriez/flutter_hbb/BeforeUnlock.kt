package com.carriez.flutter_hbb

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Process
import android.os.UserManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import ffi.FFI
import java.io.File
import java.io.RandomAccessFile
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * After a restart Android keeps the data of the apps closed until somebody enters the PIN. The owner
 * may be far away, so the phone can already be controlled then (R-D7a).
 *
 * For that, one value lies where the PIN does not protect it: the one with which this phone checks its
 * password. A key of the Android key store wraps it, so it is of use only on this phone. The settings,
 * the passwords for other computers and everything else stay closed. A process that starts before the
 * PIN knows none of them and only lets itself be controlled. It ends with the first unlocking, and the
 * complete app starts in its place.
 *
 * A former password must never be valid again, also if the power fails at any moment. So the value goes
 * before a new password is stored, and with Stop, and the file is synchronized each time.
 */
internal object BeforeUnlock {
    private const val TAG = "BeforeUnlock"
    private const val FILE = "before_unlock"
    private const val KEY_STORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "rustdesk_before_unlock_v1"
    private const val CIPHER = "AES/GCM/NoPadding"
    private const val IV_BYTES = 12
    private const val TAG_BITS = 128
    private const val STORAGE_KEY_BYTES = 32

    /** In place of the value: a person has stopped the service. */
    private val STOPPED = byteArrayOf(0)

    /** Whether this process started before the first unlocking. */
    @Volatile
    var isActive = false
        private set

    private var passwordChanges = 0

    fun isNow(context: Context): Boolean =
        !context.getSystemService(UserManager::class.java).isUserUnlocked

    /** Whether the phone shall be reachable now. */
    fun isPrepared(context: Context): Boolean = file(context).length() > STOPPED.size

    /** Whether the service was started and not stopped since. A value without its key does not count. */
    @Synchronized
    fun hasValue(context: Context): Boolean = load(context)?.also { it.fill(0) } != null

    /** When that was decided last. */
    fun changedAt(context: Context): Long = file(context).lastModified()

    fun start(application: Application) {
        isActive = true
        val end = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = endProcess()
        }
        application.registerReceiver(end, IntentFilter(Intent.ACTION_USER_UNLOCKED))
        if (!isNow(application)) {
            endProcess()
        }
        // Rust gets an empty directory and a key that nobody stores.
        deleteDirectory(application)
        val key = ByteArray(STORAGE_KEY_BYTES).also { SecureRandom().nextBytes(it) }
        val value = load(application) ?: ByteArray(0)
        if (!FFI.setMobileAtRestStorageKey(key) || !FFI.onAppStart(unprotected(application)) ||
            !FFI.startBeforeUnlock(value)
        ) {
            Log.e(TAG, "This phone cannot be controlled before it is unlocked")
        }
        value.fill(0)
    }

    /** What a process before the first unlocking has written is of no use afterwards. */
    fun deleteDirectory(context: Context) {
        if (!unprotected(context).getDir("flutter", Context.MODE_PRIVATE).deleteRecursively()) {
            Log.w(TAG, "Could not delete the directory of the time before the first unlocking")
        }
    }

    // The services and the broadcast after the start of the phone bring the app back at once.
    private fun endProcess() {
        Log.i(TAG, "The phone is unlocked. The complete app takes over")
        Process.killProcess(Process.myPid())
    }

    /** A person has stopped the service. That holds until a person starts it again. */
    @Synchronized
    fun serviceStopped(context: Context) {
        revoke(context)
        attempt("note that the service was stopped") { write(context, STOPPED) }
    }

    fun wasStopped(context: Context): Boolean = file(context).length() == STOPPED.size.toLong()

    @Synchronized
    fun serviceRuns(context: Context) {
        if (wasStopped(context)) {
            attempt("note that the service was started") { write(context, ByteArray(0)) }
        }
        update(context)
    }

    /**
     * A new password is about to be stored. Returns whether the value of the present one is gone. Call
     * [passwordChanged] afterwards in any case.
     */
    @Synchronized
    fun passwordChanges(context: Context): Boolean {
        passwordChanges += 1
        return revoke(context)
    }

    @Synchronized
    fun passwordChanged(context: Context) {
        passwordChanges -= 1
        update(context)
    }

    /** Makes the value match the password and the wish to be reachable. */
    @Synchronized
    fun update(context: Context) {
        if (passwordChanges > 0) {
            // The password that could be read now may be the former one in a moment.
            return
        }
        val value = if (ServiceKeeper.wasStarted(context)) FFI.passwordValue() else null
        val stored = load(context)
        if (value == null) {
            revoke(context)
        } else if (!value.contentEquals(stored) && revoke(context)) {
            store(context, value)
        }
        value?.fill(0)
        stored?.fill(0)
    }

    /** Afterwards nobody can use the stored value any more. Each of the two steps is enough for that. */
    private fun revoke(context: Context): Boolean {
        val isKeyGone = attempt("delete the key") {
            val keyStore = keyStore()
            if (keyStore.containsAlias(KEY_ALIAS)) {
                keyStore.deleteEntry(KEY_ALIAS)
            }
        }
        val isFileEmpty = attempt("empty the file") {
            if (isPrepared(context)) {
                write(context, ByteArray(0))
            }
        }
        return isKeyGone || isFileEmpty
    }

    private fun store(context: Context, value: ByteArray) = attempt("store the value") {
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.ENCRYPT_MODE, createKey())
        val wrapped = cipher.doFinal(value)
        check(cipher.iv.size == IV_BYTES)
        write(context, cipher.iv + wrapped)
    }

    private fun load(context: Context): ByteArray? {
        var value: ByteArray? = null
        if (isPrepared(context)) {
            attempt("read the value") {
                val content = file(context).readBytes()
                val cipher = Cipher.getInstance(CIPHER)
                val key = keyStore().getKey(KEY_ALIAS, null) as? SecretKey
                cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, content, 0, IV_BYTES))
                value = cipher.doFinal(content, IV_BYTES, content.size - IV_BYTES)
            }
        }
        return value
    }

    private fun attempt(what: String, action: () -> Unit): Boolean =
        try {
            action()
            true
        } catch (e: Exception) {
            Log.e(TAG, "For the time before the first unlocking: could not $what", e)
            false
        }

    /**
     * Overwrites the file in place and waits for the disk. A file that is deleted or replaced can come
     * back when the power fails, and SharedPreferences may not wait for the disk from Android 16 on.
     */
    private fun write(context: Context, content: ByteArray) {
        RandomAccessFile(file(context), "rw").use {
            it.setLength(0)
            it.write(content)
            it.fd.sync()
        }
    }

    private fun keyStore() = KeyStore.getInstance(KEY_STORE).apply { load(null) }

    /** A new key for each value. It takes the place of the former one. */
    private fun createKey(): SecretKey {
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(KEY_ALIAS, purposes)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            // It has to work before anybody has unlocked the phone.
            .setUserAuthenticationRequired(false)
            .setUnlockedDeviceRequired(false)
            .build()
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEY_STORE)
        generator.init(spec)
        return generator.generateKey()
    }

    private fun file(context: Context) = File(unprotected(context).filesDir, FILE)

    /** The storage that Android opens before anybody has entered the PIN. */
    private fun unprotected(context: Context): Context =
        context.createDeviceProtectedStorageContext()
}
