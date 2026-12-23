package com.carriez.flutter_hbb

import ffi.FFI

/**
 * Capture screen,get video and audio,send to rust.
 * Dispatch notifications
 *
 * Inspired by [droidVNC-NG] https://github.com/bk138/droidVNC-NG
 */

import android.Manifest
import android.annotation.SuppressLint
import android.app.*
import android.app.PendingIntent.FLAG_IMMUTABLE
import android.app.PendingIntent.FLAG_UPDATE_CURRENT
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.content.res.Configuration.ORIENTATION_LANDSCAPE
import android.graphics.Color
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR
import android.hardware.display.VirtualDisplay
import android.media.*
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.*
import android.util.Log
import android.view.Surface
import android.view.WindowManager
import androidx.annotation.Keep
import androidx.annotation.RequiresApi
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import kotlin.concurrent.thread
import org.json.JSONException
import org.json.JSONObject
import java.nio.ByteBuffer
import java.time.Duration
import kotlin.math.max
import kotlin.math.min

// R-G8 / R-SV9 (de-brand): the foreground-service notification title carries the fork identity,
// not the bare upstream brand. (The app label / accessibility-service name — the app's own
// identity, not marketing — is left intact; R-G8 names the notification title specifically.)
const val DEFAULT_NOTIFY_TITLE = "RustDesk Hardened Fork"
const val DEFAULT_NOTIFY_TEXT = "Service is running"
const val DEFAULT_NOTIFY_ID = 1
const val NOTIFY_CHANNEL_ID = "RustDesk"
private const val FILE_ACCESS_NOTIFY_ID = 3
private const val CAPTURE_NOTIFY_ID = 4
// A peer can connect again and again, and a dismissed notice would ring each time.
private const val FILE_ACCESS_NOTICE_MILLIS = 30_000L
private const val NOTIFY_ID_OFFSET = 100
private const val FIRST_ATTEMPT_PAUSE_MILLIS = 2_000L
private const val LONGEST_ATTEMPT_PAUSE_MILLIS = 5 * 60_000L

internal fun clientNotificationId(clientId: Int): Int = clientId + NOTIFY_ID_OFFSET

// video const

const val MAX_SCREEN_SIZE = 1200

class MainService : Service() {

    private data class ControlledConnectionAdmission(
        val id: Int,
        val registryGeneration: Long,
        val username: String,
        val peerId: String,
        val authorized: Boolean,
        val connectionType: ControlledConnectionType,
    )

    /**
     * Whoever has proved the password is the owner and may touch whatever he sees, also the questions
     * of Android. What Android itself keeps from an accessibility service stays out of his reach: from
     * Android 16 on that is the answer to its question about the screen capture.
     */
    @Keep
    @Synchronized
    fun rustPointerInput(connectionId: Int, kind: Int, mask: Int, x: Int, y: Int): Boolean {
        val owner = controlledInputOwner(connectionId) ?: return false
        // turn on screen with LEFT_DOWN when screen off. That needs no Input Control.
        if (!powerManager.isInteractive && (kind == 0 || mask == LEFT_DOWN)) {
            Log.d(logTag, "Turn on Screen")
            turnScreenOn()
            return true
        }
        // Input Control can be off, or come back later than this service after a crash. Input is
        // dropped until then. False would end the session.
        val inputService = InputService.ctx ?: return true
        if (!inputService.registerInputOwner(owner)) {
            return true
        } else {
            return when (kind) {
                0 -> { // touch
                    inputService.onTouchInput(owner, mask, x, y)
                }
                1 -> { // mouse
                    inputService.onMouseInput(owner, mask, x, y)
                }
                2 -> { // wheel; mask holds the steps
                    inputService.onWheelInput(owner, x, y, mask shr 16, mask.toShort().toInt())
                    true
                }
                else -> false
            }
        }
    }

    @Keep
    @Synchronized
    fun rustKeyEventInput(connectionId: Int, input: ByteArray): Boolean {
        val owner = controlledInputOwner(connectionId) ?: return false
        val inputService = InputService.ctx ?: return true
        if (!inputService.registerInputOwner(owner)) {
            return true
        }
        return inputService.onKeyEvent(owner, input)
    }

    private fun controlledInputOwner(connectionId: Int): ControlledInputOwner? {
        if (!acceptingControlledConnections ||
            nativeServerGeneration <= 0L
        ) {
            return null
        }
        val registryGeneration =
            controlledCaptureOwners.remoteInputRegistryGeneration(connectionId) ?: return null
        return ControlledInputOwner(nativeServerGeneration, connectionId, registryGeneration)
    }

    @Keep
    @Synchronized
    fun rustAdmitControlledConnection(generation: Long, clientJson: String): Boolean {
        if (generation <= 0L || generation != nativeServerGeneration ||
            !serviceGenerationOwner.isCommitted(generation) || !acceptingControlledConnections
        ) {
            Log.w(logTag, "Rejected controlled connection without an active Service generation")
            return false
        }
        val request = try {
            val jsonObject = JSONObject(clientJson)
            val connectionType = ControlledConnectionType.fromWireTag(
                jsonObject.getJSONObject("conn_type").getString("t")
            ) ?: return false
            ControlledConnectionAdmission(
                jsonObject["id"] as Int,
                jsonObject.getLong("registry_generation"),
                jsonObject["name"] as String,
                jsonObject["peer_id"] as String,
                jsonObject["authorized"] as Boolean,
                connectionType,
            )
        } catch (e: JSONException) {
            Log.e(logTag, "Rejected malformed controlled connection admission", e)
            return false
        } catch (e: ClassCastException) {
            Log.e(logTag, "Rejected wrong-typed controlled connection admission", e)
            return false
        }
        val previousRegistryGeneration = controlledCaptureOwners.registryGeneration(request.id)
        // The Service monitor keeps this preflight and the final map write indivisible from
        // every controlled callback. Retire the old resource owner before publishing the new one.
        if (!controlledCaptureOwners.canUpsert(request.id, request.registryGeneration)) {
            Log.e(logTag, "Rejected invalid or stale controlled capture owner: ${request.id}")
            return false
        }
        if (previousRegistryGeneration != null) {
            try {
                val previousOwner =
                    ControlledInputOwner(generation, request.id, previousRegistryGeneration)
                InputService.ctx?.retireInputOwner(previousOwner)
                val recorderReady = VoiceCallAudioCoordinator.unregisterControlledConnection(
                        generation, request.id, previousRegistryGeneration,
                    )
                if (!VoiceCallAudioCoordinator.isControlledConnectionAbsent(generation, request.id)) {
                    Log.e(logTag, "Failed to retire superseded controlled voice owner: ${request.id}")
                    return false
                }
                if (!recorderReady) {
                    Log.w(logTag, "Audio capture is unavailable after controlled voice retirement")
                }
            } catch (e: RuntimeException) {
                Log.e(logTag, "Failed to retire predecessor resources before controlled admission", e)
                return false
            }
            try {
                cancelNotification(request.id)
            } catch (e: RuntimeException) {
                Log.e(logTag, "Failed to retire predecessor notification", e)
                return false
            }
        }
        if (!controlledCaptureOwners.upsert(
                request.id, request.registryGeneration, request.authorized, request.connectionType,
            )
        ) {
            Log.e(logTag, "Controlled capture owner changed during admission: ${request.id}")
            return false
        }
        connectedDevices[request.id] = listOf(request.username, request.peerId)
            .filter { it.isNotBlank() }
            .joinToString(" - ")
            .ifEmpty { translate("Unknown") }
            .take(60)
        updatePermanentNotification()
        if (request.connectionType.allowsVoiceCall) {
            try {
                if (!VoiceCallAudioCoordinator.registerControlledConnection(
                        generation, request.id, request.registryGeneration,
                    )
                ) {
                    Log.e(logTag, "Failed to register controlled voice owner: ${request.id}")
                }
            } catch (e: RuntimeException) {
                Log.e(logTag, "Failed to register controlled voice owner", e)
            }
        }
        try {
            reconcileControlledCaptureDemand(
                viewerCame = request.authorized && request.connectionType.requiresDesktopCapture,
            )
        } catch (e: RuntimeException) {
            Log.e(logTag, "Failed to reconcile admitted controlled capture demand", e)
        }
        try {
            val type = if (request.connectionType == ControlledConnectionType.FILE_TRANSFER) {
                translate("Transfer file")
            } else {
                translate("Share screen")
            }
            if (request.authorized) {
                onClientAuthorizedNotification(request.id, type, request.username, request.peerId)
            } else {
                loginRequestNotification(request.id, type, request.username, request.peerId)
            }
        } catch (e: RuntimeException) {
            Log.e(logTag, "Failed to publish admitted controlled connection notification", e)
        }
        return true
    }

