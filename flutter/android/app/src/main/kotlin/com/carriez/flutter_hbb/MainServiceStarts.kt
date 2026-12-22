package com.carriez.flutter_hbb

/**
 * The one listener worker of this process, as Rust reported it: activation, an accepted stop request,
 * and the end. A worker whose stop request failed is not ending, so nothing may wait for it.
 */
internal class ListenerWorker {
    private var generation = 0L
    private var stopRequested = false

    val isEnding: Boolean
        get() = generation > 0L && stopRequested

    fun started(generation: Long) {
        this.generation = generation
        stopRequested = false
    }

    fun stopRequested(generation: Long) {
        if (this.generation == generation) {
            stopRequested = true
        }
    }

    fun ended(generation: Long) {
        if (this.generation == generation) {
            this.generation = 0L
        }
    }
}

/**
 * The starts of [MainService] in their order. After a quick Stop and Start the older listener can
 * still be closing its connections. A start waits for that and for nothing else: any other failure
 * is final, because no event would ever continue it.
 */
internal class MainServiceStarts<T>(
    private val worker: ListenerWorker,
    private val attempt: (T) -> Boolean,
    private val giveUp: (T) -> Unit,
) {
    private val pending = ArrayDeque<T>()

    val isWaiting: Boolean
        get() = pending.isNotEmpty()

    fun add(start: T) {
        pending.addLast(start)
        proceed()
    }

    /** Makes the starts that need not wait. The end of the worker calls this again. */
    fun proceed() {
        while (pending.isNotEmpty()) {
            val start = pending.first()
            val started = attempt(start)
            if (!started && worker.isEnding) {
                return
            }
            pending.removeFirst()
            if (!started) {
                giveUp(start)
            }
        }
    }
}
