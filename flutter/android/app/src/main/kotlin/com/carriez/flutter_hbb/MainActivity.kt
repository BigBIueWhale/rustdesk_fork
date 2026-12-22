package com.carriez.flutter_hbb

/**
 * Handle events from flutter
 * Request MediaProjection permission
 *
 * Inspired by [droidVNC-NG] https://github.com/bk138/droidVNC-NG
 */

import ffi.FFI

import android.Manifest
import android.app.ActivityManager
import android.app.AlertDialog
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.MotionEvent
import android.view.WindowManager
import android.widget.Toast
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.util.Locale
import java.util.UUID
import kotlin.concurrent.thread


class MainActivity : FlutterActivity() {
    /** The one open permission request. [id] names the request in the Flutter engine of this Activity. */
    private class PermissionRequest(val type: String, val id: String, val refusedOnce: Boolean)

    companion object {
        internal data class ClientSessionOwner(val generation: Long, val sessionId: String) {
            fun toVoiceCallOwner() = OutgoingVoiceCallOwner(generation, sessionId)
        }

        var flutterMethodChannel: MethodChannel? = null
        private val stoppedClientSessionOwners = LinkedHashMap<Long, String>()

        @Synchronized
        private fun markClientSessionOwnerStopped(owner: ClientSessionOwner) {
            stoppedClientSessionOwners[owner.generation] = owner.sessionId
        }

        @Synchronized
        private fun markClientSessionOwnerStarted(owner: ClientSessionOwner) {
            stoppedClientSessionOwners.remove(owner.generation)
        }

        @Synchronized
        private fun forgetClientSessionOwner(owner: ClientSessionOwner) {
            stoppedClientSessionOwners.remove(owner.generation)
        }

        @Synchronized
        internal fun takeStoppedClientSessionOwners(): List<ClientSessionOwner> {
            val owners = stoppedClientSessionOwners.map { (generation, sessionId) ->
                ClientSessionOwner(generation, sessionId)
            }
            stoppedClientSessionOwners.clear()
            return owners
        }

        /** The instance that owns the Flutter engine and the outgoing sessions. */
        private var running: MainActivity? = null

        /** The task of that instance, or null if it is ending or its task was removed. */
        internal fun runningTask(context: Context): ActivityManager.AppTask? {
            val activity = running?.takeUnless { it.isFinishing || it.isDestroyed } ?: return null
            val taskId = activity.taskId
            return context.getSystemService(ActivityManager::class.java).appTasks.firstOrNull {
                try {
                    it.taskInfo.taskId == taskId
                } catch (e: IllegalArgumentException) {
                    false // This task was removed since the list was made.
                }
            }
        }
    }

    private val channelTag = "mChannel"
    private val logTag = "mMainActivity"
    private var isDuplicate = false
    private var activityFlutterMethodChannel: MethodChannel? = null
    private var clientSessionOwnerGeneration = 0L
    private var clientSessionOwner: ClientSessionOwner? = null
    private var isActivityStopped = false
    private var permissionRequest: PermissionRequest? = null
    private var coveredTouchTime: Long? = null

    /** The recording to copy while Android asks where to. It survives a new instance of this Activity. */
    private var recordingToCopy: String? = null

    /** The page that waits for the outcome of a copy. A new instance has none. */
    private var copyListener: MethodChannel.Result? = null

    // FlutterActivity.onCreate starts Dart in an engine that it creates itself, but not in this one.
    override fun provideFlutterEngine(context: Context): FlutterEngine? =
        if (isDuplicate) FlutterEngine(context, null, false) else null

