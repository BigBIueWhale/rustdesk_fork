package com.carriez.flutter_hbb

/**
 * Whether typed text belongs into the text field that Android offers while the phone is locked. When a phone is locked in the middle
 * of a text, Android goes on offering the field of the app behind the lock screen. Whoever types his PIN then would get nowhere.
 */
internal class FieldOnLockScreen {
    private companion object {
        const val SYSTEM = "com.android.systemui"
    }

    private data class Field(val app: String?, val id: Int)

    private var field: Field? = null
    private var asksForPassword = false
    private var beganLocked = false

    /** [goesOn]: Android says that it is the same field as before. That can also be another one in the same window. */
    fun begins(app: String?, id: Int, isPassword: Boolean, goesOn: Boolean, isLocked: Boolean) {
        val former = field
        val next = Field(app, id)
        field = next
        asksForPassword = isPassword && app == SYSTEM
        if (!goesOn || former != next) {
            // The first one can be older than Input Control: Android repeats it then, and nobody knows since when it is there.
            beganLocked = isLocked && former != null
        }
    }

    /**
     * The lock screen itself has a field for a password. Everything else has to be above the lock screen. [answers] can take two
     * seconds if the app does not, so that is asked only once.
     */
    fun isInFront(answers: () -> Boolean): Boolean {
        if (!asksForPassword && beganLocked) {
            // An app that has left the lock screen keeps its field, and does not answer any more.
            beganLocked = answers()
        }
        return asksForPassword || beganLocked
    }
}
