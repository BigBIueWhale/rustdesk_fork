package com.carriez.flutter_hbb

import android.accessibilityservice.AccessibilityService
import android.graphics.PixelFormat
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams

private const val MAX_FOCUS_WAIT_MILLIS = 1000L

/**
 * Gives this app the focus for a moment, because Android shows the clipboard to no other app. An empty
 * window of the accessibility service gets it. Unlike an activity, that window does not pause the app on
 * the screen, and Android lets a service open it at any time. All calls are on the main thread.
 */
internal class MomentOfFocus(private val service: AccessibilityService) {
    private val logTag = "MomentOfFocus"
    private val windows get() = service.getSystemService(WindowManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var window: View? = null
    private val giveUp = Runnable {
        Log.w(logTag, "Android gave no focus")
        end()
    }

    /** A second call while the first one waits adds nothing: the first will see the newest clip. */
    fun use(action: () -> Unit) {
        if (window != null) return
        val view = object : View(service) {
            override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
                super.onWindowFocusChanged(hasWindowFocus)
                if (!hasWindowFocus || window !== this) return
                try {
                    action()
                } finally {
                    end()
                }
            }
        }
        // It takes no touches, and the keyboard of the app on the screen stays where it is.
        val params = LayoutParams(
            1, 1, LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_TOUCHABLE or LayoutParams.FLAG_NOT_TOUCH_MODAL or
                LayoutParams.FLAG_ALT_FOCUSABLE_IM,
            PixelFormat.TRANSPARENT
        )
        try {
            windows.addView(view, params)
        } catch (e: RuntimeException) {
            // The accessibility service has just been switched off.
            Log.w(logTag, "No window for the focus", e)
            return
        }
        window = view
        handler.postDelayed(giveUp, MAX_FOCUS_WAIT_MILLIS)
    }

    fun end() {
        handler.removeCallbacks(giveUp)
        val view = window ?: return
        window = null
        try {
            // Not at once: Android may still be telling this view about its focus.
            windows.removeView(view)
        } catch (e: RuntimeException) {
            Log.w(logTag, "The window for the focus was gone already", e)
        }
    }
}
