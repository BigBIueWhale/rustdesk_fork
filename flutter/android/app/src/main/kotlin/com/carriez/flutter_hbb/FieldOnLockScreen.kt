package com.carriez.flutter_hbb

/**
 * Whether typed text belongs into the text field that Android offers while the phone is locked, or to the keys for the PIN.
 *
 * Android goes on offering a field of which nothing can be seen any more: that of the app in which somebody wrote when the phone was
 * locked, and that of an app that has been above the lock screen. Such a field even answers. Input Control may not see which window
 * is in front. So a PIN counts more than the text of such an app: whoever cannot type it does not get into the phone, and it must
 * not land there. The screen is touched on another thread than the one that types.
 */
internal class FieldOnLockScreen {
    private companion object {
        const val SYSTEM = "com.android.systemui"

        /** So long after the last text, a digit goes on with that text. */
        const val GOES_ON_MILLIS = 5_000L
    }

    private data class Field(val app: String?, val id: Int)

    /** The first one can be older than Input Control: Android repeats it then, and nobody knows since when it is there. */
    private var isFirst = true
    private var field: Field? = null
    private var beganLocked = false
    private var lastText: Long? = null

    /** The lock screen itself has a field for a password. */
    @get:Synchronized
    var asksForPassword = false
        private set

    /** [goesOn]: Android says that it is the same field as before. That can also be another one in the same window. */
    @Synchronized
    fun begins(app: String?, id: Int, isPassword: Boolean, goesOn: Boolean, isLocked: Boolean) {
        val former = field
        val next = Field(app, id)
        field = next
        asksForPassword = isPassword && app == SYSTEM
        if (!goesOn || former != next) {
            beganLocked = isLocked && !isFirst
            lastText = null
        }
        isFirst = false
    }

    /** The screen went off, or the phone was unlocked. What there was before is none of the next lock screen. */
    @Synchronized
    fun isOver() {
        asksForPassword = false
        beganLocked = false
        lastText = null
    }

    /** Whoever touches the screen can leave the app with that. */
    @Synchronized
    fun touched() {
        lastText = null
    }

    /** [text] is null for a key without any, such as Enter. */
    @Synchronized
    fun takes(text: String?, now: Long): Boolean {
        if (asksForPassword) {
            return true
        }
        val goesOn = lastText?.let { now - it < GOES_ON_MILLIS } == true
        val canBePin = text == null || text.all(Char::isDigit)
        if (!beganLocked || (canBePin && !goesOn)) {
            return false
        }
        lastText = now
        return true
    }
}