    override fun shouldDestroyEngineWithHost(): Boolean = true

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        if (isDuplicate) {
            return
        }
        if (!VoiceCallAudioCoordinator.initialize(applicationContext)) {
            Log.e(logTag, "Failed to initialize process-wide audio capture ownership")
        }
        super.configureFlutterEngine(flutterEngine)
        val channel = MethodChannel(
            flutterEngine.dartExecutor.binaryMessenger,
            channelTag
        )
        activityFlutterMethodChannel = channel
        flutterMethodChannel = channel
        initFlutterChannel(channel)
    }

    override fun onResume() {
        super.onResume()
        if (permissionRequest == null) {
            // This Activity is on top of its task again, so no permission screen is above it.
            MainService.permissionScreenClosed()
        }
        val inputPer = InputService.isOpen
        activity.runOnUiThread {
            flutterMethodChannel?.invokeMethod(
                "on_state_changed",
                mapOf("name" to "input", "value" to inputPer.toString())
            )
        }
    }

    private fun requestMediaProjection(serviceRuns: Boolean) {
        val intent = Intent(this, PermissionRequestTransparentActivity::class.java).apply {
            action = ACT_REQUEST_MEDIA_PROJECTION
            putExtra(EXT_FOR_RUNNING_SERVICE, serviceRuns)
        }
        startActivity(intent)
    }

    /**
     * Asks the person for [type]. The answer goes to Dart as `on_android_permission_result`. Android
     * delivers the result of a system screen before this Activity resumes, so no request is open
     * while the person can make another one.
     */
    private fun requestPermission(type: String, id: String): Boolean {
        if (permissionRequest != null) {
            return false
        }
        permissionRequest = PermissionRequest(type, id, shouldShowRequestPermissionRationale(type))
        if (isPermissionGranted(this, type)) {
            finishPermissionRequest()
            return true
        }
        MainService.permissionScreenOpens()
        when (type) {
            Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS ->
                requestPermissions(arrayOf(type), REQ_PERMISSION)
            Manifest.permission.MANAGE_EXTERNAL_STORAGE ->
                openPermissionScreen(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION)
            Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS ->
                openPermissionScreen(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
            else -> finishPermissionRequest()
        }
        return true
    }

    private fun openPermissionScreen(action: String) {
        try {
            startActivityForResult(
                Intent(action, Uri.fromParts("package", packageName, null)),
                REQ_PERMISSION,
            )
        } catch (e: ActivityNotFoundException) {
            Log.e(logTag, "This device has no screen for $action", e)
            finishPermissionRequest()
        }
    }

    /** Reports the state of the permission itself, not what the closed screen returned. */
    private fun finishPermissionRequest() {
        val request = permissionRequest ?: return
        permissionRequest = null
        MainService.permissionScreenClosed()
        activityFlutterMethodChannel?.invokeMethod(
            "on_android_permission_result",
            mapOf(
                "type" to request.type,
                "id" to request.id,
                "result" to isPermissionGranted(this, request.type),
            ),
        )
    }

    // The results of our own system screens are not passed on to the Flutter engine (R-X6).
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        when (requestCode) {
            REQ_PERMISSION -> finishPermissionRequest()
            REQ_SAVE_RECORDING, REQ_SAVE_ALL_RECORDINGS ->
                copyRecordingsTo(
                    if (resultCode == RESULT_OK) data?.data else null,
                    all = requestCode == REQ_SAVE_ALL_RECORDINGS,
                )
            else -> super.onActivityResult(requestCode, resultCode, data)
        }
    }

    /** Answers with the text of a [CopyOutcome]. */
    private fun saveRecordingCopy(name: String?, result: MethodChannel.Result) {
        if (name == null || Recordings.finished(this, name) == null) {
            result.success(CopyOutcome.FAILED.text)
            return
        }
        askWhereToCopy(Recordings.chooseTarget(name), REQ_SAVE_RECORDING, name, result)
    }

    private fun askWhereToCopy(dialog: Intent, requestCode: Int, name: String?, result: MethodChannel.Result) {
        if (copyListener != null) {
            result.success(CopyOutcome.FAILED.text)
            return
        }
        try {
            startActivityForResult(dialog, requestCode)
            recordingToCopy = name
            copyListener = result
        } catch (e: ActivityNotFoundException) {
            Log.e(logTag, "This device has no screen to save a file", e)
            result.success(CopyOutcome.FAILED.text)
        }
    }

    private fun copyRecordingsTo(target: Uri?, all: Boolean) {
        val name = recordingToCopy
        val listener = copyListener
        recordingToCopy = null
        if (target == null) {
            tellCopyOutcome(CopyOutcome.CANCELLED.text, listener)
            return
        }
        val context = applicationContext
        thread(name = "save-recording") {
            val outcome =
                if (all) Recordings.copyAll(context, target) else Recordings.copy(context, name, target).text
            runOnUiThread { tellCopyOutcome(outcome, listener) }
        }
    }

    /**
     * Tells the page that started the copy. That page is gone if Android has recreated this Activity
     * since, or if the person has closed it. Each line of [outcome] is translated by itself.
     */
    private fun tellCopyOutcome(outcome: String, listener: MethodChannel.Result?) {
        if (listener != null && !isDestroyed) {
            copyListener = null
            listener.success(outcome)
            return
        }
        if (outcome.isEmpty()) {
            return
        }
        val text = outcome.lines().joinToString(" ") { translate(it) }
        val activity = running?.takeUnless { it.isFinishing || it.isDestroyed }
        if (activity == null) {
            Toast.makeText(applicationContext, text, Toast.LENGTH_LONG).show()
        } else {
            // Not a toast, which Android cuts after two lines.
            AlertDialog.Builder(activity)
                .setMessage(text)
                .setPositiveButton(android.R.string.ok, null)
                .show()
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(KEY_RECORDING_TO_COPY, recordingToCopy)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        if (requestCode != REQ_PERMISSION) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults)
            return
        }
        val request = permissionRequest ?: return
        if (request.type == Manifest.permission.RECORD_AUDIO &&
            grantResults.isNotEmpty() &&
            isMicrophoneRefusedForGood(request)
        ) {
            openPermissionScreen(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
        } else {
            finishPermissionRequest()
        }
    }

    /**
     * After repeated refusal Android no longer shows its dialog, and "Grant" would do nothing. Only
     * the settings of the app remain. Android reports a dialog that the person left with Back in the
     * same way, so the first such answer is only remembered, and the next one opens them.
     */
    private fun isMicrophoneRefusedForGood(request: PermissionRequest): Boolean {
        val granted = isPermissionGranted(this, request.type)
        val refusedNow = shouldShowRequestPermissionRationale(request.type)
        val preferences = getPreferences(Context.MODE_PRIVATE)
        val refusedBefore = preferences.getBoolean(KEY_MICROPHONE_REFUSED, false)
        val refused = !granted
        if (refused != refusedBefore) {
            preferences.edit().putBoolean(KEY_MICROPHONE_REFUSED, refused).apply()
        }
        return !granted && refusedBefore && !refusedNow && !request.refusedOnce
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // On Android 11 and 12 an old Recents card can start a second instance. It must not touch the
        // engine or the sessions of the running one, so it only brings that one to the front.
        val runningTask = runningTask(this)
        if (runningTask != null) {
            Log.w(logTag, "Closing a second MainActivity")
            isDuplicate = true
            super.onCreate(null)
            try {
                runningTask.moveToFront()
            } catch (e: RuntimeException) {
                // The task can disappear at any time. An exception here would end the service too.
                Log.w(logTag, "The running MainActivity cannot come to the front", e)
            }
            finishAndRemoveTask()
            return
        }
        running = this
        recordingToCopy = savedInstanceState?.getString(KEY_RECORDING_TO_COPY)
        // Android gives a recreated Activity its first Intent again. Its link was already offered.
        if (savedInstanceState != null ||
            (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0
        ) {
            intent = mainActivityIntent(this)
        }
        // Invalidate the previous Flutter engine's native admission before super.onCreate can
        // attach and run this Activity's engine. Dart binds this generation to its isolate-wide
        // UUID before the UI starts; delayed calls from an older engine then fail closed.
        if (!VoiceCallAudioCoordinator.invalidateOutgoingOwner()) {
            Log.e(logTag, "Failed to retire the previous outgoing voice-call owner")
        }
        clientSessionOwnerGeneration = FFI.beginClientSessionOwner()
        if (clientSessionOwnerGeneration == 0L) {
            Log.e(logTag, "Failed to allocate an Android client session owner generation")
        }
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            window.setHideOverlayWindows(true)
        }
    }

    /**
     * Only remembers a touch that a window of another app covered. Volume panels, toasts and screen
     * filters do that too, so nothing but a grant may depend on it: see `mayGrantAfterTouch` in Dart.
     * Android 11 cannot hide overlays as [onCreate] does from Android 12 on, so there a window over
     * another part of this one counts too: it can hide what a button means.
     */
    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        var covered = MotionEvent.FLAG_WINDOW_IS_OBSCURED
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            covered = covered or MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED
        }
        if ((event.flags and covered) != 0) {
            coveredTouchTime = SystemClock.elapsedRealtime()
        }
        return super.dispatchTouchEvent(event)
    }

    override fun onDestroy() {
        Log.e(logTag, "onDestroy")

        // Teardown is bound to this Activity generation and Flutter isolate UUID. A delayed
        // onDestroy from an obsolete Activity cannot close the replacement Activity's sessions.
        clientSessionOwner?.let { owner ->
            forgetClientSessionOwner(owner)
            if (!VoiceCallAudioCoordinator.unregisterOutgoingOwner(owner.toVoiceCallOwner())) {
                Log.e(logTag, "Failed to reconcile outgoing voice-call audio during Activity teardown")
            }
            val retiredSessions = FFI.retireClientSessions(owner.generation, owner.sessionId)
            if (retiredSessions > 0) {
                Log.i(logTag, "Retired $retiredSessions outgoing client peer session(s) for Activity owner ${owner.generation}")
            }
        }
        clientSessionOwner = null
        permissionRequest = null

        activityFlutterMethodChannel?.setMethodCallHandler(null)
        if (flutterMethodChannel === activityFlutterMethodChannel) {
            flutterMethodChannel = null
        }
        activityFlutterMethodChannel = null
        if (running === this) {
            running = null
        }

        super.onDestroy()
    }

    private fun requestMainServiceHealthCheck(): Boolean {
        val intent = Intent(this, MainService::class.java).apply {
            action = ACT_ENSURE_CONTROLLED_SERVICE
        }
        return try {
            if (startForegroundService(intent) == null) {
                Log.e(logTag, "Android refused the explicit MainService health-check start")
                false
            } else {
                true
            }
        } catch (e: RuntimeException) {
            Log.e(logTag, "Failed to request the explicit MainService health check", e)
            false
        }
    }

    private fun initFlutterChannel(flutterMethodChannel: MethodChannel) {
        flutterMethodChannel.setMethodCallHandler { call, result ->
            // make sure result will be invoked, otherwise flutter will await forever
            when (call.method) {
                "register_client_session_owner" -> {
                    val rawSessionId = call.arguments as? String
                    val canonicalSessionId = try {
                        rawSessionId?.let { UUID.fromString(it).toString() }
                    } catch (e: IllegalArgumentException) {
                        null
                    }
                    val isCanonical = rawSessionId != null &&
                        canonicalSessionId == rawSessionId.lowercase(Locale.ROOT)
                    val existingOwner = clientSessionOwner
                    if (!isCanonical || canonicalSessionId == null || clientSessionOwnerGeneration == 0L) {
                        Log.e(logTag, "Rejected invalid Flutter client session owner registration")
                        result.success(false)
                    } else if (existingOwner != null && existingOwner.sessionId != canonicalSessionId) {
                        Log.e(logTag, "Rejected a second Flutter client session owner for one Activity")
                        result.success(false)
                    } else if (!FFI.registerClientSessionOwner(clientSessionOwnerGeneration, canonicalSessionId)) {
                        Log.w(logTag, "Rejected stale Flutter client session owner generation $clientSessionOwnerGeneration")
                        result.success(false)
                    } else {
                        val owner = ClientSessionOwner(clientSessionOwnerGeneration, canonicalSessionId)
                        if (!VoiceCallAudioCoordinator.registerOutgoingOwner(owner.toVoiceCallOwner())) {
                            Log.e(logTag, "Rejected stale outgoing voice-call owner registration")
                            FFI.retireClientSessions(owner.generation, owner.sessionId)
                            result.success(false)
                        } else {
                            clientSessionOwner = owner
                            if (isActivityStopped) {
                                markClientSessionOwnerStopped(owner)
                            }
                            result.success(true)
                        }
                    }
                }
                "ensure_controlled_service" -> {
                    val status = MainService.currentStatus()
                    if (status == null) {
                        // Fresh launch and the post-Force-Stop baseline are
                        // observation-only. Do not create a Service, and never
                        // ask for capture consent from app startup.
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    if (!requestMainServiceHealthCheck()) {
                        result.error(
                            "MAIN_SERVICE_HEALTH_FAILED",
                            "Failed to request the existing MainService health check",
                            null,
                        )
                        return@setMethodCallHandler
                    }
                    result.success(true)
                }
                "start_screen_sharing" -> {
                    val status = MainService.currentStatus()
                    if (status != null && !requestMainServiceHealthCheck()) {
                        result.error(
                            "MAIN_SERVICE_HEALTH_FAILED",
                            "Failed to request the existing MainService health check",
                            null,
                        )
                        return@setMethodCallHandler
                    }
                    if (status?.mediaProjectionReady == true) {
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    requestMediaProjection(serviceRuns = MainService.isRunning)
                    result.success(true)
                }
                "stop_service" -> {
                    Log.d(logTag, "Stop service")
                    // A capture prompt from before Stop must not start the service again.
                    PermissionRequestTransparentActivity.dismissAll()
                    // The service is only ever started, never bound, so this ends it. onDestroy is
                    // MainService's sole resource-teardown owner. Without a service this repeats
                    // the cleanup of the last one, in case its listener has not ended.
                    try {
                        val stopped = stopService(Intent(this, MainService::class.java))
                        if (!stopped) {
                            MainService.finishEnding()
                            MainService.publishRunning()
                        }
                        result.success(stopped)
                    } catch (e: RuntimeException) {
                        Log.e(logTag, "Failed to request MainService Stop", e)
                        result.error(
                            "MAIN_SERVICE_STOP_FAILED",
                            "MainService Stop did not complete",
                            null,
                        )
                    }
                }
                "check_permission" -> {
                    if (call.arguments is String) {
                        result.success(isPermissionGranted(this, call.arguments as String))
                    } else {
                        result.success(false)
                    }
                }
                "request_permission" -> {
                    val arguments = call.arguments as? Map<*, *>
                    val type = arguments?.get("type") as? String
                    val id = arguments?.get("id") as? String
                    if (type.isNullOrEmpty() || id.isNullOrEmpty()) {
                        result.success(false)
                    } else {
                        try {
                            result.success(requestPermission(type, id))
                        } catch (e: RuntimeException) {
                            permissionRequest = null
                            MainService.permissionScreenClosed()
                            Log.e(logTag, "Failed to dispatch Android permission request", e)
                            result.error(
                                "PERMISSION_REQUEST_FAILED",
                                "Failed to dispatch Android permission request",
                                null,
                            )
                        }
                    }
                }
                START_ACTION -> {
                    if (call.arguments is String) {
                        startAction(context, call.arguments as String)
                        result.success(true)
                    } else {
                        result.success(false)
                    }
                }
                "check_service" -> {
                    val status = MainService.currentStatus()
                    MainService.publishRunning()
                    Companion.flutterMethodChannel?.invokeMethod(
                        "on_state_changed",
                        mapOf("name" to "input", "value" to InputService.isOpen.toString())
                    )
                    Companion.flutterMethodChannel?.invokeMethod(
                        "on_state_changed",
                        mapOf(
                            "name" to "media",
                            "value" to (status?.mediaProjectionReady == true).toString(),
                        )
                    )
                    result.success(true)
                }
                "touch_was_covered" -> {
                    // A few seconds, so that a window which disappears right after the tap counts.
                    val time = coveredTouchTime
                    result.success(time != null && SystemClock.elapsedRealtime() - time < 3000)
                }
                "recordings" -> result.success(Recordings.list(this))
                "save_recording_copy" -> saveRecordingCopy(call.arguments as? String, result)
                "save_all_recordings" ->
                    askWhereToCopy(Recordings.chooseFolder(), REQ_SAVE_ALL_RECORDINGS, null, result)
                "delete_recording" -> {
                    val recording = (call.arguments as? String)?.let { Recordings.finished(this, it) }
                    result.success(recording?.delete() == true)
                }
                "stop_input" -> {
                    InputService.ctx?.disableSelf()
                    InputService.ctx = null
                    Companion.flutterMethodChannel?.invokeMethod(
                        "on_state_changed",
                        mapOf("name" to "input", "value" to InputService.isOpen.toString())
                    )
                    result.success(true)
                }
                "cancel_notification" -> {
                    if (call.arguments is Int) {
                        getSystemService(NotificationManager::class.java)
                            .cancel(clientNotificationId(call.arguments as Int))
                    }
                    result.success(true)
                }
                "enable_soft_keyboard" -> {
                    // https://blog.csdn.net/hanye2020/article/details/105553780
                    if (call.arguments as Boolean) {
                        window.clearFlags(WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM)
                    } else {
                        window.addFlags(WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM)
                    }
                    result.success(true)

                }
                "try_sync_clipboard" -> {
                    (application as MainApplication).clipboard.offerToViewerSession()
                    result.success(true)
                }
                // R-G7 (§19): the get/set "Start on boot" platform-channel handlers are
                // removed with the toggle — boot-start is re-homed unconditionally in
                // BootReceiver (RECEIVE_BOOT_COMPLETED alone), so there is no opt to read/write.
                GET_VALUE -> {
                    if (call.arguments is String) {
                        if (call.arguments == KEY_IS_SUPPORT_VOICE_CALL) {
                            result.success(true)
                        } else {
                            result.error("-1", "No such key", null)
                        }
                    } else {
                        result.success(null)
                    }
                }
                "on_voice_call_started" -> {
                    result.success(setOutgoingVoiceCallActive(true))
                }
                "on_voice_call_closed" -> {
                    result.success(setOutgoingVoiceCallActive(false))
                }
                else -> {
                    result.error("-1", "No such method", null)
                }
            }
        }
    }

    private fun setOutgoingVoiceCallActive(active: Boolean): Boolean {
        val owner = clientSessionOwner
        if (owner == null) {
            Log.e(logTag, "Rejected voice-call event without an outgoing session owner")
            return false
        }
        val ok = VoiceCallAudioCoordinator.setOutgoingVoiceCallActive(
            owner.toVoiceCallOwner(),
            active,
        )
        if (!ok) {
            Log.e(logTag, "Failed to ${if (active) "start" else "stop"} outgoing voice-call audio")
            flutterMethodChannel?.invokeMethod("msgbox", mapOf(
                "type" to "custom-nook-nocancel-hasclose-error",
                "title" to "Voice call",
                "text" to "Failed to update voice-call audio."))
        } else {
            Log.d(logTag, "Outgoing voice-call audio active=$active")
        }
        return ok
    }

    override fun onStop() {
        isActivityStopped = true
        clientSessionOwner?.let { markClientSessionOwnerStopped(it) }
        super.onStop()
        // R-X6: the floating overlay window is cut — the controlled-status surface
        // is the mandatory foreground-service notification, not a
        // TYPE_APPLICATION_OVERLAY window (a tapjacking primitive a single-purpose
        // box does not need). SYSTEM_ALERT_WINDOW is dropped with it.
    }

    override fun onStart() {
        super.onStart()
        isActivityStopped = false
        val owner = clientSessionOwner ?: return
        val resumedGeneration = FFI.resumeClientSessionOwner(owner.generation, owner.sessionId)
        if (resumedGeneration == 0L) {
            Log.e(logTag, "Failed to resume Android client session ownership; closing stale Activity")
            val retiredRejectedOwner =
                VoiceCallAudioCoordinator.unregisterOutgoingOwner(owner.toVoiceCallOwner())
            if (!retiredRejectedOwner) {
                Log.d(logTag, "Rejected Activity did not own the current voice-call recorder")
            }
            forgetClientSessionOwner(owner)
            clientSessionOwner = null
            finish()
            return
        }

        // onStart can run without onCreate when Android restores an older Activity from the back
        // stack. Reconcile its recorded generation with the authoritative native generation acquired
        // above. Forgetting the old stopped marker first prevents a delayed task callback from
        // retaining dead metadata.
        forgetClientSessionOwner(owner)
        val resumedOwner = ClientSessionOwner(resumedGeneration, owner.sessionId)
        if (!VoiceCallAudioCoordinator.resumeOutgoingOwner(
                owner.toVoiceCallOwner(),
                resumedOwner.toVoiceCallOwner(),
            )
        ) {
            Log.e(logTag, "Failed to transfer outgoing voice-call ownership to resumed Activity")
            val retiredUnreconciledOwner =
                VoiceCallAudioCoordinator.unregisterOutgoingOwner(owner.toVoiceCallOwner())
            if (!retiredUnreconciledOwner) {
                Log.d(logTag, "Unreconciled Activity did not own the current voice-call recorder")
            }
            val retiredUnreconciledSessions =
                FFI.retireClientSessions(owner.generation, owner.sessionId)
            if (retiredUnreconciledSessions > 0) {
                Log.i(
                    logTag,
                    "Retired $retiredUnreconciledSessions session(s) for the exact unreconciled Activity owner",
                )
            }
            clientSessionOwner = null
            finish()
            return
        }
        clientSessionOwner = resumedOwner
        markClientSessionOwnerStarted(resumedOwner)
    }
}
