package com.carriez.flutter_hbb

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.projection.MediaProjection
import android.os.Handler
import android.os.Looper
import androidx.annotation.Keep
import ffi.FFI

/**
 * Decides what this process may record. Rust opens a recorder when somebody listens to it and closes it
 * when nobody does any more, see [AudioRecordHandle]. Here a recorder is refused, and one that runs is
 * stopped, unless the calls or the screen capture that it is for are active. A recorder therefore runs
 * only while both sides want it.
 */
@SuppressLint("StaticFieldLeak") // It keeps the context of the application, which lives as long.
internal object VoiceCallAudioCoordinator {
    private val owners = VoiceCallOwnerState()
    private var applicationContext: Context? = null
    private var playbackProjection: Pair<Long, MediaProjection>? = null

    // The latest recorder of each kind. Rust may have closed it already.
    private var systemSound: Pair<AudioRecordHandle, MediaProjection>? = null
    private var acceptedCalls: AudioRecordHandle? = null
    private var ownCalls: AudioRecordHandle? = null
    private var microphoneFailureShown = false

    @Synchronized
    fun initialize(context: Context): Boolean {
        if (applicationContext == null) {
            if (!FFI.setAudioCoordinator(this)) {
                return false
            }
            applicationContext = context.applicationContext
        }
        return true
    }

    @Keep
    @Synchronized
    fun rustOpenSystemSound(): AudioRecordHandle? {
        val projection = playbackProjection?.second
        if (projection == null || !mayRecord()) {
            return null
        }
        return AudioRecordHandle.systemSound(projection).also { systemSound = it to projection }
    }

    @Keep
    @Synchronized
    fun rustOpenMicrophoneForAcceptedCalls(): AudioRecordHandle? {
        if (!owners.hasControlledVoiceCall || !mayRecord()) {
            return null
        }
        return openMicrophone().also { acceptedCalls = it }
    }

    @Keep
    @Synchronized
    fun rustOpenMicrophoneForOwnCalls(): AudioRecordHandle? {
        if (!owners.hasOutgoingVoiceCall || !mayRecord()) {
            return null
        }
        return openMicrophone().also { ownCalls = it }
    }

    /** Rust tries again as long as the call lasts, but the person at the phone is told only once. */
    private fun openMicrophone(): AudioRecordHandle =
        try {
            AudioRecordHandle.microphone()
        } catch (e: RuntimeException) {
            if (!microphoneFailureShown) {
                microphoneFailureShown = true
                // Flutter throws if it is called on the thread of Rust.
                Handler(Looper.getMainLooper()).post {
                    MainActivity.flutterMethodChannel?.invokeMethod("msgbox", mapOf(
                        "type" to "custom-nook-nocancel-hasclose-error",
                        "title" to "Voice call",
                        "text" to "Failed to update voice-call audio."))
                }
            }
            throw e
        }

    private fun mayRecord(): Boolean =
        applicationContext?.checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED

    private fun stopUnwantedRecorders() {
        systemSound?.let { (recorder, projection) ->
            if (projection !== playbackProjection?.second) {
                recorder.stop()
                systemSound = null
            }
        }
        if (!owners.hasControlledVoiceCall) {
            acceptedCalls?.stop()
            acceptedCalls = null
        }
        if (!owners.hasOutgoingVoiceCall) {
            ownCalls?.stop()
            ownCalls = null
        }
        if (!owners.hasControlledVoiceCall && !owners.hasOutgoingVoiceCall) {
            microphoneFailureShown = false
        }
    }

    @Synchronized
    fun beginControlledServiceGeneration(generation: Long): Boolean {
        val alreadyCurrent = owners.isControlledServiceGeneration(generation)
        if (!owners.beginControlledServiceGeneration(generation)) {
            return false
        }
        if (!alreadyCurrent) {
            playbackProjection = null
        }
        stopUnwantedRecorders()
        return true
    }

    @Synchronized
    fun registerControlledConnection(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
    ): Boolean {
        if (!owners.registerControlledConnection(generation, connectionId, registryGeneration)) {
            return false
        }
        stopUnwantedRecorders()
        return true
    }

    /** Returns false also when the call begins and this app may not use the microphone. */
    @Synchronized
    fun setControlledVoiceCallActive(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
        active: Boolean,
    ): Boolean {
        if (!owners.setControlledVoiceCallActive(
                generation,
                connectionId,
                registryGeneration,
                active,
            )
        ) {
            return false
        }
        stopUnwantedRecorders()
        return !active || mayRecord()
    }

    @Synchronized
    fun unregisterControlledConnection(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
    ): Boolean {
        if (!owners.unregisterControlledConnection(
                generation,
                connectionId,
                registryGeneration,
            )
        ) {
            return false
        }
        stopUnwantedRecorders()
        return true
    }

    @Synchronized
    fun isControlledConnectionAbsent(generation: Long, connectionId: Int): Boolean =
        owners.isControlledConnectionAbsent(generation, connectionId)

    @Synchronized
    fun clearControlledConnections(generation: Long): Boolean {
        val currentProjection = playbackProjection
        if (currentProjection != null && currentProjection.first != generation) {
            return false
        }
        if (!owners.clearControlledConnections(generation)) {
            return false
        }
        if (currentProjection != null) {
            playbackProjection = null
        }
        stopUnwantedRecorders()
        return true
    }

    @Synchronized
    fun invalidateOutgoingOwner(): Boolean {
        owners.invalidateOutgoingOwner()
        stopUnwantedRecorders()
        return true
    }

    @Synchronized
    fun registerOutgoingOwner(owner: OutgoingVoiceCallOwner): Boolean {
        return owners.registerOutgoingOwner(owner)
    }

    @Synchronized
    fun resumeOutgoingOwner(
        previous: OutgoingVoiceCallOwner,
        replacement: OutgoingVoiceCallOwner,
    ): Boolean {
        return owners.resumeOutgoingOwner(previous, replacement)
    }

    /** Returns false also when the call begins and this app may not use the microphone. */
    @Synchronized
    fun setOutgoingVoiceCallActive(owner: OutgoingVoiceCallOwner, active: Boolean): Boolean {
        if (!owners.setOutgoingVoiceCallActive(owner, active)) {
            return false
        }
        stopUnwantedRecorders()
        return !active || mayRecord()
    }

    @Synchronized
    fun unregisterOutgoingOwner(owner: OutgoingVoiceCallOwner): Boolean {
        if (!owners.unregisterOutgoingOwner(owner)) {
            return false
        }
        stopUnwantedRecorders()
        return true
    }

    @Synchronized
    fun setPlaybackCaptureProjection(
        generation: Long,
        projection: MediaProjection?,
    ): Boolean {
        if (projection != null && !owners.isControlledServiceGeneration(generation)) {
            return false
        }
        if (projection == null) {
            if (!owners.mayClearControlledServiceResources(generation)) {
                return false
            }
            val current = playbackProjection
            if (current != null && current.first != generation) {
                return false
            }
            playbackProjection = null
        } else {
            playbackProjection = generation to projection
        }
        stopUnwantedRecorders()
        return true
    }
}