    /** Whether peers can see all files of this phone. If not, a person there can change that. */
    @Keep
    fun rustHasFileAccess(): Boolean {
        val granted = isPermissionGranted(this, Manifest.permission.MANAGE_EXTERNAL_STORAGE)
        val now = SystemClock.elapsedRealtime()
        if (!granted && now >= nextFileAccessNotice) {
            nextFileAccessNotice = now + FILE_ACCESS_NOTICE_MILLIS
            showNotice(this, FILE_ACCESS_NOTIFY_ID, translate(
                "A device sees only a part of the files, because RustDesk may not access all of them. " +
                    "Open RustDesk and allow it on the page \"Share screen\"."))
        }
        return granted
    }

    @Keep
    @Synchronized
    fun rustSetByName(name: String, arg1: String, arg2: String) {
        when (name) {
            "remove_connection" -> {
                val id = arg1.toIntOrNull()
                val registryGeneration = arg2.toLongOrNull()
                if (id == null || registryGeneration == null) {
                    Log.e(
                        logTag,
                        "Rejected invalid controlled connection removal: $arg1:$arg2",
                    )
                } else if (!controlledCaptureOwners.unregister(id, registryGeneration)) {
                    Log.e(
                        logTag,
                        "Rejected stale controlled connection removal: $id:$registryGeneration",
                    )
                } else {
                    // The capture first: it shows the most.
                    endEach(
                        { reconcileControlledCaptureDemand() },
                        {
                            val owner = ControlledInputOwner(
                                nativeServerGeneration, id, registryGeneration,
                            )
                            InputService.ctx?.retireInputOwner(owner)
                        },
                        {
                            if (!VoiceCallAudioCoordinator.unregisterControlledConnection(
                                    nativeServerGeneration, id, registryGeneration,
                                )
                            ) {
                                Log.e(logTag, "Failed to retire controlled voice owner: $id")
                            }
                        },
                        { cancelNotification(id) },
                        {
                            connectedDevices.remove(id)
                            updatePermanentNotification()
                        },
                    )
                }
            }
            "update_voice_call_state" -> {
                if (!acceptingControlledConnections) {
                    Log.w(logTag, "Rejected controlled voice update while service is stopping")
                    return
                }
                try {
                    val jsonObject = JSONObject(arg1)
                    val id = jsonObject["id"] as Int
                    val registryGeneration = jsonObject.getLong("registry_generation")
                    val username = jsonObject["name"] as String
                    val peerId = jsonObject["peer_id"] as String
                    val inVoiceCall = jsonObject["in_voice_call"] as Boolean
                    val incomingVoiceCall = jsonObject["incoming_voice_call"] as Boolean
                    if (!controlledCaptureOwners.isCurrent(id, registryGeneration)) {
                        Log.e(
                            logTag,
                            "Rejected stale controlled voice update: $id:$registryGeneration",
                        )
                        return
                    }
                    if (!VoiceCallAudioCoordinator.setControlledVoiceCallActive(
                            nativeServerGeneration,
                            id,
                            registryGeneration,
                            inVoiceCall,
                        )
                    ) {
                        Log.e(logTag, "Failed to reconcile controlled voice-call owner: $id")
                        callFlutter("msgbox", mapOf(
                            "type" to "custom-nook-nocancel-hasclose-error",
                            "title" to "Voice call",
                            "text" to "Failed to update voice-call audio."))
                    }
                    if (incomingVoiceCall) {
                        voiceCallRequestNotification(id, "Voice Call Request", username, peerId)
                    } else {
                        cancelNotification(id)
                    }
                } catch (e: JSONException) {
                    e.printStackTrace()
                }
            }
            else -> {
            }
        }
    }

    /** Runs every step, also after one that failed. Each takes something from a removed peer. */
    private fun endEach(vararg steps: () -> Unit) {
        for (step in steps) {
            try {
                step()
            } catch (e: RuntimeException) {
                Log.e(logTag, "Failed to end a part of a removed controlled connection", e)
            }
        }
    }

    /**
     * The exact native listener worker calls this only after start_server() has returned and its
     * Tokio runtime has been destroyed. Keep the JNI callback itself non-blocking and finish the
     * generation-bound retirement on Android's main looper, where Service state is owned.
     */
    @Keep
    fun rustListenerWorkerStopped(generation: Long) {
        Handler(Looper.getMainLooper()).post {
            listenerWorker.ended(generation)
            reconcileStoppedListenerWorker(generation)
            current?.starts?.proceed()
        }
    }

    @Keep
    @Synchronized
    fun rustSetHalfScale(halfScale: Boolean) {
        if (isHalfScale != halfScale) {
            isHalfScale = halfScale
            updateScreenInfo(resources.configuration.orientation)
        }
    }

    /**
     * A viewer lacks a picture, or asks for a new one. The screen capture gives one only when something changes, and with each
     * new surface. Pictures of Input Control come by themselves.
     */
    @Keep
    @Synchronized
    fun rustRenewPicture() {
        val display = virtualDisplay
        if (!captureActive || screenshots != null || display == null || !powerManager.isInteractive) {
            return
        }
        val formerReader = imageReader
        val formerSurface = surface
        surface = createSurface() ?: return
        try {
            display.setSurface(surface)
        } catch (e: RuntimeException) {
            Log.w(logTag, "The screen capture does not go on, and begins anew", e)
            formerReader?.close()
            formerSurface?.release()
            stopCapturePipeline(keepReusableDisplay = false)
            startCapture()
            return
        }
        formerReader?.close()
        // After the reader, as in stopCapturePipeline.
        formerSurface?.release()
    }

    private var serviceThread: HandlerThread? = null
    private var serviceHandler: Handler? = null
    @Volatile
    private var nativeServerGeneration = 0L

