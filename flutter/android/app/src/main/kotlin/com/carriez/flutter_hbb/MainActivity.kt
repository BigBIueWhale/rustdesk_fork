package com.carriez.flutter_hbb

/**
 * Handle events from flutter
 * Request MediaProjection permission
 *
 * Inspired by [droidVNC-NG] https://github.com/bk138/droidVNC-NG
 */

import ffi.FFI

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.ClipboardManager
import android.net.Uri
import android.os.Bundle
import android.os.Build
import android.os.IBinder
import android.provider.Settings
import android.util.Log
import android.view.WindowManager
import androidx.annotation.RequiresApi
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.util.Locale
import java.util.UUID


class MainActivity : FlutterActivity() {
    private enum class MainServiceUnbindOutcome {
        ABSENT,
        REMOVED,
        FAILED,
    }

    /** The one open permission request. [id] names the request in the Flutter engine of this Activity. */
    private class PermissionRequest(val type: String, val id: String, val refusedOnce: Boolean)

    companion object {
        internal data class ClientSessionOwner(val generation: Long, val sessionId: String) {
            fun toVoiceCallOwner() = OutgoingVoiceCallOwner(generation, sessionId)
        }

        var flutterMethodChannel: MethodChannel? = null
        private var _rdClipboardManager: RdClipboardManager? = null
        private val stoppedClientSessionOwners = LinkedHashMap<Long, String>()
        val rdClipboardManager: RdClipboardManager?
            get() = _rdClipboardManager;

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

        /** The Intent of every start of this Activity. It is not exported, so there is no other. */
        internal fun startIntent(context: Context, link: String? = null): Intent =
            Intent(context, MainActivity::class.java).apply {
                action = if (link == null) Intent.ACTION_MAIN else Intent.ACTION_VIEW
                data = link?.let(Uri::parse)
                flags = Intent.FLAG_ACTIVITY_NEW_TASK
            }
    }

