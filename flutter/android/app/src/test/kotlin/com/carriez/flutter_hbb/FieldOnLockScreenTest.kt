package com.carriez.flutter_hbb

private const val SYSTEM = "com.android.systemui"

private fun FieldOnLockScreen.begins(app: String, isLocked: Boolean, id: Int = 7, isPassword: Boolean = false, goesOn: Boolean = false) =
    begins(app, id, isPassword, goesOn, isLocked)

private fun FieldOnLockScreen.isInFront() = isInFront { true }

/** Input Control has seen a field before this one. */
private fun known() = FieldOnLockScreen().apply { begins("launcher", isLocked = false) }

private val cases = mapOf<String, () -> Unit>(
    "a phone that was locked in the middle of a text takes the PIN" to {
        val field = known()
        for (app in listOf("messages", SYSTEM)) {
            // The second one is a reply in the notifications.
            field.begins(app, isLocked = false)
            check(!field.isInFront()) { app }
            field.begins(app, isLocked = true, goesOn = true)
            check(!field.isInFront()) { "$app says that its field goes on" }
        }
    },
    "the lock screen asks for a password" to {
        for (field in listOf(FieldOnLockScreen(), known())) {
            field.begins("messages", isLocked = false, isPassword = true)
            check(!field.isInFront()) { "a password of an app is none of the lock screen" }
            field.begins(SYSTEM, isLocked = true, isPassword = true)
            check(field.isInFront { error("nobody has to ask it") })
        }
        // Input Control comes back after a crash, and the field is there already.
        val field = FieldOnLockScreen()
        field.begins(SYSTEM, isLocked = true, isPassword = true)
        check(field.isInFront())
    },
    "an app above the lock screen gets text until it has left" to {
        val field = known()
        field.begins("dialer", isLocked = true)
        repeat(3) { check(field.isInFront()) }
        field.begins("dialer", isLocked = true, goesOn = true)
        check(field.isInFront())
        var asked = 0
        repeat(3) { check(!field.isInFront { asked++; false }) }
        check(asked == 1) { "it could take two seconds for each key" }
    },
    "a field of the last lock screen is none of the next one" to {
        val field = known()
        for (isPassword in listOf(true, false, true)) {
            field.begins(SYSTEM, isLocked = true, isPassword = isPassword)
            check(field.isInFront())
            field.unlocked()
            check(!field.isInFront()) { "somebody has chosen a PIN instead of his password" }
            field.begins(SYSTEM, isLocked = true, isPassword = isPassword, goesOn = true)
            check(field.isInFront() == isPassword) { "the lock screen asks for the password again" }
            field.unlocked()
        }
    },
    "another field of the same window counts for itself" to {
        val field = known()
        field.begins("messages", isLocked = false)
        field.begins("messages", isLocked = true, id = 8, goesOn = true)
        check(field.isInFront())
    },
    "a field that is older than Input Control gets nothing" to {
        val field = FieldOnLockScreen()
        check(!field.isInFront())
        field.begins("messages", isLocked = true)
        check(!field.isInFront())
        field.begins("dialer", isLocked = true)
        check(field.isInFront())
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
