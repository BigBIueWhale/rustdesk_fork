package com.carriez.flutter_hbb

import android.content.Context
import android.media.projection.MediaProjection
import android.util.Log

internal object VoiceCallAudioCoordinator {
    private val owners = VoiceCallOwnerState()
    private var audioRecordHandle: AudioRecordHandle? = null
    private var playbackProjection: Pair<Long, MediaProjection>? = null

    @Synchronized
    fun initialize(context: Context): Boolean {
        if (audioRecordHandle == null) {
            audioRecordHandle = AudioRecordHandle(context.applicationContext)
        }
        return reconcileRecorder()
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
        reconcileRecorderForOthers()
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
        return reconcileRecorder()
    }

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
        return reconcileRecorder()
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
        return reconcileRecorder()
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
        reconcileRecorderForOthers()
        return true
    }

    @Synchronized
    fun invalidateOutgoingOwner(): Boolean {
        owners.invalidateOutgoingOwner()
        return reconcileRecorder()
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

    @Synchronized
    fun setOutgoingVoiceCallActive(owner: OutgoingVoiceCallOwner, active: Boolean): Boolean {
        if (!owners.setOutgoingVoiceCallActive(owner, active)) {
            return false
        }
        return reconcileRecorder()
    }

    @Synchronized
    fun unregisterOutgoingOwner(owner: OutgoingVoiceCallOwner): Boolean {
        if (!owners.unregisterOutgoingOwner(owner)) {
            return false
        }
        return reconcileRecorder()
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
            reconcileRecorderForOthers()
            return true
        }
        playbackProjection = generation to projection
        return reconcileRecorder()
    }

    /**
     * The controlled side needs no audio yet, or no longer. What is left belongs to an outgoing call,
     * and a call that cannot record must not keep the service from starting or ending.
     */
    private fun reconcileRecorderForOthers() {
        if (!reconcileRecorder()) {
            Log.w("VoiceCallAudio", "The outgoing voice call has no audio capture")
        }
    }

    private fun reconcileRecorder(): Boolean {
        val recorder = audioRecordHandle
        if (recorder == null) {
            return !owners.requiresVoiceCapture && playbackProjection == null
        }
        if (owners.requiresVoiceCapture) {
            return recorder.switchToVoiceCall()
        }
        val projection = playbackProjection?.second
        if (projection != null) {
            return recorder.switchToPlaybackCapture(projection)
        }
        recorder.stopCapture()
        return true
    }
}
