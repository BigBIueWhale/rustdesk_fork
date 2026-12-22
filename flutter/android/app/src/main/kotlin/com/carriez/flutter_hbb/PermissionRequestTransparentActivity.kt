package com.carriez.flutter_hbb

import android.app.Activity
import android.content.Intent
import android.media.projection.MediaProjectionManager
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
        // Without a generation the prompt starts the service. With one it belongs to that service,
        // which Stop can have ended before this Activity existed and dismissAll() could reach it.
        val requestedFor = intent.getLongExtra(EXT_SERVICE_GENERATION, 0L)
        val status = MainService.currentStatus()
        if (intent.action != ACT_REQUEST_MEDIA_PROJECTION ||
            status?.mediaProjectionReady == true ||
            (requestedFor != 0L && requestedFor != status?.generation)
        ) {
            finishActivity(REQ_REQUEST_MEDIA_PROJECTION)
            finish()
        } else if (savedInstanceState == null) {
            // A recreated Activity still has its prompt above it, or the answer is on its way.
            val mediaProjectionManager =
                getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
            startActivityForResult(
                mediaProjectionManager.createScreenCaptureIntent(),
                REQ_REQUEST_MEDIA_PROJECTION,
            )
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