    private val powerManager: PowerManager by lazy { applicationContext.getSystemService(Context.POWER_SERVICE) as PowerManager }
    /**
     * Keeps the screen on while somebody controls this phone, whichever app is in front. Without input
     * it gets dim after the time that is set on the phone, and bright again with the next one. That
     * changes the light behind the picture and not the picture that the viewer gets.
     */
    private val screenWakeLock: PowerManager.WakeLock by lazy {
        powerManager.newWakeLock(
            PowerManager.ACQUIRE_CAUSES_WAKEUP or PowerManager.SCREEN_DIM_WAKE_LOCK,
            "rustdesk:wakelock",
        ).apply { setReferenceCounted(false) }
    }
    private val networkKeepaliveWakeLock: PowerManager.WakeLock by lazy {
        powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "rustdesk:network-keepalive").apply {
            setReferenceCounted(false)
        }
    }
    companion object {
        private val statusOwner = MainServiceStatusOwner()

        /** The service that Android runs now, also while it still waits for [ending]. */
        @Volatile
        private var current: MainService? = null

        /** A destroyed service whose listener has not ended yet. It still owns the native side. */
        private var ending: MainService? = null

        private val listenerWorker = ListenerWorker()

        internal val isRunning: Boolean
            get() = current != null

        /** The status of the current service only. A failed cleanup can leave that of an older one. */
        internal fun currentStatus(): MainServiceStatus? =
            statusOwner.snapshot()?.takeIf { it.generation == current?.nativeServerGeneration }

        /** Repeats the cleanup of a stopped service. It has an effect only if the listener has ended. */
        internal fun finishEnding() {
            ending?.finishDestruction()
        }

        /** Tells the page whether a service runs, so that it can offer Stop. */
        internal fun publishRunning() = publishState("service", isRunning)

        private fun publishState(name: String, value: Boolean) =
            callFlutter("on_state_changed", mapOf("name" to name, "value" to value.toString()))

        /** Flutter throws if it is called on another thread, and Rust calls this service on its own. */
        private fun callFlutter(method: String, arguments: Map<String, String>) {
            Handler(Looper.getMainLooper()).post {
                MainActivity.flutterMethodChannel?.invokeMethod(method, arguments)
            }
        }

        /** Input Control works again, for example after a crash. It can also show the screen. */
        internal fun inputControlStarted() {
            current?.resumeCapture()
        }

        /** Without Input Control there are no screenshots, and nobody may get an earlier one. */
        internal fun inputControlEnded() {
            current?.endScreenshots()
        }
    }

    private val logTag = "LOG_SERVICE"

    private var reuseVirtualDisplay = Build.VERSION.SDK_INT > 33

    // video
    private var mediaProjection: MediaProjection? = null
    private var mediaProjectionCallback: MediaProjection.Callback? = null
    @Volatile
    private var captureRequested = false
    @Volatile
    private var captureActive = false
    @Volatile
    private var nextFileAccessNotice = 0L
    @Volatile
    private var acceptingControlledConnections = false
    @Volatile
    private var nativeCallbackContextReady = false
    @Volatile
    private var destroying = false
    private var lastStartId = 0
    private val starts = MainServiceStarts<Pair<Intent?, Int>>(
        listenerWorker,
        attempt = { (intent, startId) -> start(intent, startId) },
        giveUp = { tryAgainLater() },
    )
    // JNI callbacks synchronize on this Service while native code holds a read lease on its
    // callback owner. Startup/retirement therefore use a distinct lock before taking native write
    // ownership; sharing the Service monitor would invert those locks during teardown.
    private val controlledServiceGenerationLock = Any()
    private val serviceGenerationOwner = MainServiceGenerationOwner()
    private val controlledCaptureOwners = ControlledCaptureOwnerState()

    /** Who is connected, for the permanent notification. */
    private val connectedDevices = LinkedHashMap<Int, String>()
    private var inForeground = false
    private var surface: Surface? = null
    private var imageReader: ImageReader? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var screenshots: ScreenshotCapture? = null

    // The next attempt when this service cannot accept connections.
    private val mainHandler = Handler(Looper.getMainLooper())
    private val nextAttempt = Runnable { starts.add(Pair(null, lastStartId)) }
    private var attemptPause = FIRST_ATTEMPT_PAUSE_MILLIS
    private var startedAt = 0L // or 0 while the service cannot accept connections

    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != Intent.ACTION_SCREEN_ON) {
                InputService.ctx?.lockScreenIsOver()
            }
            if (intent.action == Intent.ACTION_USER_PRESENT) onUnlocked() else screenChanged()
        }
    }

    // notification
    private lateinit var notificationManager: NotificationManager
    private lateinit var notificationChannel: String
    private lateinit var notificationBuilder: NotificationCompat.Builder

    @SuppressLint("WakelockTimeout")
    private fun acquireNetworkKeepaliveWakeLock() {
        if (!networkKeepaliveWakeLock.isHeld) {
            networkKeepaliveWakeLock.acquire()
            Log.i(logTag, "R-T13: acquired partial wakelock for TCP keepalive")
        }
    }

    private fun releaseNetworkKeepaliveWakeLock() {
        if (networkKeepaliveWakeLock.isHeld) {
            networkKeepaliveWakeLock.release()
            Log.i(logTag, "R-T13: released partial wakelock for TCP keepalive")
        }
    }

    private fun initializeControlledServiceGeneration(): Boolean =
        synchronized(controlledServiceGenerationLock) {
            initializeControlledServiceGenerationLocked()
        }

    private fun quiesceControlledConnectionAdmission(generation: Long, reason: String) {
        acceptingControlledConnections = false
        if (generation > 0L && !requestListenerStop(generation)) {
            Log.e(logTag, "Could not quiesce controlled connection admission ($reason)")
        }
    }

    private fun requestListenerStop(generation: Long): Boolean {
        val accepted = FFI.deactivateServer(this, generation)
        if (accepted) {
            listenerWorker.stopRequested(generation)
        }
        return accepted
    }

    private fun initializeControlledServiceGenerationLocked(): Boolean {
        if (!nativeCallbackContextReady) {
            nativeCallbackContextReady = FFI.init(this, applicationContext)
        }
        if (!nativeCallbackContextReady) {
            Log.e(logTag, "Cannot start MainService without its exact native callback context")
            return false
        }
        var callbackWorkerReady = serviceThread?.isAlive == true && serviceHandler != null
        val currentGeneration = nativeServerGeneration
        if (currentGeneration > 0L) {
            if (serviceGenerationOwner.isCommitted(currentGeneration) &&
                callbackWorkerReady &&
                FFI.isServerGenerationActive(this, currentGeneration)
            ) {
                return true
            }
            Log.e(
                logTag,
                "Retiring an incomplete or inactive MainService generation before explicit retry",
            )
            quiesceControlledConnectionAdmission(currentGeneration, "incomplete generation before retry")
            val resourcesRetired = retireControlledConnectionResourcesForRetry(
                currentGeneration,
                keepProjection = callbackWorkerReady,
            )
            if (!callbackWorkerReady) {
                stopServiceCallbackThread()
            }
            if (!resourcesRetired) {
                return false
            }
            if (!retireControlledServiceGeneration(
                    currentGeneration,
                    "incomplete generation before retry",
                )
            ) {
                return false
            }
        }
        if (!callbackWorkerReady) {
            if (mediaProjection != null || mediaProjectionCallback != null) {
                releaseCaptureResources()
            }
            stopServiceCallbackThread()
            callbackWorkerReady = startServiceCallbackThread()
            if (!callbackWorkerReady) {
                Log.e(logTag, "Cannot start MainService without its exact callback worker")
                return false
            }
        }

        acceptingControlledConnections = false
        val generation = FFI.startServer(this)
        if (generation <= 0L) {
            Log.e(logTag, "Failed to bind the native server to this MainService generation")
            return false
        }
        nativeServerGeneration = generation
        if (!serviceGenerationOwner.beginReservation(generation)) {
            Log.e(logTag, "Failed to own the new MainService native generation reservation")
            retireUnownedNativeGenerationLocked(generation, "Kotlin reservation failure")
            return false
        }
        if (!publishScreenInfo()) {
            Log.e(logTag, "Failed to publish screen information for this MainService generation")
            retireControlledServiceGeneration(generation, "screen publication failure")
            return false
        }
        if (!serviceGenerationOwner.noteStatusAttempt(generation)) {
            Log.e(logTag, "Failed to record MainService status publication ownership")
            retireControlledServiceGeneration(generation, "status ownership failure")
            return false
        }
        if (!statusOwner.begin(generation)) {
            Log.e(logTag, "Failed to bind process-wide status to this MainService generation")
            retireControlledServiceGeneration(generation, "status publication failure")
            return false
        }
        if (!publishRetainedMediaProjectionStatus(generation)) {
            Log.e(logTag, "Failed to transfer retained MediaProjection status to this MainService generation")
            retireControlledServiceGeneration(generation, "MediaProjection status transfer failure")
            return false
        }
        if (!serviceGenerationOwner.noteVoiceAttempt(generation)) {
            Log.e(logTag, "Failed to record MainService audio publication ownership")
            retireControlledServiceGeneration(generation, "audio ownership failure")
            return false
        }
        if (!VoiceCallAudioCoordinator.beginControlledServiceGeneration(generation)) {
            Log.e(logTag, "Failed to bind process-wide audio ownership to this MainService generation")
            retireControlledServiceGeneration(generation, "audio publication failure")
            return false
        }
        if (!serviceGenerationOwner.noteActivationAttempt(generation)) {
            Log.e(logTag, "Failed to record MainService listener activation ownership")
            retireControlledServiceGeneration(generation, "listener activation ownership failure")
            return false
        }
        if (!serviceGenerationOwner.commit(generation)) {
            Log.e(logTag, "Failed to commit the complete MainService generation")
            retireControlledServiceGeneration(generation, "generation commit failure")
            return false
        }
        acceptingControlledConnections = true
        if (!FFI.activateServer(this, generation)) {
            acceptingControlledConnections = false
            Log.e(logTag, "Failed to activate the exact MainService listener generation")
            retireControlledServiceGeneration(generation, "listener activation failure")
            return false
        }
        listenerWorker.started(generation)
        return true
    }

    private fun retireControlledServiceGeneration(generation: Long, reason: String): Boolean =
        synchronized(controlledServiceGenerationLock) {
            retireControlledServiceGenerationLocked(generation, reason)
        }

    private fun retireControlledServiceGenerationLocked(
        generation: Long,
        reason: String,
    ): Boolean {
        acceptingControlledConnections = false
        val retirement = serviceGenerationOwner.beginRetirement(generation)
        if (retirement == null) {
            Log.e(logTag, "Rejected unknown MainService generation retirement: $generation ($reason)")
            if (nativeServerGeneration != generation ||
                serviceGenerationOwner.hasActiveGeneration()
            ) {
                return false
            }
            return retireUnownedNativeGenerationLocked(generation, reason)
        }

        if (!requestListenerStop(retirement.generation)) {
            Log.e(logTag, "Failed to deactivate the exact MainService listener ($reason)")
            return false
        }
        var retired = true
        if (retirement.retireVoice &&
            !VoiceCallAudioCoordinator.clearControlledConnections(retirement.generation)
        ) {
            Log.e(logTag, "Failed to retire exact controlled audio ownership ($reason)")
            retired = false
        }
        if (retirement.retireStatus &&
            !statusOwner.retireOrConfirmInactive(retirement.generation)
        ) {
            Log.e(logTag, "Failed to retire exact MainService status ownership ($reason)")
            retired = false
        }
        if (!retired) {
            return false
        }
        if (!FFI.retireServerGeneration(this, retirement.generation)) {
            Log.e(logTag, "Failed to finalize the exact native MainService generation ($reason)")
            return false
        }
        // The native side finalizes a generation only after its worker has ended.
        listenerWorker.ended(retirement.generation)
        if (!serviceGenerationOwner.completeRetirement(retirement.generation)) {
            Log.e(logTag, "Failed to complete exact MainService generation retirement ($reason)")
            return false
        }
        if (nativeServerGeneration == retirement.generation) {
            nativeServerGeneration = 0L
        }
        return true
    }

    /** The listener of [generation] has ended: because of Stop, or by itself. */
    private fun reconcileStoppedListenerWorker(generation: Long) {
        if (generation <= 0L || nativeServerGeneration != generation) {
            Log.d(logTag, "Ignored stale listener-worker terminal callback for generation $generation")
            return
        }
        if (destroying) {
            finishDestruction()
            return
        }
        synchronized(controlledServiceGenerationLock) {
            quiesceControlledConnectionAdmission(generation, "listener worker stopped")
            if (!retireControlledConnectionResourcesForRetry(generation) ||
                !retireControlledServiceGenerationLocked(
                    generation,
                    "native listener worker terminal convergence",
                )
            ) {
                Log.e(logTag, "Could not reconcile terminal listener worker generation $generation")
            }
        }
        if (!starts.isWaiting) {
            tryAgainLater()
        }
    }

    /**
     * Gives up the native side, so that the next service can start. This fails while the listener of
     * this destroyed service runs. Its end, a further Stop and the next start repeat it.
     */
    private fun finishDestruction() {
        val generation = nativeServerGeneration
        if (generation > 0L &&
            !retireControlledServiceGeneration(generation, "repeated MainService destruction")
        ) {
            return
        }
        if (!FFI.releaseService(this)) {
            Log.e(logTag, "Could not release the callback authority of a destroyed MainService")
            return
        }
        nativeCallbackContextReady = false
        ending = null
    }

    private fun retireUnownedNativeGenerationLocked(
        generation: Long,
        reason: String,
    ): Boolean {
        if (!FFI.deactivateServer(this, generation)) {
            Log.e(logTag, "Failed to deactivate an unowned native listener generation ($reason)")
            return false
        }
        if (!FFI.retireServerGeneration(this, generation)) {
            Log.e(logTag, "Failed to finalize an unowned native generation ($reason)")
            return false
        }
        if (nativeServerGeneration == generation) {
            nativeServerGeneration = 0L
        }
        return true
    }

    @Synchronized
    private fun retireControlledConnectionResourcesForRetry(
        generation: Long,
        keepProjection: Boolean = true,
    ): Boolean {
        if (generation <= 0L || nativeServerGeneration != generation) {
            Log.e(logTag, "Rejected controlled resource retirement for stale generation $generation")
            return false
        }
        acceptingControlledConnections = false
        controlledCaptureOwners.clear()
        connectedDevices.clear()
        updatePermanentNotification()
        InputService.ctx?.retireServiceGeneration(generation)
        endCaptureRequest()
        val pipelineRetired = stopCapturePipeline(
            keepReusableDisplay = keepProjection && reuseVirtualDisplay,
        )
        if (!pipelineRetired) {
            Log.e(logTag, "Failed to retire the old generation capture pipeline")
        }
        if (!keepProjection) {
            // A projection callback registered on a dead worker cannot be transferred safely.
            // Release the complete display/projection owner; fresh consent remains explicit.
            releaseMediaProjection()
        }
        return pipelineRetired
    }

    @Synchronized
    private fun publishRetainedMediaProjectionStatus(generation: Long): Boolean {
        val projectionPresent = mediaProjection != null
        val callbackPresent = mediaProjectionCallback != null
        if (projectionPresent != callbackPresent) {
            Log.e(logTag, "Discarding an incomplete retained MediaProjection owner")
            releaseMediaProjection()
            return true
        }
        return !projectionPresent || statusOwner.setMediaProjectionReady(generation, true)
    }

    override fun onCreate() {
        super.onCreate()
        current = this
        Log.d(logTag,"MainService onCreate, sdk int:${Build.VERSION.SDK_INT} reuseVirtualDisplay:$reuseVirtualDisplay")
        if (!VoiceCallAudioCoordinator.initialize(applicationContext)) {
            Log.e(logTag, "Failed to initialize process-wide audio capture ownership")
        }
        if (!startServiceCallbackThread()) {
            Log.e(logTag, "Failed to start the exact MainService callback worker")
        }
        updateScreenInfo(resources.configuration.orientation)
        initNotification()
        // Protected broadcasts of the system, so no other app can send them.
        registerReceiver(screenReceiver, IntentFilter(Intent.ACTION_USER_PRESENT).apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
        })
    }

    private fun startServiceCallbackThread(): Boolean {
        if (serviceThread != null || serviceHandler != null) {
            return serviceThread?.isAlive == true && serviceHandler != null
        }
        val thread = HandlerThread("Service", Process.THREAD_PRIORITY_BACKGROUND)
        serviceThread = thread
        return try {
            thread.start()
            val looper = thread.looper
            if (looper == null) {
                stopServiceCallbackThread()
                false
            } else {
                serviceHandler = Handler(looper)
                true
            }
        } catch (error: RuntimeException) {
            Log.e(logTag, "Failed to construct the MainService callback worker", error)
            stopServiceCallbackThread()
            false
        }
    }

    private fun stopServiceCallbackThread() {
        val thread = serviceThread
        serviceHandler = null
        serviceThread = null
        if (thread == null) {
            return
        }

        // Capture and projection ownership has already been retired. Discard callbacks that were
        // queued for that old state, then wait for the exact callback already in flight to finish.
        if (!thread.quit() && thread.isAlive) {
            Log.e(logTag, "Failed to request MainService callback worker termination")
        }
        var interrupted = false
        while (thread.isAlive) {
            try {
                thread.join()
            } catch (e: InterruptedException) {
                interrupted = true
            }
        }
        if (interrupted) {
            Thread.currentThread().interrupt()
            Log.w(logTag, "Interrupted while joining the MainService callback worker")
        }
    }

    override fun onDestroy() {
        destroying = true
        current = null
        mainHandler.removeCallbacks(nextAttempt)
        unregisterReceiver(screenReceiver)
        PermissionRequestTransparentActivity.dismissAll()
        val generation = nativeServerGeneration
        quiesceControlledConnectionAdmission(generation, "MainService destruction")
        publishRunning()
        releaseControlledConnectionResources()
        stopServiceCallbackThread()
        val generationRetired = generation <= 0L ||
            retireControlledServiceGeneration(generation, "MainService destruction")
        checkMediaPermission()
        releaseNetworkKeepaliveWakeLock()
        if (nativeCallbackContextReady && generationRetired && FFI.releaseService(this)) {
            nativeCallbackContextReady = false
        }
        if (nativeCallbackContextReady) {
            // Usual after Stop: the listener needs a moment to end, and then calls back.
            Log.i(logTag, "MainService destruction retained incomplete generation authority")
            ending = this
        }
        super.onDestroy()
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        super.onTaskRemoved(rootIntent)
        // Android reports every task of the app: also the one of the capture prompt, which it removes
        // as soon as the person leaves it, and an old card of MainActivity. The sessions belong to the
        // running instance and end only with its task.
        if (MainActivity.runningTask(this) != null) {
            return
        }
        // Removing the Android task does not stop this foreground service, and therefore does not
        // kill the process that owns librustdesk's static outgoing-session table. Consume only
        // owner pairs recorded by stopped Activities. Generation + isolate UUID binding makes this
        // safe even when an obsolete task callback arrives after a replacement Activity starts.
        for (owner in MainActivity.takeStoppedClientSessionOwners()) {
            if (!VoiceCallAudioCoordinator.unregisterOutgoingOwner(owner.toVoiceCallOwner())) {
                Log.e(logTag, "Failed to reconcile removed-task voice-call owner ${owner.generation}")
            }
            val retiredSessions = FFI.retireClientSessions(owner.generation, owner.sessionId)
            if (retiredSessions > 0) {
                Log.i(logTag, "Retired $retiredSessions outgoing client peer session(s) for removed task owner ${owner.generation}")
            }
        }
    }

    private var isHalfScale: Boolean? = null;

    private fun publishScreenInfo(): Boolean {
        val generation = nativeServerGeneration
        return generation > 0L && FFI.updateScreenInfo(
            generation,
            SCREEN_INFO.width,
            SCREEN_INFO.height,
            SCREEN_INFO.scale,
        )
    }

    @Synchronized
    private fun updateScreenInfo(orientation: Int) {
        var w: Int
        var h: Int
        var dpi: Int
        val bounds = getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
        w = bounds.width()
        h = bounds.height()
        dpi = resources.configuration.densityDpi

        val max = max(w,h)
        val min = min(w,h)
        if (orientation == ORIENTATION_LANDSCAPE) {
            w = max
            h = min
        } else {
            w = min
            h = max
        }
        Log.d(logTag,"updateScreenInfo:w:$w,h:$h")
        var scale = 1
        if (w != 0 && h != 0) {
            if (isHalfScale == true && (w > MAX_SCREEN_SIZE || h > MAX_SCREEN_SIZE)) {
                scale = 2
                w /= scale
                h /= scale
                dpi /= scale
            }
            if (SCREEN_INFO.width != w ||
                SCREEN_INFO.height != h ||
                SCREEN_INFO.scale != scale ||
                SCREEN_INFO.dpi != dpi
            ) {
                SCREEN_INFO.width = w
                SCREEN_INFO.height = h
                SCREEN_INFO.scale = scale
                SCREEN_INFO.dpi = dpi
                if (nativeServerGeneration > 0L && !publishScreenInfo()) {
                    Log.d(logTag, "Ignored screen update from stale MainService generation")
                }
                if (captureActive) {
                    stopCapturePipeline()
                    if (captureRequested) {
                        startCapture()
                    }
                }
            }

        }
    }

    // Started only. A binding could keep the service alive after Stop.
    override fun onBind(intent: Intent): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Log.d("whichService", "this service: ${Thread.currentThread()}")
        super.onStartCommand(intent, flags, startId)
        lastStartId = startId
        if (intent?.action == ACT_KEEP_SERVICE && inForeground) {
            // It runs. Publishing the notification again would ring where somebody has removed it.
            BeforeUnlock.serviceStillRuns(applicationContext)
            return START_STICKY
        }
        // A foreground-service start must publish its notification promptly.
        if (!createForegroundNotification()) {
            ServiceKeeper.startRefused(this)
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        if (intent?.action == ACT_KEEP_SERVICE && !ServiceKeeper.shouldRun(this)) {
            Log.i(logTag, "A person has stopped the service, so it does not come back by itself")
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        publishRunning()
        finishEnding()
        starts.add(Pair(intent, startId))
        if (starts.isWaiting) {
            Log.i(logTag, "Start $startId waits until the older listener has ended")
        }
        // From now on only Stop ends it, see [ServiceKeeper].
        ServiceKeeper.serviceRuns(this)
        return START_STICKY
    }

    /** One attempt of a start, see [MainServiceStarts]. */
    private fun start(intent: Intent?, startId: Int): Boolean {
        if (!initializeControlledServiceGeneration()) {
            return false
        }
        if (startedAt == 0L) {
            startedAt = SystemClock.elapsedRealtime()
        }
        mainHandler.removeCallbacks(nextAttempt)
        acquireNetworkKeepaliveWakeLock()
        if (intent?.action == ACT_ENSURE_CONTROLLED_SERVICE) {
            Log.d(logTag, "controlled service health check: $startId")
            checkMediaPermission()
        } else if (intent?.action == ACT_INIT_MEDIA_PROJECTION_AND_SERVICE) {
            Log.d(logTag, "service starting: ${startId}:${Thread.currentThread()}")
            val mediaProjectionManager =
                getSystemService(MEDIA_PROJECTION_SERVICE) as MediaProjectionManager

            intent.getParcelableExtra<Intent>(EXT_MEDIA_PROJECTION_RES_INTENT)?.let {
                val projection = try {
                    mediaProjectionManager.getMediaProjection(Activity.RESULT_OK, it)
                } catch (e: RuntimeException) {
                    Log.e(logTag, "Failed to obtain MediaProjection from fresh consent", e)
                    null
                }
                if (projection == null) {
                    Log.e(logTag, "Fresh MediaProjection consent returned no projection")
                    checkMediaPermission()
                } else {
                    installMediaProjection(projection)
                }
            }
        }
        return true
    }

    /**
     * The service cannot accept connections, or cannot do it any more. It tries again without an end
     * and with growing pauses. The page shows meanwhile why the port is closed.
     */
    private fun tryAgainLater() {
        if (startedAt != 0L && SystemClock.elapsedRealtime() - startedAt > LONGEST_ATTEMPT_PAUSE_MILLIS) {
            attemptPause = FIRST_ATTEMPT_PAUSE_MILLIS
        }
        startedAt = 0L
        Log.w(logTag, "The service cannot accept connections; next attempt in $attemptPause ms")
        mainHandler.removeCallbacks(nextAttempt)
        mainHandler.postDelayed(nextAttempt, attemptPause)
        attemptPause = min(attemptPause * 2, LONGEST_ATTEMPT_PAUSE_MILLIS)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        updateScreenInfo(newConfig.orientation)
    }

    /**
     * Asks Android for the screen capture, which is faster than [ScreenshotCapture] and has sound.
     *
     * The owner at the other end sees the question and can answer it. Where Android ignores the answer
     * of an accessibility service, the question would only cover the screen. A notice offers it to a
     * person at the phone instead. Behind a locked screen both wait for [onUnlocked].
     *
     * Without Input Control nobody can answer from afar, and Android ignores the question of an app that is
     * not in front. So the notice comes in any case.
     */
    private fun askForCapture() {
        if (getSystemService(KeyguardManager::class.java).isKeyguardLocked) {
            return
        }
        val isSeen = InputService.isOpen
        val canBeAnswered = isSeen && !ignoresTapsFromAfar()
        if (canBeAnswered || !isSeen) {
            startActivity(captureQuestion())
        }
        if (!canBeAnswered) {
            val text = if (isSeen) {
                "A connected device sees this screen slowly and without sound. Tap to share it fully."
            } else {
                "A connected device sees nothing of this screen. Tap to share it."
            }
            showNotice(this, CAPTURE_NOTIFY_ID, translate(text), captureQuestion())
        }
    }

    /**
     * Whether Android keeps the touches of an accessibility service from its question. It always does
     * from version 36.1 on, the second release of Android 16. In the first release that was a switch
     * for the maker of the phone, and Android's own images had it off.
     */
    private fun ignoresTapsFromAfar(): Boolean {
        if (Build.VERSION.SDK_INT != 36) {
            return Build.VERSION.SDK_INT > 36
        }
        // A public field, but younger than the SDK that this app is compiled with.
        return Build.VERSION::class.java.getField("SDK_INT_FULL").getInt(null) > 36 * 100_000
    }

    @Synchronized
    private fun onUnlocked() {
        if (captureRequested && mediaProjection == null) {
            askForCapture()
        }
    }

    private fun captureQuestion() =
        Intent(this, PermissionRequestTransparentActivity::class.java).apply {
            action = ACT_REQUEST_MEDIA_PROJECTION
            // Android takes its question away when somebody opens another app, but the Activity that
            // asked stays. Without MULTIPLE_TASK the next question would only wake that one, and it
            // would end with the old answer and show nothing.
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_MULTIPLE_TASK
            putExtra(EXT_FOR_RUNNING_SERVICE, true)
        }

    @SuppressLint("WrongConstant")
    private fun createSurface(): Surface? {
        // R-D7a: useVP9 excised — the raw ImageReader is the single capture encoder.
        Log.d(logTag, "ImageReader.newInstance:INFO:$SCREEN_INFO")
        val captureGeneration = nativeServerGeneration
        if (captureGeneration <= 0L) {
            Log.w(logTag, "Refusing to create an ImageReader without a MainService generation")
            return null
        }
        imageReader =
            ImageReader.newInstance(
                SCREEN_INFO.width,
                SCREEN_INFO.height,
                PixelFormat.RGBA_8888,
                4
            ).apply {
                setOnImageAvailableListener({ callbackReader: ImageReader ->
                    try {
                        synchronized(this@MainService) {
                            if (!captureActive ||
                                nativeServerGeneration != captureGeneration ||
                                this@MainService.imageReader !== callbackReader
                            ) {
                                return@synchronized
                            }
                            // If not call acquireLatestImage, listener will not be called again.
                            val image = callbackReader.acquireLatestImage() ?: return@synchronized
                            image.use { publish(captureGeneration, it) }
                        }
                    } catch (e: java.lang.Exception) {
                        Log.w(logTag, "Failed to consume the current ImageReader frame", e)
                    }
                }, serviceHandler)
            }
        Log.d(logTag, "ImageReader.setOnImageAvailableListener done")
        return imageReader?.surface
    }

    private fun publish(generation: Long, image: Image) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE && publishWithoutFence(generation, image)) {
            return
        }
        val buffer = image.planes[0].buffer
        buffer.rewind()
        FFI.onVideoFrameUpdate(generation, buffer)
    }

    /**
     * Each picture comes with a fence, a file that says when it is drawn. [Image.getPlanes] gives a copy of it to the graphics
     * driver, which has to close it. The one of the emulator with Android 16 does not: after 17 minutes of video the app had no
     * files left, the picture stood still for good, and the next window ended the app. So no driver gets one. Before Android 14
     * the system closes it itself.
     */
    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun publishWithoutFence(generation: Long, image: Image): Boolean {
        val isDrawn = image.fence.use { !it.isValid || it.await(Duration.ofSeconds(1)) }
        return isDrawn && image.hardwareBuffer?.use { FFI.onHardwarePicture(generation, it) } == true
    }

    @Synchronized
    private fun endScreenshots() {
        if (screenshots != null) {
            stopCapturePipeline()
        }
    }

    @Synchronized
    private fun resumeCapture() {
        if (captureRequested) {
            startCapture()
        }
    }

    @Synchronized
    private fun startCapture() {
        if (captureActive) {
            return
        }
        updateScreenInfo(resources.configuration.orientation)
        captureActive = startScreenCapture() || startScreenshots()
        tellCaptureTrouble()
        checkMediaPermission()
    }

    /**
     * A screen that rests gives no pictures either, so only this service knows why there are none. The viewers read it on the
     * picture, which may be old by then.
     */
    @Synchronized
    private fun tellCaptureTrouble() {
        val trouble = captureTrouble(
            isWanted = captureRequested,
            isScreenOn = powerManager.isInteractive,
            isActive = captureActive,
            isRefused = screenshots?.isRefused == true,
        )
        FFI.setCaptureTrouble(nativeServerGeneration, trouble.ordinal)
    }

    @Synchronized
    private fun screenChanged() {
        tellCaptureTrouble()
        screenshots?.start()
    }

    /** Shows the screen through Input Control while Android gives no screen capture. */
    private fun startScreenshots(): Boolean {
        val generation = nativeServerGeneration
        val handler = serviceHandler
        if (handler == null || !InputService.isOpen || !FFI.setVideoFrameRawEnable(generation, true)) {
            return false
        }
        Log.i(logTag, "Without a screen capture, Input Control shows the screen")
        var pixels: PixelBuffer? = null
        screenshots = ScreenshotCapture(
            handler,
            isScreenOn = { powerManager.isInteractive },
            refusedChanged = { tellCaptureTrouble() },
        ) { picture ->
            val (width, height) = SCREEN_INFO
            val buffer = pixels?.takeIf { it.width == width && it.height == height }
                ?: PixelBuffer(width, height).also { pixels = it }
            val frame = buffer.draw(picture)
            synchronized(this) {
                if (captureActive && screenshots != null && nativeServerGeneration == generation &&
                    SCREEN_INFO.width == width && SCREEN_INFO.height == height
                ) {
                    FFI.onVideoFrameUpdate(generation, frame)
                }
            }
        }.also { it.start() }
        return true
    }

    private fun startScreenCapture(): Boolean {
        val projection = mediaProjection ?: return false
        Log.d(logTag, "Start Capture")
        surface = createSurface()

        if (!startRawVideoRecorder(projection)) {
            Log.w(logTag, "startCapture failed before VirtualDisplay became active")
            releaseCaptureResources(clearCaptureRequest = false)
            askForCapture()
            return false
        }

        if (!FFI.setVideoFrameRawEnable(nativeServerGeneration, true)) {
            Log.w(logTag, "Rejected raw-video start from stale MainService generation")
            stopCapturePipeline(keepReusableDisplay = false)
            return false
        }

        try {
            if (!VoiceCallAudioCoordinator.setPlaybackCaptureProjection(
                    nativeServerGeneration,
                    projection,
                )
            ) {
                Log.w(logTag, "Failed to start playback audio capture")
            }
        } catch (e: RuntimeException) {
            // Audio is optional. A device-specific audio failure must not leave an already
            // active VirtualDisplay recorded as an inactive screen-capture pipeline.
            Log.w(logTag, "Audio capture failed; continuing with screen capture", e)
        }
        return true
    }

    /**
     * Each viewer that comes is asked, not only the first: the session of one that was cut off goes
     * on for a while, and the question may have gone unanswered before.
     */
    @Synchronized
    private fun reconcileControlledCaptureDemand(viewerCame: Boolean = false) {
        val firstViewer = !captureRequested
        captureRequested = controlledCaptureOwners.requiresDesktopCapture
        if (captureRequested) {
            if (firstViewer) {
                turnScreenOn()
            }
            val hadConsent = mediaProjection != null
            startCapture()
            if (viewerCame && !hadConsent) {
                askForCapture()
            }
        } else {
            endCaptureRequest()
            stopCapturePipeline()
        }
    }

    private fun endCaptureRequest() {
        captureRequested = false
        screenWakeLock.release()
        notificationManager.cancel(CAPTURE_NOTIFY_ID)
    }

    /** Also when it is held already: only a new request turns on a screen that somebody has turned off. */
    @SuppressLint("WakelockTimeout")
    private fun turnScreenOn() {
        screenWakeLock.release()
        screenWakeLock.acquire()
    }

    @Synchronized
    private fun stopCapturePipeline(keepReusableDisplay: Boolean = reuseVirtualDisplay): Boolean {
        Log.d(logTag, "Stop Capture")
        var retired = true
        if (!FFI.setVideoFrameRawEnable(nativeServerGeneration, false)) {
            Log.d(logTag, "Ignored raw-video stop from stale MainService generation")
            retired = false
        }
        captureActive = false
        screenshots?.stop()
        screenshots = null
        tellCaptureTrouble()
        if (keepReusableDisplay) {
            try {
                virtualDisplay?.setSurface(null)
            } catch (e: RuntimeException) {
                Log.w(logTag, "Failed to detach stopped VirtualDisplay; releasing it", e)
                virtualDisplay?.release()
                virtualDisplay = null
            }
        } else {
            virtualDisplay?.release()
            virtualDisplay = null
        }
        imageReader?.close()
        imageReader = null
        // The surface must be released after `imageReader.close()`.
        // https://github.com/rustdesk/rustdesk/issues/4118#issuecomment-1515666629
        surface?.release()
        surface = null

        if (!VoiceCallAudioCoordinator.setPlaybackCaptureProjection(
                nativeServerGeneration,
                null,
            )
        ) {
            Log.e(logTag, "Failed to reconcile audio after screen-capture stop")
            retired = false
        }
        return retired
    }

    @Synchronized
    private fun releaseCaptureResources(clearCaptureRequest: Boolean = true) {
        if (clearCaptureRequest) {
            endCaptureRequest()
        }
        stopCapturePipeline(keepReusableDisplay = false)
        releaseMediaProjection()
    }

    @Synchronized
    private fun releaseMediaProjection() {
        val projection = mediaProjection
        val callback = mediaProjectionCallback
        mediaProjection = null
        mediaProjectionCallback = null
        if (!statusOwner.setMediaProjectionReady(nativeServerGeneration, false)) {
            Log.d(logTag, "Ignored MediaProjection release from stale MainService generation")
        }
        if (projection != null && callback != null) {
            try {
                projection.unregisterCallback(callback)
            } catch (e: RuntimeException) {
                Log.w(logTag, "Failed to unregister MediaProjection callback during teardown", e)
            }
        }
        projection?.let {
            Log.d(logTag, "stopping MediaProjection")
            try {
                it.stop()
            } catch (e: RuntimeException) {
                Log.w(logTag, "Failed to stop MediaProjection during teardown", e)
            }
        }
    }

    @Synchronized
    private fun installMediaProjection(projection: MediaProjection) {
        PermissionRequestTransparentActivity.dismissAll()
        notificationManager.cancel(CAPTURE_NOTIFY_ID)
        releaseCaptureResources(clearCaptureRequest = false)
        val callback = object : MediaProjection.Callback() {
            override fun onStop() {
                onMediaProjectionStopped(projection, this)
            }
        }
        mediaProjection = projection
        mediaProjectionCallback = callback
        try {
            projection.registerCallback(
                callback,
                serviceHandler ?: Handler(Looper.getMainLooper())
            )
        } catch (e: RuntimeException) {
            Log.e(logTag, "Failed to register MediaProjection lifecycle callback", e)
            mediaProjection = null
            mediaProjectionCallback = null
            try {
                projection.stop()
            } catch (stopError: RuntimeException) {
                Log.w(logTag, "Failed to stop rejected MediaProjection", stopError)
            }
            checkMediaPermission()
            resumeCapture()
            askForCapture()
            return
        }
        if (!statusOwner.setMediaProjectionReady(nativeServerGeneration, true)) {
            Log.w(logTag, "Rejected MediaProjection readiness from stale MainService generation")
            releaseMediaProjection()
            return
        }
        checkMediaPermission()
        if (captureRequested) {
            startCapture()
        } else if (reuseVirtualDisplay) {
            // From Android 14 on a consent expires after five minutes, unless it has a display by then.
            // The display has no surface yet, so it shows nothing to anybody.
            createOrSetVirtualDisplay(projection, null)
        }
    }

    @Synchronized
    private fun onMediaProjectionStopped(
        projection: MediaProjection,
        callback: MediaProjection.Callback
    ) {
        if (mediaProjection !== projection || mediaProjectionCallback !== callback) {
            Log.d(logTag, "Ignoring stop callback from a replaced MediaProjection")
            return
        }
        Log.i(logTag, "MediaProjection stopped; invalidating capture state")
        mediaProjection = null
        mediaProjectionCallback = null
        if (!statusOwner.setMediaProjectionReady(nativeServerGeneration, false)) {
            Log.d(logTag, "Ignored MediaProjection stop from stale MainService generation")
        }
        stopCapturePipeline(keepReusableDisplay = false)
        checkMediaPermission()
        // Android 15 and later end the capture when the screen is locked. The session goes on.
        resumeCapture()
    }

    @Synchronized
    private fun releaseControlledConnectionResources() {
        acceptingControlledConnections = false
        controlledCaptureOwners.clear()
        connectedDevices.clear()
        InputService.ctx?.retireServiceGeneration(nativeServerGeneration)
        releaseCaptureResources()
    }

    fun checkMediaPermission(): Boolean {
        val ready = currentStatus()?.let {
            it.generation == nativeServerGeneration && it.mediaProjectionReady
        } == true
        Handler(Looper.getMainLooper()).post {
            MainActivity.flutterMethodChannel?.invokeMethod(
                "on_state_changed",
                mapOf("name" to "media", "value" to ready.toString())
            )
        }
        Handler(Looper.getMainLooper()).post {
            MainActivity.flutterMethodChannel?.invokeMethod(
                "on_state_changed",
                mapOf("name" to "input", "value" to InputService.isOpen.toString())
            )
        }
        return ready
    }

    private fun startRawVideoRecorder(mp: MediaProjection): Boolean {
        Log.d(logTag, "startRawVideoRecorder,screen info:$SCREEN_INFO")
        val targetSurface = surface
        if (targetSurface == null) {
            Log.d(logTag, "startRawVideoRecorder failed,surface is null")
            return false
        }
        return createOrSetVirtualDisplay(mp, targetSurface)
    }

    // https://github.com/bk138/droidVNC-NG/blob/b79af62db5a1c08ed94e6a91464859ffed6f4e97/app/src/main/java/net/christianbeier/droidvnc_ng/MediaProjectionService.java#L250
    // Reuse virtualDisplay if it exists, to avoid media projection confirmation dialog every connection.
    private fun createOrSetVirtualDisplay(mp: MediaProjection, s: Surface?): Boolean {
        return try {
            virtualDisplay?.let {
                it.resize(SCREEN_INFO.width, SCREEN_INFO.height, SCREEN_INFO.dpi)
                it.setSurface(s)
            } ?: let {
                virtualDisplay = mp.createVirtualDisplay(
                    "RustDeskVD",
                    SCREEN_INFO.width, SCREEN_INFO.height, SCREEN_INFO.dpi, VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                    s, null, null
                )
            }
            virtualDisplay != null
        } catch (e: SecurityException) {
            Log.w(logTag, "MediaProjection was no longer authorized for capture", e)
            false
        } catch (e: IllegalStateException) {
            Log.w(logTag, "MediaProjection was no longer in a capturable state", e)
            false
        }
    }

    private fun initNotification() {
        notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        notificationChannel = NOTIFY_CHANNEL_ID
        val channel = NotificationChannel(
            notificationChannel,
            "RustDesk Service",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "RustDesk Service Channel"
        }
        channel.lightColor = Color.BLUE
        notificationManager.createNotificationChannel(channel)
        notificationBuilder = NotificationCompat.Builder(this, notificationChannel)
            .setSmallIcon(R.mipmap.ic_stat_logo)
            .setDefaults(Notification.DEFAULT_ALL)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openApp())
            .setColor(ContextCompat.getColor(this, R.color.primary))
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(
        this, 0, mainActivityIntent(this), FLAG_UPDATE_CURRENT or FLAG_IMMUTABLE,
    )

    /** The notification that Android demands. It says who is connected, and never rings. */
    private fun permanentNotification(): Notification {
        val text = if (connectedDevices.isEmpty()) {
            translate(DEFAULT_NOTIFY_TEXT)
        } else {
            "${translate("Connected")}: ${connectedDevices.values.joinToString(", ")}"
        }
        return NotificationCompat.Builder(this, notificationChannel)
            .setSilent(true)
            .setOngoing(true)
            .setSmallIcon(R.mipmap.ic_stat_logo)
            .setContentTitle(DEFAULT_NOTIFY_TITLE)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(withoutNames())
            .setContentIntent(openApp())
            .setColor(ContextCompat.getColor(this, R.color.primary))
            .build()
    }

    /** For a lock screen that hides private content: that somebody is connected, but not who. */
    private fun withoutNames(): Notification =
        NotificationCompat.Builder(this, notificationChannel)
            .setSmallIcon(R.mipmap.ic_stat_logo)
            .setContentTitle(DEFAULT_NOTIFY_TITLE)
            .setContentText(
                translate(if (connectedDevices.isEmpty()) DEFAULT_NOTIFY_TEXT else "Connected")
            )
            .build()

    private fun updatePermanentNotification() {
        if (inForeground && !destroying) {
            notificationManager.notify(DEFAULT_NOTIFY_ID, permanentNotification())
        }
    }

    /** Returns false if Android does not let this service run now. */
    private fun createForegroundNotification(): Boolean {
        return try {
            startForeground(DEFAULT_NOTIFY_ID, permanentNotification())
            inForeground = true
            true
        } catch (e: IllegalStateException) {
            // ForegroundServiceStartNotAllowedException, which exists only from Android 12 on.
            Log.w(logTag, "Android does not let the service run from the background", e)
            false
        }
    }

    private fun loginRequestNotification(
        clientID: Int,
        type: String,
        username: String,
        peerId: String
    ) {
        val notification = notificationBuilder
            .setOngoing(false)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setContentTitle(translate("Do you accept?"))
            .setContentText("$type:$username-$peerId")
            .build()
        notificationManager.notify(clientNotificationId(clientID), notification)
    }

    private fun onClientAuthorizedNotification(
        clientID: Int,
        type: String,
        username: String,
        peerId: String
    ) {
        cancelNotification(clientID)
        val notification = notificationBuilder
            .setOngoing(false)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setContentTitle("$type ${translate("Established")}")
            .setContentText("$username - $peerId")
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(withoutNames())
            .build()
        notificationManager.notify(clientNotificationId(clientID), notification)
    }

    private fun voiceCallRequestNotification(
        clientID: Int,
        type: String,
        username: String,
        peerId: String
    ) {
        val notification = notificationBuilder
            .setOngoing(false)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setContentTitle(translate("Do you accept?"))
            .setContentText("$type:$username-$peerId")
            // While the screen is shared, Android 15 and later hide a private one, and a tap on it does
            // nothing. Then nobody could answer the call from it.
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .build()
        notificationManager.notify(clientNotificationId(clientID), notification)
    }

    private fun cancelNotification(clientID: Int) {
        notificationManager.cancel(clientNotificationId(clientID))
    }
}