    private val channelTag = "mChannel"
    private val logTag = "mMainActivity"
    private var mainService: MainService? = null
    private var isServiceBound = false
    private var activityFlutterMethodChannel: MethodChannel? = null
    private var clientSessionOwnerGeneration = 0L
    private var clientSessionOwner: ClientSessionOwner? = null
    private var isActivityStopped = false
    private var permissionRequest: PermissionRequest? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        if (!VoiceCallAudioCoordinator.initialize(applicationContext)) {
            Log.e(logTag, "Failed to initialize process-wide audio capture ownership")
        }
        super.configureFlutterEngine(flutterEngine)
        if (MainService.currentStatus() != null) {
            bindMainService(createIfNeeded = false)
        }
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
        val inputPer = InputService.isOpen
        activity.runOnUiThread {
            flutterMethodChannel?.invokeMethod(
                "on_state_changed",
                mapOf("name" to "input", "value" to inputPer.toString())
            )
        }
    }

    private fun requestMediaProjection() {
        val intent = Intent(this, PermissionRequestTransparentActivity::class.java).apply {
            action = ACT_REQUEST_MEDIA_PROJECTION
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
        activityFlutterMethodChannel?.invokeMethod(
            "on_android_permission_result",
            mapOf(
                "type" to request.type,
                "id" to request.id,
                "result" to isPermissionGranted(this, request.type),
            ),
        )
    }

    // The results of our own permission screens are not passed on to the Flutter engine (R-X6).
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == REQ_PERMISSION) {
            finishPermissionRequest()
        } else {
            super.onActivityResult(requestCode, resultCode, data)
        }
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
        // Android stops showing its dialog after repeated refusal, and "Grant" would then do nothing.
        // Only the settings of the app remain. An empty result means that the dialog was closed.
        val request = permissionRequest ?: return
        if (request.type == Manifest.permission.RECORD_AUDIO &&
            grantResults.isNotEmpty() &&
            !isPermissionGranted(this, request.type) &&
            !request.refusedOnce &&
            !shouldShowRequestPermissionRationale(request.type)
        ) {
            openPermissionScreen(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
        } else {
            finishPermissionRequest()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // Android gives a recreated Activity its first Intent again. Its link was already offered.
        if (savedInstanceState != null ||
            (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0
        ) {
            intent = startIntent(this)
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
        if (_rdClipboardManager == null) {
            _rdClipboardManager = RdClipboardManager(getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
            FFI.setClipboardManager(_rdClipboardManager!!)
        }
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

        unbindMainService()
        super.onDestroy()
    }

    private fun bindMainService(createIfNeeded: Boolean): Boolean {
        if (isServiceBound) {
            return true
        }
        val flags = if (createIfNeeded) Context.BIND_AUTO_CREATE else 0
        return try {
            bindService(
                Intent(this, MainService::class.java),
                serviceConnection,
                flags
            ).also { bound ->
                isServiceBound = bound
                if (!bound) {
                    Log.w(logTag, "Failed to bind MainService")
                }
            }
        } catch (e: RuntimeException) {
            Log.e(logTag, "MainService binding failed", e)
            false
        }
    }

    private fun unbindMainService(): MainServiceUnbindOutcome {
        if (!isServiceBound) {
            mainService = null
            return MainServiceUnbindOutcome.ABSENT
        }
        return try {
            unbindService(serviceConnection)
            isServiceBound = false
            mainService = null
            MainServiceUnbindOutcome.REMOVED
        } catch (e: IllegalArgumentException) {
            Log.w(logTag, "MainService binding was already gone", e)
            isServiceBound = false
            mainService = null
            MainServiceUnbindOutcome.ABSENT
        } catch (e: RuntimeException) {
            // Retain the binding bookkeeping so an explicit retry is still possible. Clearing it
            // here would turn an uncertain framework outcome into a false local absence claim.
            Log.e(logTag, "Failed to remove the MainService binding", e)
            MainServiceUnbindOutcome.FAILED
        }
    }

    private fun requestMainServiceHealthCheck(): Boolean {
        val intent = Intent(this, MainService::class.java).apply {
            action = ACT_ENSURE_CONTROLLED_SERVICE
        }
        return try {
            val component = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
            if (component == null) {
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

    private fun requestMainServiceHealthAndBind(): Boolean {
        if (!requestMainServiceHealthCheck()) {
            return false
        }
        return bindMainService(createIfNeeded = false)
    }

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            Log.d(logTag, "onServiceConnected")
            val binder = service as MainService.LocalBinder
            mainService = binder.getService()
            isServiceBound = true
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            Log.d(logTag, "onServiceDisconnected")
            mainService = null
            isServiceBound = false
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
                        // observation-only. Do not create or bind a Service,
                        // and never ask for capture consent from app startup.
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    if (!requestMainServiceHealthAndBind()) {
                        result.error(
                            "MAIN_SERVICE_HEALTH_FAILED",
                            "Failed to request or bind the existing MainService health check",
                            null,
                        )
                        return@setMethodCallHandler
                    }
                    result.success(true)
                }
                "start_screen_sharing" -> {
                    val status = MainService.currentStatus()
                    if (status != null && !requestMainServiceHealthAndBind()) {
                        result.error(
                            "MAIN_SERVICE_HEALTH_FAILED",
                            "Failed to request or bind the existing MainService health check",
                            null,
                        )
                        return@setMethodCallHandler
                    }
                    if (status == null && !bindMainService(createIfNeeded = true)) {
                        result.error(
                            "MAIN_SERVICE_BIND_FAILED",
                            "Failed to create the inert MainService binding",
                            null,
                        )
                        return@setMethodCallHandler
                    }
                    if (status?.mediaProjectionReady == true) {
                        result.success(false)
                        return@setMethodCallHandler
                    }
                    requestMediaProjection()
                    result.success(true)
                }
                "stop_service" -> {
                    Log.d(logTag, "Stop service")
                    // A stopped service with a BIND_AUTO_CREATE client is not destroyed until the
                    // client unbinds. onDestroy is MainService's sole resource-teardown owner.
                    var stopFailed = false
                    val stopped = try {
                        stopService(Intent(this, MainService::class.java))
                    } catch (e: RuntimeException) {
                        stopFailed = true
                        Log.e(logTag, "Failed to request MainService Stop", e)
                        false
                    }
                    // This must run even when Context.stopService throws.
                    val unbound = unbindMainService()
                    if (stopFailed || unbound == MainServiceUnbindOutcome.FAILED) {
                        result.error(
                            "MAIN_SERVICE_STOP_FAILED",
                            "MainService Stop or Activity unbind did not complete",
                            null,
                        )
                    } else {
                        result.success(
                            stopped || unbound == MainServiceUnbindOutcome.REMOVED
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
                "check_video_permission" -> {
                    mainService?.let {
                        result.success(it.checkMediaPermission())
                    } ?: let {
                        result.success(
                            MainService.currentStatus()?.mediaProjectionReady == true
                        )
                    }
                }
                "check_service" -> {
                    val status = MainService.currentStatus()
                    Companion.flutterMethodChannel?.invokeMethod(
                        "on_state_changed",
                        mapOf("name" to "service", "value" to (status != null).toString())
                    )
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
                "stop_input" -> {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                        InputService.ctx?.disableSelf()
                    }
                    InputService.ctx = null
                    Companion.flutterMethodChannel?.invokeMethod(
                        "on_state_changed",
                        mapOf("name" to "input", "value" to InputService.isOpen.toString())
                    )
                    result.success(true)
                }
                "cancel_notification" -> {
                    if (call.arguments is Int) {
                        val id = call.arguments as Int
                        mainService?.cancelNotification(id)
                    } else {
                        result.success(true)
                    }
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
                    rdClipboardManager?.syncClipboard(true)
                    result.success(true)
                }
                // R-G7 (§19): the get/set "Start on boot" platform-channel handlers are
                // removed with the toggle — boot-start is re-homed unconditionally in
                // BootReceiver (RECEIVE_BOOT_COMPLETED alone), so there is no opt to read/write.
                GET_VALUE -> {
                    if (call.arguments is String) {
                        if (call.arguments == KEY_IS_SUPPORT_VOICE_CALL) {
                            result.success(isSupportVoiceCall())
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
