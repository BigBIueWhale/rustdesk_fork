package com.carriez.flutter_hbb

import android.security.keystore.Phone
import android.util.Log
import java.io.File
import java.security.Security

private val PASSWORD = "the value of the password".toByteArray()
private val OTHER = "the value of another password".toByteArray()
private val NONE = ByteArray(0)
private const val ALWAYS = Int.MAX_VALUE

private fun BeforeUnlockValue.holds(value: ByteArray?): Boolean =
    load().let { it.isKnown && if (value == null) it.value == null else value.contentEquals(it.value) }

private val cases = mapOf<String, (File, BeforeUnlockValue) -> Unit>(
    "the value of the password, and only wrapped" to { file, entry ->
        check(!entry.exists && entry.holds(null))
        entry.match(PASSWORD)
        check(entry.exists && entry.holds(PASSWORD))
        check(!String(file.readBytes(), Charsets.ISO_8859_1).contains(String(PASSWORD))) { "saved unprotected" }
        val content = file.readBytes()
        entry.match(PASSWORD)
        check(file.readBytes().contentEquals(content)) { "written without need" }
        entry.match(OTHER)
        check(entry.holds(OTHER))
    },
    "no password, no value" to { _, entry ->
        entry.match(PASSWORD)
        entry.match(NONE)
        check(!entry.exists && entry.holds(null) && Phone.keys.isEmpty())
    },
    "a password that cannot be read now" to { _, entry ->
        entry.match(PASSWORD)
        entry.match(null)
        check(entry.holds(PASSWORD)) { "the owner cannot come in after the next restart" }
    },
    "the key store fails for a moment" to { _, entry ->
        for (failures in 1..KeyStorePatience.pauses.size) {
            Phone.failures = failures
            entry.match(PASSWORD)
            check(entry.holds(PASSWORD)) { "after $failures failures while writing" }
            Phone.failures = failures
            check(entry.holds(PASSWORD)) { "after $failures failures while reading" }
            entry.revoke()
        }
    },
    "the key store does not answer at all" to { file, entry ->
        entry.match(PASSWORD)
        val content = file.readBytes()
        Phone.failures = ALWAYS
        check(entry.load().let { it.value == null && !it.isKnown }) { "taken for no value" }
        entry.match(PASSWORD)
        entry.match(null)
        check(file.readBytes().contentEquals(content))
        Phone.failures = 0
        check(entry.holds(PASSWORD))
    },
    "only the key of the value is broken, and for good" to { _, entry ->
        entry.match(PASSWORD)
        Phone.broken += Phone.keys.values
        check(!entry.load().isKnown)
        entry.match(null)
        check(!entry.load().isKnown)
        entry.match(PASSWORD)
        check(entry.holds(PASSWORD)) { "the phone stays closed after every restart until somebody enters the PIN" }
        Phone.broken += Phone.keys.values
        entry.match(OTHER)
        check(entry.holds(OTHER))
        Phone.broken += Phone.keys.values
        entry.match(NONE)
        check(!entry.exists && entry.holds(null))
    },
    "the password is changed while the key store does not answer, and asked for again later" to { _, entry ->
        entry.match(PASSWORD)
        Phone.failures = ALWAYS
        check(entry.revoke())
        entry.match(OTHER)
        check(!entry.exists)
        Phone.failures = 0
        entry.match(OTHER)
        check(entry.holds(OTHER))
    },
    "Android 11 says that there is no key, because the key store ended just then" to { _, entry ->
        entry.match(PASSWORD)
        for (times in 1..KeyStorePatience.pauses.size) {
            Phone.falselyMissing = times
            check(entry.holds(PASSWORD)) { "believed after $times times" }
        }
    },
    "a password is revoked while the key store does not answer" to { file, entry ->
        entry.match(PASSWORD)
        Phone.failures = ALWAYS
        check(entry.revoke() && !entry.exists) { "the file alone is enough" }
        Phone.failures = 0
        entry.match(PASSWORD)
        val folder = file.parentFile!!
        // Neither the key nor the file can be changed now. Then no new password may be stored.
        val content = file.readBytes()
        check(file.delete() && file.mkdir() && File(file, "in the way").createNewFile())
        Phone.failures = ALWAYS
        if (file.length() > 1) {
            check(!entry.revoke()) { "claims what is not so" }
        }
        Phone.failures = 0
        check(file.deleteRecursively() && folder.isDirectory)
        file.writeBytes(content)
        check(entry.holds(PASSWORD))
    },
    "the power fails between the two steps of revoking" to { file, entry ->
        entry.match(PASSWORD)
        Phone.keys.clear()
        check(entry.holds(null)) { "waits for a key that never comes back" }
        entry.match(OTHER)
        check(entry.holds(OTHER) && file.length() > 0)
    },
    "a damaged file" to { file, entry ->
        entry.match(PASSWORD)
        file.writeBytes(file.readBytes().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() })
        check(entry.holds(null))
        entry.match(PASSWORD)
        check(entry.holds(PASSWORD))
    },
    "a person has stopped the service" to { _, entry ->
        entry.match(PASSWORD)
        entry.revoke()
        entry.noteStop()
        check(entry.isStopped && !entry.exists && entry.holds(null))
        entry.noteStart()
        check(!entry.isStopped && !entry.exists)
    },
)

fun main() {
    Security.addProvider(Phone())
    KeyStorePatience.pauses = KeyStorePatience.pauses.map { 0L }
    val folder = File(System.getProperty("java.io.tmpdir"), "before-unlock").also { it.mkdirs() }
    for ((name, case) in cases) {
        Phone.keys.clear()
        Phone.failures = 0
        Phone.falselyMissing = 0
        Phone.broken.clear()
        Log.lines.clear()
        val file = File(folder, "before_unlock").also { it.delete() }
        try {
            case(file, BeforeUnlockValue(file))
        } catch (error: Throwable) {
            throw AssertionError("$name\n${Log.lines.joinToString("\n")}", error)
        }
    }
    println("ANDROID_BEFORE_UNLOCK_VALUE_TEST=pass cases=${cases.size}")
}
