package com.carriez.flutter_hbb

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.view.Gravity
import android.view.KeyEvent
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.widget.TextView
import kotlin.math.abs

private const val PAUSE_MILLIS = 15_000L
private const val LOOK_AGAIN_MILLIS = 300L
/** A pad that was open closes in up to half a second. A swipe before that is lost. */
private const val CLOSING_MILLIS = 900L
private const val SWIPE_MILLIS = 200L
private const val OPENING_MILLIS = 400L
private const val MAX_OPENING_MILLIS = 2_000L
private const val MAX_WAITING_KEYS = 32

/** The field above the keys. One step down from there is the key in the middle. */
private const val FIELD = -1

/**
 * Types the PIN on the lock screen. Its pad is no text field, so Android gives an accessibility service no
 * way to type there, and the pad is black in every picture. But the arrow keys of the service move over
 * its keys, and the layout is the same on Android 13 to 17. The focus starts in the field when the pad
 * opens. Any touch takes it away, so then the pad is opened again.
 *
 * It is opened by a swipe, as by a finger. When Android opens it by request, the notifications stay
 * between the field and the keys, where nobody sees them, and the focus gets caught there. The request
 * follows nevertheless, because the answer tells when the pad closes.
 *
 * Nobody sees which key is pressed, so a small window shows how many digits there were. The digits
 * themselves are not shown or logged. All calls but [touched] are on the main thread.
 */
