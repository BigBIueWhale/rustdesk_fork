package com.carriez.flutter_hbb

import android.content.Context
import android.security.keystore.Phone
import android.security.keystore.StrongBoxUnavailableException
import android.util.Log
import java.security.KeyPairGenerator
import java.security.ProviderException
import java.security.Security
import java.util.Base64
import javax.crypto.SecretKey

private const val ALIAS = "rustdesk_mobile_at_rest_wrapping_v1"
private const val CIPHERTEXT = "storage_key_ciphertext_v1"
private const val IV = "storage_key_iv_v1"

private fun Context.key() = MobileAtRestStorageKey.getOrCreate(this)

/** No key now, and nothing lost: what the app has saved can still be read when the cause is gone. */
private fun Context.refuses(why: String) {
    val stored = preferences.stored
    val keys = Phone.keys.toMap()
    check(key() == null) { "got a key: $why" }
    check(preferences.stored == stored && Phone.keys == keys) { "changed something: $why" }
}

private val cases = mapOf<String, (Context) -> Unit>(
    "the first start makes a key, and every later one gets the same" to { phone ->
        val key = phone.key()!!
        val stored = phone.preferences.stored
        check(key.size == 32 && key.any { it != 0.toByte() } && stored.keys == setOf(CIPHERTEXT, IV))
        check(stored.values.none { Base64.getDecoder().decode(it).toList().windowed(32).contains(key.toList()) }) { "saved unprotected" }
        repeat(3) { check(phone.key().contentEquals(key) && phone.preferences.stored == stored) }
        check(!Context().also { Phone.keys.clear() }.key().contentEquals(key)) { "two phones have the same key" }
    },
    "half of what was saved" to { phone ->
        phone.key()
        val stored = phone.preferences.stored
        for (left in listOf(CIPHERTEXT, IV)) {
            phone.preferences.stored = stored.filterKeys { it == left }
            phone.refuses("only $left")
            Phone.keys.clear()
            phone.refuses("only $left, without a key of the phone")
        }
    },
    "the phone has lost its key" to { phone ->
        phone.key()
        Phone.keys.clear()
        phone.refuses("a new key could not read what is saved")
    },
    "another key under the same name" to { phone ->
        Phone.keys[ALIAS] = KeyPairGenerator.getInstance("RSA").generateKeyPair().private
        phone.refuses("not a key for this")
    },
    "a damaged record" to { phone ->
        val key = phone.key()!!
        val stored = phone.preferences.stored
        for (name in stored.keys) {
            val bytes = Base64.getDecoder().decode(stored.getValue(name))
            bytes[0] = (bytes[0].toInt() xor 1).toByte()
            for (damaged in listOf(Base64.getEncoder().encodeToString(bytes), "", "?")) {
                phone.preferences.stored = stored + (name to damaged)
                phone.refuses("$name is '$damaged'")
            }
        }
        phone.preferences.stored = stored
        check(phone.key().contentEquals(key))
    },
    "the phone does not let us use its key for a while" to { phone ->
        val key = phone.key()!!
        val real = Phone.keys.getValue(ALIAS)
        Phone.keys[ALIAS] = object : SecretKey {
            override fun getAlgorithm() = "AES"
            override fun getFormat() = null
            override fun getEncoded() = null
        }
        phone.refuses("the key cannot be used")
        Phone.keys[ALIAS] = real
        check(phone.key().contentEquals(key))
    },
    "the separate security chip is used where there is one" to { phone ->
        check(phone.key() != null && Phone.lastWasStrongBox)
    },
    "a phone without that chip" to { phone ->
        Phone.strongBoxError = StrongBoxUnavailableException()
        check(phone.key() != null && !Phone.lastWasStrongBox)
    },
    "the chip fails" to { phone ->
        Phone.strongBoxError = ProviderException("busy")
        phone.refuses("a weaker key was made without need")
        Phone.strongBoxError = null
        check(phone.key() != null)
    },
    "the record cannot be saved" to { phone ->
        phone.preferences.full = true
        check(phone.key() == null) { "this key would be lost at the next start" }
    },
)

fun main() {
    Security.addProvider(Phone())
    for ((name, case) in cases) {
        Phone.keys.clear()
        Phone.strongBoxError = null
        Log.lines.clear()
        try {
            case(Context())
        } catch (error: Throwable) {
            throw AssertionError("$name\n${Log.lines.joinToString("\n")}", error)
        }
    }
    println("ANDROID_STORAGE_KEY_TEST=pass cases=${cases.size}")
}
