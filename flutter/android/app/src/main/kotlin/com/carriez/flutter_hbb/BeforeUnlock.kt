package com.carriez.flutter_hbb

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.os.Process
import android.os.UserManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import ffi.FFI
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
 */
internal object BeforeUnlock {
    private const val TAG = "BeforeUnlock"
    private const val PREFERENCES = "before_unlock"
    private const val KEY_VALUE = "value"
    private const val KEY_IV = "iv"
    private const val KEY_STORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "rustdesk_before_unlock_v1"
    private const val CIPHER = "AES/GCM/NoPadding"
    private const val TAG_BITS = 128
    private const val STORAGE_KEY_BYTES = 32

    /** Whether this process started before the first unlocking. */
    @Volatile
    var isActive = false
        private set

    fun isNow(context: Context): Boolean =
        !context.getSystemService(UserManager::class.java).isUserUnlocked

    /** Whether the phone shall be reachable now. Nothing is stored after Stop. */
    fun isPrepared(context: Context): Boolean = preferences(context).contains(KEY_VALUE)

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

    /** Call this when the password or the wish to be reachable has changed. */
    @Synchronized
    fun update(context: Context) {
        val value = if (ServiceKeeper.shouldRun(context)) FFI.passwordValue() else null
        val stored = load(context)
        if (value == null || !value.contentEquals(stored)) {
            replace(context, value)
        }
        value?.fill(0)
        stored?.fill(0)
    }

    private fun replace(context: Context, value: ByteArray?) {
        // The old password must not be valid any more, also if the disk has no room for the new value.
        if (!unprotected(context).deleteSharedPreferences(PREFERENCES)) {
            Log.e(TAG, "Could not delete the value for the time before the first unlocking")
        }
        if (value != null) {
            store(context, value)
        }
    }

    private fun store(context: Context, value: ByteArray) {
        try {
            val cipher = Cipher.getInstance(CIPHER)
            cipher.init(Cipher.ENCRYPT_MODE, key() ?: createKey())
            val wrapped = cipher.doFinal(value)
            val isStored = preferences(context).edit()
                .putString(KEY_VALUE, Base64.encodeToString(wrapped, Base64.NO_WRAP))
                .putString(KEY_IV, Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
                .commit()
            check(isStored) { "no room on the disk" }
        } catch (e: Exception) {
            Log.e(TAG, "This phone will not be reachable before it is unlocked", e)
        }
    }

    private fun load(context: Context): ByteArray? {
        val preferences = preferences(context)
        val wrapped = preferences.getString(KEY_VALUE, null) ?: return null
        val iv = preferences.getString(KEY_IV, null) ?: return null
        return try {
            val cipher = Cipher.getInstance(CIPHER)
            val spec = GCMParameterSpec(TAG_BITS, Base64.decode(iv, Base64.NO_WRAP))
            cipher.init(Cipher.DECRYPT_MODE, key(), spec)
            cipher.doFinal(Base64.decode(wrapped, Base64.NO_WRAP))
        } catch (e: Exception) {
            Log.e(TAG, "Could not read the value for the time before the first unlocking", e)
            null
        }
    }

    private fun key(): SecretKey? =
        KeyStore.getInstance(KEY_STORE).apply { load(null) }.getKey(KEY_ALIAS, null) as? SecretKey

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

    private fun preferences(context: Context): SharedPreferences =
        unprotected(context).getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    /** The storage that Android opens before anybody has entered the PIN. */
    private fun unprotected(context: Context): Context =
        context.createDeviceProtectedStorageContext()
}
