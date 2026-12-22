package com.carriez.flutter_hbb

internal data class OutgoingVoiceCallOwner(
    val generation: Long,
    val sessionId: String,
) {
    fun isValid(): Boolean = generation > 0 && sessionId.isNotEmpty()
}

internal class VoiceCallOwnerState {
    private val controlledConnections = mutableMapOf<Int, Long>()
    private val activeControlledConnections = mutableSetOf<Int>()
    private var greatestControlledServiceGeneration = 0L
    private var activeControlledServiceGeneration: Long? = null
    private var outgoingOwner: OutgoingVoiceCallOwner? = null
    private var outgoingVoiceCallActive = false

    val hasControlledVoiceCall: Boolean
        get() = activeControlledConnections.isNotEmpty()

    val hasOutgoingVoiceCall: Boolean
        get() = outgoingVoiceCallActive

    fun beginControlledServiceGeneration(generation: Long): Boolean {
        if (generation <= 0) {
            return false
        }
        if (activeControlledServiceGeneration == generation) {
            return true
        }
        if (activeControlledServiceGeneration != null ||
            generation <= greatestControlledServiceGeneration
        ) {
            return false
        }
        greatestControlledServiceGeneration = generation
        activeControlledServiceGeneration = generation
        controlledConnections.clear()
        activeControlledConnections.clear()
        return true
    }

    fun isControlledServiceGeneration(generation: Long): Boolean {
        return generation > 0 && activeControlledServiceGeneration == generation
    }

    fun isControlledConnectionAbsent(generation: Long, connectionId: Int): Boolean =
        isControlledServiceGeneration(generation) &&
            connectionId > 0 && !controlledConnections.containsKey(connectionId)

    fun registerControlledConnection(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
    ): Boolean {
        if (!isControlledServiceGeneration(generation) ||
            connectionId <= 0 ||
            registryGeneration <= 0
        ) {
            return false
        }
        val current = controlledConnections[connectionId]
        if (current != null && registryGeneration <= current) {
            return false
        }
        controlledConnections[connectionId] = registryGeneration
        activeControlledConnections.remove(connectionId)
        return true
    }

    fun setControlledVoiceCallActive(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
        active: Boolean,
    ): Boolean {
        if (!isControlledServiceGeneration(generation) ||
            registryGeneration <= 0 ||
            controlledConnections[connectionId] != registryGeneration
        ) {
            return false
        }
        if (active) {
            activeControlledConnections.add(connectionId)
        } else {
            activeControlledConnections.remove(connectionId)
        }
        return true
    }

    fun unregisterControlledConnection(
        generation: Long,
        connectionId: Int,
        registryGeneration: Long,
    ): Boolean {
        if (!isControlledServiceGeneration(generation) ||
            connectionId <= 0 ||
            registryGeneration <= 0
        ) {
            return false
        }
        val current = controlledConnections[connectionId] ?: return true
        if (current != registryGeneration) {
            return false
        }
        controlledConnections.remove(connectionId)
        activeControlledConnections.remove(connectionId)
        return true
    }

    fun clearControlledConnections(generation: Long): Boolean {
        if (generation <= 0) {
            return false
        }
        if (activeControlledServiceGeneration == null) {
            return greatestControlledServiceGeneration == generation
        }
        if (activeControlledServiceGeneration != generation) {
            return false
        }
        controlledConnections.clear()
        activeControlledConnections.clear()
        activeControlledServiceGeneration = null
        return true
    }

    fun mayClearControlledServiceResources(generation: Long): Boolean {
        return generation > 0 &&
            (activeControlledServiceGeneration == generation ||
                (activeControlledServiceGeneration == null &&
                    greatestControlledServiceGeneration == generation))
    }

    fun invalidateOutgoingOwner() {
        outgoingOwner = null
        outgoingVoiceCallActive = false
    }

    fun registerOutgoingOwner(owner: OutgoingVoiceCallOwner): Boolean {
        if (!owner.isValid()) {
            return false
        }
        val current = outgoingOwner
        if (current != null && current != owner) {
            return false
        }
        outgoingOwner = owner
        return true
    }

    fun resumeOutgoingOwner(
        previous: OutgoingVoiceCallOwner,
        replacement: OutgoingVoiceCallOwner,
    ): Boolean {
        if (!previous.isValid() ||
            !replacement.isValid() ||
            replacement.sessionId != previous.sessionId ||
            replacement.generation < previous.generation
        ) {
            return false
        }
        val current = outgoingOwner
        if (current == replacement) {
            return true
        }
        if (current != previous) {
            return false
        }
        outgoingOwner = replacement
        return true
    }

    fun setOutgoingVoiceCallActive(owner: OutgoingVoiceCallOwner, active: Boolean): Boolean {
        if (outgoingOwner != owner) {
            return false
        }
        outgoingVoiceCallActive = active
        return true
    }

    fun unregisterOutgoingOwner(owner: OutgoingVoiceCallOwner): Boolean {
        if (outgoingOwner != owner) {
            return false
        }
        outgoingOwner = null
        outgoingVoiceCallActive = false
        return true
    }
}