internal class PinPad(
    private val service: AccessibilityService,
    private val asksForPassword: () -> Boolean,
) {
    companion object {
        @Volatile
        var current: PinPad? = null
            private set
    }

    private enum class State { CLOSED, OPENING, OPEN }

    private val logTag = "PinPad"
    private val handler = Handler(Looper.getMainLooper())
    @Volatile
    private var state = State.CLOSED
    /** Counts the openings, because the answer about an earlier one can come late. */
    private var opening = 0
    private val waiting = ArrayDeque<Int>()
    private var row = FIELD
    private var column = 1
    private var count = 0
    private var window: TextView? = null
    private var lastKeyAt = 0L
    private val lookAgain = Runnable { follow() }
    private val swipe = Runnable { swipeUp() }
    private val ask = Runnable { PinPadActivity.start(service, opening) }
    private val ready = Runnable { opened() }

    fun isLocked(): Boolean = service.getSystemService(KeyguardManager::class.java).isKeyguardLocked

    fun type(text: String) {
        for (character in text) {
            character.digitToIntOrNull()?.let { press(KeyEvent.KEYCODE_0 + it) }
        }
    }

    fun press(keyCode: Int) {
        val key = when (keyCode) {
            in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 ->
                keyCode - KeyEvent.KEYCODE_NUMPAD_0 + KeyEvent.KEYCODE_0
            KeyEvent.KEYCODE_NUMPAD_ENTER -> KeyEvent.KEYCODE_ENTER
            else -> keyCode
        }
        if (key == KeyEvent.KEYCODE_ESCAPE) {
            forget()
            service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
        } else if (key in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 ||
            (count > 0 && (key == KeyEvent.KEYCODE_DEL || key == KeyEvent.KEYCODE_ENTER))
        ) {
            take(key)
        }
    }

    private fun take(key: Int) {
        lastKeyAt = SystemClock.uptimeMillis()
        if (waiting.size < MAX_WAITING_KEYS) {
            waiting.add(key)
        }
        when (key) {
            KeyEvent.KEYCODE_DEL -> show(count - 1)
            KeyEvent.KEYCODE_ENTER -> show(count)
            else -> show(count + 1)
        }
        when (state) {
            State.CLOSED -> {
                state = State.OPENING
                opening += 1
                // It may be open already, with the focus anywhere.
                service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
                handler.postDelayed(swipe, CLOSING_MILLIS)
                val asked = CLOSING_MILLIS + SWIPE_MILLIS + OPENING_MILLIS
                handler.postDelayed(ask, asked)
                handler.postDelayed(ready, asked + MAX_OPENING_MILLIS)
            }
            State.OPENING -> {}
            State.OPEN -> enterWaiting()
        }
    }

    private fun swipeUp() {
        val screen = service.resources.displayMetrics
        val path = Path().apply {
            moveTo(screen.widthPixels / 2f, screen.heightPixels * 0.82f)
            lineTo(screen.widthPixels / 2f, screen.heightPixels * 0.23f)
        }
        val gesture = GestureDescription.Builder()
            .addStroke(GestureDescription.StrokeDescription(path, 0, SWIPE_MILLIS))
            .build()
        service.dispatchGesture(gesture, null, null)
    }

    /** Android was asked for the pad, in case the swipe did not open it. That needs a moment. */
    fun opens(which: Int) {
        if (state == State.OPENING && which == opening) {
            handler.removeCallbacks(ready)
            handler.postDelayed(ready, OPENING_MILLIS)
        }
    }

    private fun opened() {
        if (asksForPassword()) {
            // It is no pad. The field gets what is typed from now on.
            forget()
            return
        }
        state = State.OPEN
        row = FIELD
        column = 1
        enterWaiting()
    }

    private fun enterWaiting() {
        while (state == State.OPEN) {
            when (val key = waiting.removeFirstOrNull() ?: return) {
                KeyEvent.KEYCODE_DEL -> go(3, 0)
                KeyEvent.KEYCODE_0 -> go(3, 1)
                KeyEvent.KEYCODE_ENTER -> {
                    go(3, 2)
                    // After a wrong PIN the next one begins with a pad that was opened again.
                    forget()
                }
                else -> (key - KeyEvent.KEYCODE_1).let { go(it / 3, it % 3) }
            }
        }
    }

    private fun go(toRow: Int, toColumn: Int) {
        val vertical = if (toRow > row) {
            AccessibilityService.GLOBAL_ACTION_DPAD_DOWN
        } else {
            AccessibilityService.GLOBAL_ACTION_DPAD_UP
        }
        val horizontal = if (toColumn > column) {
            AccessibilityService.GLOBAL_ACTION_DPAD_RIGHT
        } else {
            AccessibilityService.GLOBAL_ACTION_DPAD_LEFT
        }
        repeat(abs(toRow - row)) { service.performGlobalAction(vertical) }
        repeat(abs(toColumn - column)) { service.performGlobalAction(horizontal) }
        service.performGlobalAction(AccessibilityService.GLOBAL_ACTION_DPAD_CENTER)
        row = toRow
        column = toColumn
    }

    fun closed(which: Int) {
        if (which == opening) {
            forget()
        }
    }

    /** A peer touches the screen, and that takes the focus from the pad. */
    fun touched() {
        if (state != State.CLOSED) {
            handler.post { forget() }
        }
    }

    /** The next digit is the first of a new PIN. */
    private fun forget() {
        state = State.CLOSED
        waiting.clear()
        count = 0
        for (step in listOf(swipe, ask, ready, lookAgain)) {
            handler.removeCallbacks(step)
        }
        val view = window ?: return
        window = null
        try {
            windows().removeViewImmediate(view)
        } catch (e: RuntimeException) {
            Log.w(logTag, "The window for the number of digits was gone already", e)
        }
    }

    private fun follow() {
        if (isLocked() && SystemClock.uptimeMillis() - lastKeyAt < PAUSE_MILLIS) {
            handler.postDelayed(lookAgain, LOOK_AGAIN_MILLIS)
        } else {
            forget()
        }
    }

    private fun show(newCount: Int) {
        count = newCount
        handler.removeCallbacks(lookAgain)
        handler.postDelayed(lookAgain, LOOK_AGAIN_MILLIS)
        val view = window ?: addWindow() ?: return
        view.text = "${translate("Typed digits")}: $count"
    }

    /** It takes neither the focus nor touches, so the pad below works as before. */
    private fun addWindow(): TextView? {
        val density = service.resources.displayMetrics.density
        val space = (12 * density).toInt()
        val view = TextView(service).apply {
            textSize = 20f
            setTextColor(Color.WHITE)
            setPadding(space, space / 2, space, space / 2)
            background = GradientDrawable().apply {
                setColor(Color.DKGRAY)
                cornerRadius = 8 * density
            }
        }
        val params = LayoutParams(
            LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT,
            LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_NOT_TOUCHABLE,
            PixelFormat.TRANSLUCENT
        )
        // Between the edge of the screen and the field of the pad.
        params.gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
        params.y = service.resources.displayMetrics.heightPixels / 12
        return try {
            windows().addView(view, params)
            window = view
            view
        } catch (e: RuntimeException) {
            Log.w(logTag, "No window for the number of digits", e)
            null
        }
    }

    private fun windows() = service.getSystemService(WindowManager::class.java)

    fun start() {
        current = this
    }

    fun end() {
        forget()
        if (current === this) {
            current = null
        }
    }
}

/**
 * Asks Android for the pad, which it opens only for an activity. This one stays behind the lock screen:
 * Android closes the pad when an activity comes to lie above it.
 */
class PinPadActivity : Activity() {
    companion object {
        private const val EXTRA_OPENING = "opening"

        fun start(context: Context, opening: Int) {
            val intent = Intent(context, PinPadActivity::class.java)
                .putExtra(EXTRA_OPENING, opening)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
            try {
                context.startActivity(intent)
            } catch (e: RuntimeException) {
                Log.w("PinPadActivity", "Android does not open the pad of the lock screen", e)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val answer = object : KeyguardManager.KeyguardDismissCallback() {
            override fun onDismissCancelled() = end()
            override fun onDismissSucceeded() = end()
            override fun onDismissError() = end()
        }
        getSystemService(KeyguardManager::class.java).requestDismissKeyguard(this, answer)
        PinPad.current?.opens(opening())
    }

    private fun opening() = intent.getIntExtra(EXTRA_OPENING, 0)

    private fun end() {
        PinPad.current?.closed(opening())
        finish()
    }
}
