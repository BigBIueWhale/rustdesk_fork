package com.carriez.flutter_hbb

import android.accessibilityservice.AccessibilityService.ScreenshotResult
import android.accessibilityservice.AccessibilityService.TakeScreenshotCallback
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.os.Build
import android.os.Handler
import android.os.SystemClock
import android.util.Log
import android.view.Display
import java.nio.ByteBuffer
import kotlin.math.max

/**
 * The picture of the screen while there is no screen capture: after a restart or a crash, and from
 * Android 15 on after the screen was locked. Then a phone with nobody beside it can still be seen.
 *
 * The person who switched on Input Control has allowed this: Android says there that such a service
 * sees and controls the screen. It may take a picture each second, and three from Android 12 on.
 * Windows that their app protects are black, as in the screen capture.
 */
internal class ScreenshotCapture(
    private val handler: Handler,
    private val isScreenOn: () -> Boolean,
    private val refusedChanged: () -> Unit,
    private val show: (Bitmap) -> Unit,
) {
    companion object {
        private const val TAG = "ScreenshotCapture"

        /** Android refuses a request that comes sooner than 1000 or 333 ms after the last one. */
        private val INTERVAL_MILLIS =
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) 1050L else 360L
        private const val ANSWER_MILLIS = 5000L
    }

    @Volatile
    private var stopped = false
    private val next = Runnable { take() }

    /** Only the handler's thread uses it. */
    private val answers = ScreenshotAnswers()

    /** Android gives no pictures, or no answers. */
    @Volatile
    var isRefused = false
        private set

    /** Begins, or goes on at once when the screen is on again. */
    fun start() {
        handler.removeCallbacks(next)
        handler.post(next)
    }

    fun stop() {
        stopped = true
        handler.removeCallbacks(next)
    }

    private fun take() {
        if (stopped) {
            return
        }
        // In case that no answer comes, or that Input Control is off for the moment.
        handler.postDelayed(next, ANSWER_MILLIS)
        if (!isScreenOn()) {
            // Three pictures of nothing in each second would only use the battery.
            return
        }
        answers.asks()
        tellRefused()
        val service = InputService.ctx ?: return
        val began = SystemClock.uptimeMillis()
        val callback = object : TakeScreenshotCallback {
            override fun onSuccess(screenshot: ScreenshotResult) {
                var isPicture = false
                try {
                    val picture = toBitmap(screenshot)
                    if (picture != null) {
                        isPicture = true
                        if (!stopped) {
                            show(picture)
                        }
                        // Up to 18 MB, three times a second. The garbage collector would come too late.
                        picture.recycle()
                    }
                } catch (e: RuntimeException) {
                    Log.w(TAG, "Could not use a screenshot", e)
                }
                answers.gets(isPicture)
                continueAfter(began)
            }

            override fun onFailure(errorCode: Int) {
                Log.d(TAG, "Android refused a screenshot: $errorCode")
                answers.gets(isPicture = false)
                continueAfter(began)
            }
        }
        try {
            service.takeScreenshot(Display.DEFAULT_DISPLAY, { handler.post(it) }, callback)
        } catch (e: RuntimeException) {
            Log.w(TAG, "Could not ask for a screenshot", e)
        }
    }

    private fun tellRefused() {
        if (isRefused != answers.isRefused) {
            isRefused = answers.isRefused
            refusedChanged()
        }
    }

    private fun continueAfter(began: Long) {
        tellRefused()
        handler.removeCallbacks(next)
        if (!stopped) {
            handler.postDelayed(next, max(0L, began + INTERVAL_MILLIS - SystemClock.uptimeMillis()))
        }
    }

    /** The memory of the graphics hardware is freed here, not when the garbage collector finds it. */
    private fun toBitmap(screenshot: ScreenshotResult): Bitmap? =
        screenshot.hardwareBuffer.use { buffer ->
            val hardware = Bitmap.wrapHardwareBuffer(buffer, screenshot.colorSpace) ?: return null
            try {
                hardware.copy(Bitmap.Config.ARGB_8888, false)
            } finally {
                hardware.recycle()
            }
        }
}

/** Turns pictures of any size into the pixels that Rust expects, as [android.media.ImageReader] does. */
internal class PixelBuffer(val width: Int, val height: Int) {
    private val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
    private val canvas = Canvas(bitmap)
    private val area = Rect(0, 0, width, height)
    private val smooth = Paint(Paint.FILTER_BITMAP_FLAG)
    private val pixels = ByteBuffer.allocateDirect(bitmap.byteCount)

    fun draw(picture: Bitmap): ByteBuffer {
        canvas.drawBitmap(picture, null, area, smooth)
        pixels.rewind()
        bitmap.copyPixelsToBuffer(pixels)
        return pixels
    }
}
