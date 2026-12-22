package com.carriez.flutter_hbb

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import java.io.File
import java.io.RandomAccessFile
import java.security.KeyStore
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The value of [BeforeUnlock] in its [file], wrapped with a key of the Android key store.
 *
 * It is revoked before any other password is stored. So a value that is still there belongs to the password in
 * force, and nothing deletes it only because something cannot be read at the moment. Otherwise one failure of
 * the key store would keep the owner out.
 */
internal class BeforeUnlockValue(private val file: File) {
    private companion object {
        const val TAG = "BeforeUnlock"
        const val KEY_STORE = "AndroidKeyStore"
        const val KEY_ALIAS = "rustdesk_before_unlock_v1"
        const val CIPHER = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128

        /** In place of the value: a person has stopped the service. */
        val STOPPED = byteArrayOf(0)
    }

    /** [value] is null if there is none that could ever be used. While the key store fails, that is not known. */
    class Stored(val value: ByteArray?, val isKnown: Boolean)

    val exists: Boolean
        get() = file.length() > STOPPED.size

    val isStopped: Boolean
        get() = file.length() == STOPPED.size.toLong()

    val changedAt: Long
        get() = file.lastModified()

    fun load(): Stored {
        if (!exists) {
            return Stored(null, isKnown = true)
        }
        var value: ByteArray? = null
        var isKeyMissing = false
        val isRead = attempt("read the value") {
            // Android 11 also says that there is no key when the key store ends during the question. So this
            // counts only if it stays so. Then the value was revoked, and the power failed before the file
            // was empty.
            val key = keyStore().getKey(KEY_ALIAS, null) as? SecretKey
            isKeyMissing = key == null
            value = read(checkNotNull(key) { "there is no key" })
        }
        return Stored(value, isKnown = isRead || isKeyMissing)
    }

    /** [wanted] is the value of the present password, empty without a password, or null if it cannot be read now. */
    fun match(wanted: ByteArray?) {
        if (wanted == null) {
            Log.e(TAG, "The password cannot be read now. Its value for the time before the first unlocking stays")
            return
        }
        if (wanted.isEmpty()) {
            revoke()
            return
        }
        val stored = load()
        // One that cannot be read gets a new key, too: its own may be broken for good. If the key store
        // fails altogether, storing changes nothing.
        if (!wanted.contentEquals(stored.value) && (!stored.isKnown || revoke())) {
            store(wanted)
        }
        stored.value?.fill(0)
    }

    /** Afterwards nobody can use the stored value any more. Each of the two steps is enough for that. */
    fun revoke(): Boolean {
        // Not containsAlias: when the key store fails, that says that there is no key.
        val isKeyGone = attempt("delete the key") { keyStore().deleteEntry(KEY_ALIAS) }
        val isFileEmpty = attempt("empty the file") {
            if (exists) {
                write(ByteArray(0))
            }
        }
        return isKeyGone || isFileEmpty
    }

    fun noteStop() = attempt("note that the service was stopped") { write(STOPPED) }

    fun noteStart() = attempt("note that the service was started") { write(ByteArray(0)) }

    private fun store(value: ByteArray) = attempt("store the value") {
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.ENCRYPT_MODE, createKey())
        val wrapped = cipher.doFinal(value)
        check(cipher.iv.size == IV_BYTES)
        write(cipher.iv + wrapped)
    }

    private fun read(key: SecretKey): ByteArray? {
        val content = file.readBytes()
        val cipher = Cipher.getInstance(CIPHER)
        return try {
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, content, 0, IV_BYTES))
            cipher.doFinal(content, IV_BYTES, content.size - IV_BYTES)
        } catch (e: AEADBadTagException) {
            Log.e(TAG, "The value for the time before the first unlocking is damaged", e)
            null
        }
    }

    private fun attempt(what: String, action: () -> Unit): Boolean = KeyStorePatience.ask {
        try {
            action()
            true
        } catch (e: Exception) {
            Log.e(TAG, "For the time before the first unlocking: could not $what", e)
            false
        }
    }

    /**
     * Overwrites the file in place and waits for the disk. A file that is deleted or replaced can come
     * back when the power fails, and SharedPreferences may not wait for the disk from Android 16 on.
     */
    private fun write(content: ByteArray) {
        RandomAccessFile(file, "rw").use {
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
}
