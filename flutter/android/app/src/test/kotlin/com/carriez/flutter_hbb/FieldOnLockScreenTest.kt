package com.carriez.flutter_hbb

private const val SYSTEM = "com.android.systemui"
private const val PIN = "2580"

private fun FieldOnLockScreen.begins(app: String, isLocked: Boolean, id: Int = 7, isPassword: Boolean = false, goesOn: Boolean = false) =
    begins(app, id, isPassword, goesOn, isLocked)

/** Each character by itself, as from a keyboard, and Enter. */
private fun FieldOnLockScreen.takesPin(at: Long = 0) = PIN.any { takes(it.toString(), at) } || takes(PIN, at) || takes(null, at)

private fun FieldOnLockScreen.takesAll(text: String, at: Long = 0) = text.all { takes(it.toString(), at) }

/** Input Control has seen a field before this one. */
private fun known() = FieldOnLockScreen().apply { begins("launcher", isLocked = false) }

private val cases = mapOf<String, () -> Unit>(
    "a phone that was locked in the middle of a text takes the PIN" to {
        val field = known()
        for (app in listOf("messages", SYSTEM)) {
            // The second one is a reply in the notifications.
            field.begins(app, isLocked = false)
            check(!field.takesPin() && !field.takesAll("abc")) { app }
            field.begins(app, isLocked = true, goesOn = true)
            check(!field.takesPin() && !field.takesAll("abc")) { "$app says that its field goes on" }
        }
    },
    "the lock screen asks for a password" to {
        for (field in listOf(FieldOnLockScreen(), known())) {
            field.begins("messages", isLocked = false, isPassword = true)
            check(!field.asksForPassword && !field.takesPin()) { "a password of an app is none of the lock screen" }
            field.begins(SYSTEM, isLocked = true, isPassword = true)
            check(field.asksForPassword && field.takesAll("5fern moss") && field.takes(null, 0))
        }
    },
    "a field from before the screen went off is none of this lock screen" to {
        val field = known()
        for (isPassword in listOf(true, false)) {
            // Android reports the field of an app that comes to the front while the lock screen still goes away.
            field.begins(if (isPassword) SYSTEM else "messages", isLocked = true, isPassword = isPassword)
            field.takesAll("abc")
            field.isOver()
            check(!field.takesPin() && !field.takesAll("abc")) { "somebody has chosen a PIN instead of his password" }
        }
        field.begins(SYSTEM, isLocked = true, isPassword = true, goesOn = true)
        check(field.takesAll("abc")) { "it asks for the password again" }
    },
    "an app above the lock screen gets text, and no PIN when it has left" to {
        val field = known()
        field.begins("dialer", isLocked = true)
        check(!field.takesPin()) { "nobody has written there yet" }
        check(field.takesAll("over the lock 12") && field.takes(null, 0))
        // Somebody leaves it with a button, a swipe or a tap, and Android says nothing of that.
        field.touched()
        check(!field.takesPin())
        check(field.takesAll("on 3"))
        check(!field.takesPin(at = 5_000)) { "it has closed by itself" }
        field.begins("dialer", isLocked = true, goesOn = true)
        check(!field.takesPin(at = 5_000))
    },
    "another field of the same window counts for itself" to {
        val field = known()
        field.begins("messages", isLocked = false)
        field.begins("messages", isLocked = true, id = 8, goesOn = true)
        check(field.takesAll("abc 1"))
        field.begins("messages", isLocked = true, id = 9, goesOn = true)
        check(!field.takesPin())
    },
    "a field that is older than Input Control gets nothing" to {
        val field = FieldOnLockScreen()
        check(!field.takesAll("abc"))
        field.begins("messages", isLocked = true)
        check(!field.takesAll("abc") && !field.takesPin())
        field.begins("dialer", isLocked = true)
        check(field.takesAll("abc"))
    },
)

fun main() {
    for ((name, case) in cases) {
        try {
            case()
        } catch (error: Throwable) {
            throw AssertionError(name, error)
        }
    }
    println("ANDROID_FIELD_ON_LOCK_SCREEN_TEST=pass cases=${cases.size}")
}
