package com.carriez.flutter_hbb

/** Why the viewers get no picture, or an old one. Rust has the same numbers (`CaptureTrouble`). */
internal enum class CaptureTrouble { NONE, SCREEN_OFF, NOT_ALLOWED, REFUSED }

internal fun captureTrouble(
    isWanted: Boolean,
    isScreenOn: Boolean,
    isActive: Boolean,
    isRefused: Boolean,
): CaptureTrouble = when {
    !isWanted -> CaptureTrouble.NONE
    // Whoever wants to allow the capture has to turn on the screen first.
    !isScreenOn -> CaptureTrouble.SCREEN_OFF
    !isActive -> CaptureTrouble.NOT_ALLOWED
    isRefused -> CaptureTrouble.REFUSED
    else -> CaptureTrouble.NONE
}

/** Whether Android still answers the requests for screenshots with pictures. */
internal class ScreenshotAnswers {
    private companion object {
        /** Android refuses one now and then, for example if it comes too soon. */
        const val REFUSED_AFTER = 3
    }

    private var requestsWithoutPicture = 0
    private var awaitsAnswer = false

    /** One that nobody has answered by the time of the next one counts at once. That is after five seconds. */
    val isRefused: Boolean
        get() = requestsWithoutPicture >= REFUSED_AFTER

    fun asks() {
        if (awaitsAnswer) {
            requestsWithoutPicture = REFUSED_AFTER
        }
        awaitsAnswer = true
    }

    fun gets(isPicture: Boolean) {
        awaitsAnswer = false
        requestsWithoutPicture = if (isPicture) 0 else requestsWithoutPicture + 1
    }
}
