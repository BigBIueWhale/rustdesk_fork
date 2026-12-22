package com.carriez.flutter_hbb

/**
 * Whether a mouse event of the protocol presses a button or turns the wheel. The low three bits of
 * [mask] are its type (`MOUSE_TYPE_*` in Rust). The rest is movement, or the end of an earlier press.
 */
internal fun startsMouseAction(mask: Int): Boolean =
    when (mask and 7) {
        1, 3 -> true // MOUSE_TYPE_DOWN, MOUSE_TYPE_WHEEL
        else -> false
    }

/**
 * Decides whether input of a remote peer may reach this phone. Consent is given by a person at the
 * phone, so no injected input may answer Android's capture prompt or a permission screen that this
 * app opened. A refused event is dropped without an error, because an error ends the connection.
 */
internal class InjectedInputGuard {
    enum class Decision {
        DELIVER,
        DROP,

        /** Drop the event, and close the permission screen so that later ones can be delivered. */
        CLOSE_PERMISSION_SCREEN,
    }

    private var permissionScreenOpen = false
    private val touches = mutableSetOf<ControlledInputOwner>()

    @Synchronized
    fun permissionScreenOpened() {
        permissionScreenOpen = true
        touches.clear()
    }

    @Synchronized
    fun permissionScreenClosed() {
        permissionScreenOpen = false
    }

    /**
     * Without [captureGranted] nobody at the phone has agreed to remote control since the service
     * started, and the capture prompt can be open. [keyguardShowing] is asked only if a permission
     * screen is open: the lock screen covers it, and a peer must still be able to unlock the phone.
     *
     * Only an event that [startsAction] closes that screen. A viewer also reports every movement of
     * its pointer, and a person at the phone could otherwise not grant anything during a session.
     */
    @Synchronized
    fun decide(
        captureGranted: Boolean,
        startsAction: Boolean,
        keyguardShowing: () -> Boolean,
    ): Decision {
        val decision = when {
            !captureGranted -> Decision.DROP
            !permissionScreenOpen || keyguardShowing() -> Decision.DELIVER
            startsAction -> Decision.CLOSE_PERMISSION_SCREEN
            else -> Decision.DROP
        }
        if (decision != Decision.DELIVER) {
            touches.clear()
        }
        return decision
    }

    /** Forgets the touches in progress, for a caller that ends them itself. */
    @Synchronized
    fun interrupt() {
        touches.clear()
    }

    @Synchronized
    fun retire(owner: ControlledInputOwner) {
        touches.remove(owner)
    }

    /** False for the rest of a touch whose start was not delivered. There is nothing to continue. */
    @Synchronized
    fun continuesTouch(owner: ControlledInputOwner, starts: Boolean, ends: Boolean): Boolean =
        when {
            starts -> {
                touches.add(owner)
                true
            }
            ends -> touches.remove(owner)
            else -> owner in touches
        }
}
