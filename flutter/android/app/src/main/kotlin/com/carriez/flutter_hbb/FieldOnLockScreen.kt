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

    /** The first one can be older than Input Control: Android repeats it then, and nobody knows since when it is there. */
    private var isFirst = true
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
            beganLocked = isLocked && !isFirst
        }
        isFirst = false
    }

    /** What there was on this lock screen is none of the next one. Android can go on offering it until another field begins. */
    fun unlocked() {
        asksForPassword = false
        beganLocked = false
    }

    /**
     * The lock screen itself has a field for a password. Everything else has to be above the lock screen. An app that does not answer
     * takes two seconds, so nobody asks it a second time.
     */
    fun isInFront(answers: () -> Boolean): Boolean {
        if (!asksForPassword && beganLocked) {
            // An app that has left the lock screen keeps its field, and does not answer any more.
            beganLocked = answers()
        }
        return asksForPassword || beganLocked
    }
}
