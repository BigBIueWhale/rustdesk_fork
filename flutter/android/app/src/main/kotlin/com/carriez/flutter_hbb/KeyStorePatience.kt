package com.carriez.flutter_hbb

/**
 * The key store of a phone can fail for a moment, for example while the phone starts. So it is asked again
 * after a pause, for about three seconds in all: Android ends an app that takes much longer to start.
 */
internal object KeyStorePatience {
    /** In milliseconds. The tests do not wait. */
    @Volatile
    var pauses = listOf(100L, 300L, 800L, 1800L)

    /** Repeats [action] until it returns true, or returns false. */
    fun ask(action: () -> Boolean): Boolean {
        for (pause in pauses) {
            if (action()) {
                return true
            }
            Thread.sleep(pause)
        }
        return action()
    }
}
