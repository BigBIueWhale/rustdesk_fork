package com.carriez.flutter_hbb

import android.app.Activity
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.util.Log

/** Shows Android's prompt for screen capture. Only the newest one is open. */
class PermissionRequestTransparentActivity: Activity() {
    companion object {
        // Used on the main thread only.
        private val openPrompts = mutableSetOf<PermissionRequestTransparentActivity>()

        /** Closes every open prompt. An answer that is already on its way has no effect any more. */
        internal fun dismissAll() {
            for (prompt in openPrompts.toList()) {
                prompt.finishActivity(REQ_REQUEST_MEDIA_PROJECTION)
                prompt.finish()
            }
        }
    }

    private val logTag = "permissionRequest"

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Log.d(logTag, "onCreate PermissionRequestTransparentActivity: intent.action: ${intent.action}")

        dismissAll()
        openPrompts.add(this)
        // Stop can end the service before this Activity exists and dismissAll() can reach it. The
        // answer would start the service again, which only a prompt without a service may do.
        val serviceEnded = !MainService.isRunning &&
            intent.getBooleanExtra(EXT_FOR_RUNNING_SERVICE, false)
        if (intent.action != ACT_REQUEST_MEDIA_PROJECTION ||
            MainService.currentStatus()?.mediaProjectionReady == true ||
            serviceEnded
        ) {
            finishActivity(REQ_REQUEST_MEDIA_PROJECTION)
            finish()
        } else if (savedInstanceState == null) {
            // A recreated Activity still has its prompt above it, or the answer is on its way.
            val mediaProjectionManager =
                getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
            // From Android 14 on the question also offers a single app, where nothing else would show.
            val question = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                mediaProjectionManager.createScreenCaptureIntent(
                    MediaProjectionConfig.createConfigForDefaultDisplay()
                )
            } else {
                mediaProjectionManager.createScreenCaptureIntent()
            }
            startActivityForResult(question, REQ_REQUEST_MEDIA_PROJECTION)
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        // Android can still deliver an answer to an Activity that was dismissed.
        if (requestCode == REQ_REQUEST_MEDIA_PROJECTION &&
            resultCode == RESULT_OK &&
            data != null &&
            !isFinishing
        ) {
            launchService(data)
        } else if (requestCode == REQ_REQUEST_MEDIA_PROJECTION && !isFinishing &&
            !intent.getBooleanExtra(EXT_FOR_RUNNING_SERVICE, false) && InputService.isOpen
        ) {
            // The person wanted to start the service and allowed Input Control, which shows the screen too.
            Log.i(logTag, "Launch MainService without a screen capture")
            startForegroundService(
                Intent(this, MainService::class.java).setAction(ACT_ENSURE_CONTROLLED_SERVICE)
            )
        }

        finish()
    }

    override fun onDestroy() {
        openPrompts.remove(this)
        super.onDestroy()
    }

    private fun launchService(mediaProjectionResultIntent: Intent) {
        Log.d(logTag, "Launch MainService")
        val serviceIntent = Intent(this, MainService::class.java)
        serviceIntent.action = ACT_INIT_MEDIA_PROJECTION_AND_SERVICE
        serviceIntent.putExtra(EXT_MEDIA_PROJECTION_RES_INTENT, mediaProjectionResultIntent)

        startForegroundService(serviceIntent)
    }

}
