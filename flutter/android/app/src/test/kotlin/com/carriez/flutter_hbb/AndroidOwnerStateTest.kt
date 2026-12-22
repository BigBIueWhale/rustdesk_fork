package com.carriez.flutter_hbb

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream

private var ownerAssertions = 0

private fun expectOwner(value: Boolean, description: String) {
    ownerAssertions += 1
    check(value) { description }
}

private fun expectOwnerFailure(description: String, action: () -> Unit) {
    ownerAssertions += 1
    check(runCatching(action).isFailure) { description }
}

private fun connectionTypePolicyIsClosedAndExact() {
    expectOwner(ControlledConnectionType.fromWireTag("Remote") == ControlledConnectionType.REMOTE, "Remote tag was not decoded")
    expectOwner(ControlledConnectionType.fromWireTag("FileTransfer") == ControlledConnectionType.FILE_TRANSFER, "FileTransfer tag was not decoded")
    expectOwner(ControlledConnectionType.fromWireTag("ViewCamera") == ControlledConnectionType.VIEW_CAMERA, "ViewCamera tag was not decoded")
    expectOwner(ControlledConnectionType.fromWireTag("Terminal") == ControlledConnectionType.TERMINAL, "Terminal tag was not decoded")
    expectOwner(ControlledConnectionType.fromWireTag("PortForward") == ControlledConnectionType.PORT_FORWARD, "PortForward tag was not decoded")
    expectOwner(ControlledConnectionType.fromWireTag("") == null, "empty connection tag was admitted")
    expectOwner(ControlledConnectionType.fromWireTag("remote") == null, "case-varied connection tag was admitted")
    expectOwner(ControlledConnectionType.fromWireTag(" Remote") == null, "whitespace-varied connection tag was admitted")
    expectOwner(ControlledConnectionType.fromWireTag("Future") == null, "unknown connection tag was admitted")
    expectOwner(ControlledConnectionType.REMOTE.requiresDesktopCapture, "Remote did not require desktop capture")
    expectOwner(!ControlledConnectionType.FILE_TRANSFER.requiresDesktopCapture, "FileTransfer required desktop capture")
    expectOwner(!ControlledConnectionType.VIEW_CAMERA.requiresDesktopCapture, "ViewCamera required desktop capture")
    expectOwner(!ControlledConnectionType.TERMINAL.requiresDesktopCapture, "Terminal required desktop capture")
    expectOwner(!ControlledConnectionType.PORT_FORWARD.requiresDesktopCapture, "PortForward required desktop capture")
    expectOwner(ControlledConnectionType.REMOTE.allowsVoiceCall, "Remote did not allow voice calls")
    expectOwner(!ControlledConnectionType.FILE_TRANSFER.allowsVoiceCall, "FileTransfer allowed voice calls")
    expectOwner(ControlledConnectionType.VIEW_CAMERA.allowsVoiceCall, "ViewCamera did not allow voice calls")
    expectOwner(!ControlledConnectionType.TERMINAL.allowsVoiceCall, "Terminal allowed voice calls")
    expectOwner(!ControlledConnectionType.PORT_FORWARD.allowsVoiceCall, "PortForward allowed voice calls")
}

private fun captureOwnersRejectStaleAndUnauthorizedDemand() {
    val state = ControlledCaptureOwnerState()
    expectOwner(!state.requiresDesktopCapture, "empty capture registry required capture")
    expectOwner(!state.canUpsert(0, 1), "zero connection ID passed admission preflight")
    expectOwner(!state.canUpsert(1, 0), "zero registry generation passed admission preflight")
    expectOwner(state.canUpsert(1, 1), "first owner failed admission preflight")
    expectOwner(!state.upsert(0, 1, true, ControlledConnectionType.REMOTE), "zero connection ID was admitted")
    expectOwner(!state.upsert(1, 0, true, ControlledConnectionType.REMOTE), "zero registry generation was admitted")
    expectOwner(state.upsert(1, 1, false, ControlledConnectionType.REMOTE), "unauthorized owner was not recorded")
    expectOwner(!state.requiresDesktopCapture, "unauthorized Remote required capture")
    expectOwner(state.remoteInputRegistryGeneration(1) == null, "unauthorized Remote gained input authority")
    expectOwner(state.registryGeneration(1) == 1L, "unauthorized registry generation was not retained")
    expectOwner(!state.canUpsert(1, 1), "same generation passed replacement preflight")
    expectOwner(state.canUpsert(1, 2), "newer generation failed replacement preflight")
    expectOwner(state.registryGeneration(1) == 1L, "replacement preflight published the successor")
    expectOwner(!state.upsert(1, 1, true, ControlledConnectionType.REMOTE), "same registry generation replaced its owner")
    expectOwner(state.upsert(1, 2, true, ControlledConnectionType.FILE_TRANSFER), "new FileTransfer generation was refused")
    expectOwner(!state.requiresDesktopCapture, "FileTransfer required capture")
    expectOwner(state.remoteInputRegistryGeneration(1) == null, "FileTransfer gained input authority")
    expectOwner(state.registryGeneration(1) == 2L, "replacement registry generation was not retained")
    expectOwner(!state.isCurrent(1, 1), "stale registry generation remained current")
    expectOwner(state.isCurrent(1, 2), "replacement registry generation was not current")
    expectOwner(state.upsert(2, 1, true, ControlledConnectionType.REMOTE), "authorized Remote was refused")
    expectOwner(state.requiresDesktopCapture, "authorized Remote did not require capture")
    expectOwner(state.remoteInputRegistryGeneration(2) == 1L, "authorized Remote lacked input authority")
    expectOwner(state.upsert(3, 1, true, ControlledConnectionType.VIEW_CAMERA), "ViewCamera was refused")
    expectOwner(state.requiresDesktopCapture, "ViewCamera registration cleared Remote capture")
    expectOwner(state.remoteInputRegistryGeneration(3) == null, "ViewCamera gained Remote input authority")
    expectOwner(state.registryGeneration(3) == 1L, "ViewCamera registry generation was not retained")
    expectOwner(!state.unregister(2, 2), "wrong generation retired Remote owner")
    expectOwner(state.requiresDesktopCapture, "wrong retirement cleared Remote capture")
    expectOwner(state.unregister(2, 1), "exact Remote owner did not retire")
    expectOwner(!state.requiresDesktopCapture, "retired final Remote still required capture")
    state.clear()
    expectOwner(state.registryGeneration(1) == null, "clear retained FileTransfer owner")
    expectOwner(state.registryGeneration(3) == null, "clear retained ViewCamera owner")
    expectOwner(!state.requiresDesktopCapture, "clear retained capture demand")
}

private fun controlledInputOwnerIdentityIsExact() {
    val owner = ControlledInputOwner(1, 2, 3)
    expectOwner(owner.isValid, "positive input owner was invalid")
    expectOwner(!ControlledInputOwner(0, 2, 3).isValid, "zero service generation was valid")
    expectOwner(!ControlledInputOwner(1, 0, 3).isValid, "zero connection ID was valid")
    expectOwner(!ControlledInputOwner(1, 2, 0).isValid, "zero registry generation was valid")
    expectOwner(!ControlledInputOwner(-1, 2, 3).isValid, "negative service generation was valid")
    expectOwner(!ControlledInputOwner(1, -2, 3).isValid, "negative connection ID was valid")
    expectOwner(!ControlledInputOwner(1, 2, -3).isValid, "negative registry generation was valid")
    expectOwner(owner == ControlledInputOwner(1, 2, 3), "equal input owner identity differed")
    expectOwner(owner != ControlledInputOwner(2, 2, 3), "service replacement reused owner identity")
    expectOwner(owner != ControlledInputOwner(1, 3, 3), "connection replacement reused owner identity")
    expectOwner(owner != ControlledInputOwner(1, 2, 4), "registry replacement reused owner identity")
}

private fun boundedInputQueuePreservesFifoAndCapacity() {
    expectOwnerFailure("zero-capacity input queue was constructed") { ExactOwnerBoundedQueue<String>(0) }
    expectOwnerFailure("negative-capacity input queue was constructed") { ExactOwnerBoundedQueue<String>(-1) }
    val queue = ExactOwnerBoundedQueue<String>(2)
    val first = ControlledInputOwner(1, 1, 1)
    val second = ControlledInputOwner(1, 2, 1)
    expectOwner(queue.size == 0, "new input queue was not empty")
    expectOwner(queue.poll() == null, "new input queue returned an entry")
    expectOwner(!queue.offer(ControlledInputOwner(0, 1, 1), "invalid"), "invalid owner entered input queue")
    expectOwner(queue.offer(first, "first"), "first input entry was refused")
    expectOwner(queue.offer(second, "second"), "second input entry was refused")
    expectOwner(queue.size == 2, "input queue size did not reach capacity")
    expectOwner(!queue.offer(ControlledInputOwner(1, 3, 1), "overflow"), "input queue exceeded capacity")
    expectOwner(queue.size == 2, "overflow changed input queue size")
    expectOwner(queue.poll() == OwnedControlledInput(first, "first"), "input queue violated FIFO at first entry")
    expectOwner(queue.size == 1, "input queue did not subtract a dequeue")
    expectOwner(queue.offer(first, "third"), "input queue did not recover capacity")
    expectOwner(queue.poll() == OwnedControlledInput(second, "second"), "input queue violated FIFO at second entry")
    expectOwner(queue.poll() == OwnedControlledInput(first, "third"), "input queue violated FIFO after capacity recovery")
    expectOwner(queue.poll() == null, "drained input queue returned an entry")
}

private fun boundedInputQueueRetiresOnlyExactOwner() {
    val queue = ExactOwnerBoundedQueue<String>(5)
    val predecessor = ControlledInputOwner(7, 9, 10)
    val successor = ControlledInputOwner(7, 9, 11)
    val other = ControlledInputOwner(7, 10, 1)
    expectOwner(queue.offer(predecessor, "old-a"), "predecessor entry A was refused")
    expectOwner(queue.offer(other, "other"), "other-owner entry was refused")
    expectOwner(queue.offer(predecessor, "old-b"), "predecessor entry B was refused")
    expectOwner(queue.offer(successor, "new"), "successor entry was refused")
    queue.removeOwner(predecessor)
    expectOwner(queue.size == 2, "exact owner retirement removed the wrong count")
    expectOwner(queue.poll() == OwnedControlledInput(other, "other"), "exact owner retirement changed other owner order")
    expectOwner(queue.poll() == OwnedControlledInput(successor, "new"), "exact owner retirement removed ABA successor")
    expectOwner(queue.poll() == null, "exact owner retirement left predecessor entries")
    expectOwner(queue.offer(other, "clear-a"), "post-retirement queue admission failed")
    expectOwner(queue.offer(successor, "clear-b"), "post-retirement successor admission failed")
    queue.clear()
    expectOwner(queue.size == 0, "input queue clear retained entries")
    expectOwner(queue.poll() == null, "cleared input queue returned an entry")
}

private fun serviceStatusGenerationIsMonotonicAndIdempotent() {
    val state = MainServiceStatusOwner()
    expectOwner(state.snapshot() == null, "empty status owner published a snapshot")
    expectOwner(!state.begin(0), "zero status generation was admitted")
    expectOwner(!state.begin(-1), "negative status generation was admitted")
    expectOwner(state.begin(10), "first status generation was refused")
    expectOwner(state.snapshot() == MainServiceStatus(10, false), "first status snapshot differed")
    expectOwner(state.begin(10), "current status generation was not idempotent")
    expectOwner(!state.begin(11), "live status generation was replaced")
    expectOwner(!state.setMediaProjectionReady(9, true), "stale status generation became ready")
    expectOwner(!state.setMediaProjectionReady(9, false), "stale live status generation confirmed inactive")
    expectOwner(state.setMediaProjectionReady(10, true), "current status generation did not become ready")
    expectOwner(state.snapshot() == MainServiceStatus(10, true), "ready status snapshot differed")
    expectOwner(!state.retireOrConfirmInactive(9), "stale status generation retired current owner")
    expectOwner(state.retireOrConfirmInactive(10), "current status generation did not retire")
    expectOwner(state.snapshot() == null, "retired status generation remained published")
    expectOwner(state.setMediaProjectionReady(10, false), "retired exact status did not confirm inactive")
    expectOwner(!state.setMediaProjectionReady(10, true), "retired exact status resurrected ready state")
    expectOwner(state.retireOrConfirmInactive(10), "retired exact status was not idempotent")
    expectOwner(!state.begin(10), "retired status generation was reused")
    expectOwner(state.begin(11), "higher status generation was refused")
    expectOwner(state.snapshot() == MainServiceStatus(11, false), "replacement status snapshot differed")

    val exhausted = MainServiceStatusOwner()
    expectOwner(exhausted.begin(Long.MAX_VALUE), "maximum status generation was refused")
    expectOwner(exhausted.setMediaProjectionReady(Long.MAX_VALUE, true), "maximum status generation did not become ready")
    expectOwner(exhausted.retireOrConfirmInactive(Long.MAX_VALUE), "maximum status generation did not retire")
    expectOwner(!exhausted.begin(Long.MAX_VALUE), "maximum status generation was reused")
    expectOwner(!exhausted.begin(1), "status generation wrapped after exhaustion")
}

private fun serviceGenerationCommitsOnlyCompleteStartup() {
    val state = MainServiceGenerationOwner()
    expectOwner(!state.beginReservation(0), "zero service generation was reserved")
    expectOwner(!state.beginReservation(-1), "negative service generation was reserved")
    expectOwner(state.beginReservation(100), "first service generation was not reserved")
    expectOwner(state.hasActiveGeneration(), "reserved service generation was not active")
    expectOwner(!state.beginReservation(101), "parallel service generation was reserved")
    expectOwner(!state.isCommitted(100), "reserved service generation was already committed")
    expectOwner(!state.noteVoiceAttempt(100), "voice attempt skipped status attempt")
    expectOwner(state.noteStatusAttempt(100), "status attempt was refused")
    expectOwner(!state.noteStatusAttempt(100), "status attempt repeated")
    expectOwner(!state.noteActivationAttempt(100), "activation skipped voice attempt")
    expectOwner(state.noteVoiceAttempt(100), "voice attempt was refused")
    expectOwner(!state.commit(100), "commit skipped activation attempt")
    expectOwner(state.noteActivationAttempt(100), "activation attempt was refused")
    expectOwner(!state.noteVoiceAttempt(100), "voice attempt repeated after activation")
    expectOwner(state.commit(100), "complete service generation did not commit")
    expectOwner(state.isCommitted(100), "committed service generation was not observable")
    expectOwner(!state.commit(100), "service generation committed twice")
    expectOwner(!state.isCommitted(99), "stale service generation appeared committed")
}

private fun serviceGenerationRetirementPlansAreStableAndExact() {
    val phases = listOf(
        Triple(1L, false, false),
        Triple(2L, true, false),
        Triple(3L, true, true),
        Triple(4L, true, true),
        Triple(5L, true, true),
    )
    phases.forEachIndexed { index, (generation, retireStatus, retireVoice) ->
        val state = MainServiceGenerationOwner()
        expectOwner(state.beginReservation(generation), "phase $index reservation failed")
        if (index >= 1) {
            expectOwner(state.noteStatusAttempt(generation), "phase $index status attempt failed")
        }
        if (index >= 2) {
            expectOwner(state.noteVoiceAttempt(generation), "phase $index voice attempt failed")
        }
        if (index >= 3) {
            expectOwner(state.noteActivationAttempt(generation), "phase $index activation attempt failed")
        }
        if (index >= 4) {
            expectOwner(state.commit(generation), "phase $index commit failed")
        }
        expectOwner(state.beginRetirement(generation - 1) == null, "phase $index stale retirement was admitted")
        val plan = state.beginRetirement(generation)
        expectOwner(plan == MainServiceGenerationRetirement(generation, retireStatus, retireVoice), "phase $index retirement plan differed")
        expectOwner(state.beginRetirement(generation) === plan, "phase $index retirement plan was not stable")
        expectOwner(!state.beginReservation(generation + 100), "phase $index replacement overlapped retirement")
        expectOwner(!state.completeRetirement(generation - 1), "phase $index stale completion was admitted")
        expectOwner(state.completeRetirement(generation), "phase $index exact retirement did not complete")
        expectOwner(!state.hasActiveGeneration(), "phase $index remained active after retirement")
        expectOwner(!state.completeRetirement(generation), "phase $index retirement completed twice")
        expectOwner(!state.beginReservation(generation), "phase $index retired generation was reused")
        expectOwner(state.beginReservation(generation + 100), "phase $index higher generation was refused")
    }

    val exhausted = MainServiceGenerationOwner()
    expectOwner(exhausted.beginReservation(Long.MAX_VALUE), "maximum service generation was refused")
    expectOwner(
        exhausted.beginRetirement(Long.MAX_VALUE) == MainServiceGenerationRetirement(Long.MAX_VALUE, false, false),
        "maximum service generation retirement plan differed",
    )
    expectOwner(exhausted.completeRetirement(Long.MAX_VALUE), "maximum service generation did not retire")
    expectOwner(!exhausted.beginReservation(Long.MAX_VALUE), "maximum service generation was reused")
    expectOwner(!exhausted.beginReservation(1), "service generation wrapped after exhaustion")
    expectOwner(!exhausted.hasActiveGeneration(), "service generation exhaustion left an active owner")
}

private fun injectedInputNeverReachesConsent() {
    val guard = InjectedInputGuard()
    val owner = ControlledInputOwner(1, 2, 3)
    val other = ControlledInputOwner(1, 4, 1)
    val deliver = InjectedInputGuard.Decision.DELIVER
    val drop = InjectedInputGuard.Decision.DROP
    val close = InjectedInputGuard.Decision.CLOSE_PERMISSION_SCREEN
    val unlocked = { false }
    val locked = { true }
    val unasked = { error("the lock screen was asked about without need") }
    val press = true
    val movement = false

    // Without capture consent nothing is delivered, whatever else is open.
    expectOwner(guard.decide(false, press, unasked) == drop, "input was delivered without capture consent")
    guard.permissionScreenOpened()
    expectOwner(guard.decide(false, press, unasked) == drop, "input without capture consent closed a screen")
    guard.permissionScreenClosed()
    expectOwner(guard.decide(true, press, unasked) == deliver, "input with capture consent was dropped")

    // A permission screen is closed instead of tapped, but the lock screen covers it.
    guard.permissionScreenOpened()
    expectOwner(guard.decide(true, press, unlocked) == close, "input reached an open permission screen")
    expectOwner(guard.decide(true, press, unlocked) == close, "a permission screen was forgotten before it closed")
    expectOwner(guard.decide(true, press, locked) == deliver, "an open permission screen blocked the lock screen")
    expectOwner(guard.decide(true, press, unlocked) == close, "unlocking made a permission screen reachable")

    // A person can use the screen while the pointer of the viewer moves.
    expectOwner(guard.decide(true, movement, unlocked) == drop, "movement closed or reached a permission screen")
    expectOwner(guard.decide(true, movement, locked) == deliver, "movement did not reach the lock screen")
    expectOwner(guard.continuesTouch(owner, starts = true, ends = false), "a touch did not start before movement")
    expectOwner(guard.decide(true, movement, unlocked) == drop, "the rest of a touch closed or reached a permission screen")
    expectOwner(!guard.continuesTouch(owner, starts = false, ends = false), "a touch survived a dropped movement")
    for (mask in listOf(9, 17, 33, 65, 963, 523331)) {
        expectOwner(startsMouseAction(mask), "a press or wheel event counted as movement: $mask")
    }
    for (mask in listOf(0, 8, 10, 18, 34, 66, 5)) {
        expectOwner(!startsMouseAction(mask), "movement or a release counted as an action: $mask")
    }
    guard.permissionScreenClosed()
    expectOwner(guard.decide(true, press, unasked) == deliver, "input stayed blocked after the screen closed")

    // A touch continues only if its start was delivered.
    expectOwner(!guard.continuesTouch(owner, starts = false, ends = false), "a touch without a start continued")
    expectOwner(!guard.continuesTouch(owner, starts = false, ends = true), "a touch without a start ended")
    expectOwner(guard.continuesTouch(owner, starts = true, ends = false), "a touch did not start")
    expectOwner(guard.continuesTouch(owner, starts = false, ends = false), "a started touch did not continue")
    expectOwner(!guard.continuesTouch(other, starts = false, ends = false), "a touch continued for another peer")
    expectOwner(guard.continuesTouch(owner, starts = false, ends = true), "a started touch did not end")
    expectOwner(!guard.continuesTouch(owner, starts = false, ends = false), "an ended touch continued")

    // Every interruption ends the touches in progress.
    val interruptions = listOf<Pair<String, () -> Unit>>(
        "withdrawn consent" to { guard.decide(false, press, unasked); Unit },
        "an opened permission screen" to { guard.permissionScreenOpened(); guard.permissionScreenClosed() },
        "an explicit interruption" to { guard.interrupt() },
        "the end of the connection" to { guard.retire(owner) },
    )
    for ((name, interrupt) in interruptions) {
        expectOwner(guard.continuesTouch(owner, starts = true, ends = false), "a touch did not start before $name")
        interrupt()
        expectOwner(!guard.continuesTouch(owner, starts = false, ends = false), "a touch survived $name")
    }
    expectOwner(guard.continuesTouch(owner, starts = true, ends = false), "a touch did not start before retiring another peer")
    guard.retire(other)
    expectOwner(guard.continuesTouch(owner, starts = false, ends = false), "retiring one peer ended the touch of another")
}

private fun startsWaitOnlyForAnEndingListener() {
    val worker = ListenerWorker()
    var nativeSideIsFree = true
    val started = mutableListOf<String>()
    val givenUp = mutableListOf<String>()
    val starts = MainServiceStarts<String>(
        worker,
        attempt = { nativeSideIsFree && started.add(it) },
        giveUp = { givenUp.add(it) },
    )

    // Without an older listener every start is decided at once.
    starts.proceed()
    starts.add("first")
    expectOwner(started == listOf("first") && givenUp.isEmpty(), "a possible start was not made at once")
    nativeSideIsFree = false
    starts.add("no listener")
    expectOwner(givenUp == listOf("no listener") && !starts.isWaiting, "a start waited without a listener")

    // A listener that nobody could stop will not report its end.
    worker.started(1)
    expectOwner(!worker.isEnding, "a running listener counted as ending")
    worker.stopRequested(2)
    expectOwner(!worker.isEnding, "the stop request of another generation counted")
    starts.add("refused stop")
    expectOwner(givenUp.last() == "refused stop" && !starts.isWaiting, "a start waited for a listener that runs on")

    // Stop and an immediate start: the start waits, in order, for exactly this listener.
    worker.stopRequested(1)
    expectOwner(worker.isEnding, "an accepted stop request was forgotten")
    started.clear()
    givenUp.clear()
    starts.add("second")
    starts.add("third")
    expectOwner(starts.isWaiting && started.isEmpty() && givenUp.isEmpty(), "a start did not wait for the ending listener")
    worker.ended(7)
    starts.proceed()
    expectOwner(starts.isWaiting && givenUp.isEmpty(), "the report of another generation ended the wait")
    worker.ended(1)
    expectOwner(!worker.isEnding, "a listener was still ending after its report")
    nativeSideIsFree = true
    starts.proceed()
    expectOwner(started == listOf("second", "third"), "waiting starts were lost, repeated or reordered")
    expectOwner(!starts.isWaiting && givenUp.isEmpty(), "a waiting start was given up although it was possible")

    // The listener has ended, but its service cannot give up the native side. Nothing continues that.
    worker.started(3)
    worker.stopRequested(3)
    nativeSideIsFree = false
    starts.add("blocked")
    expectOwner(starts.isWaiting, "a start did not wait for the second listener")
    worker.ended(3)
    starts.proceed()
    expectOwner(givenUp == listOf("blocked") && !starts.isWaiting, "a start went on waiting after the last report")

    // A new listener is not ending because the one before it was.
    worker.started(4)
    expectOwner(!worker.isEnding, "a new listener inherited the stop request")
}

/** A file with [before] bytes that records every step and fails at [failing]. */
private class FakeCopyTarget(
    private val before: Long?,
    private val failing: Set<String> = emptySet(),
    private val tellsSize: Boolean = true,
    private val keepsOldContent: Boolean = false,
) : CopyTarget {
    val steps = mutableListOf<String>()
    val content = ByteArrayOutputStream().apply { repeat((before ?: 0L).toInt()) { write(0) } }

    private fun step(name: String) {
        steps.add(name)
        if (name in failing) {
            throw IOException(name)
        }
    }

    override fun sizeBefore(): Long? {
        step("size")
        return before
    }

    override fun markUnfinished() = step("unfinished")
    override fun sizeWritten(): Long? = if (tellsSize) content.size().toLong() else null
    override fun restoreName() = step("name")
    override fun delete() = step("delete")
    override fun open(): OutputStream {
        step("open")
        if (!keepsOldContent) {
            content.reset()
        }
        return object : OutputStream() {
            override fun write(byte: Int) {
                step("write")
                content.write(byte)
            }

            override fun close() = step("close")
        }
    }
}

private fun aCopyOfARecordingIsWholeOrGone() {
    val recording = byteArrayOf(7)
    val order = listOf("size", "unfinished", "open", "write", "close", "name")
    fun copyTo(target: FakeCopyTarget): CopyOutcome = copyRecording(recording::inputStream, 1, target)

    // A new file, a file that is replaced, and a place that does not tell the size.
    for (target in listOf(FakeCopyTarget(0), FakeCopyTarget(5), FakeCopyTarget(null, tellsSize = false))) {
        expectOwner(copyTo(target) == CopyOutcome.WRITTEN, "a whole copy was not reported as written")
        expectOwner(target.steps == order, "a copy got its name before it was whole: ${target.steps}")
        expectOwner(target.content.toByteArray().contentEquals(recording), "the copy differs from the recording")
    }

    // Whatever fails, a new file does not stay.
    for (failing in order.drop(1)) {
        val target = FakeCopyTarget(0, setOf(failing))
        expectOwner(copyTo(target) == CopyOutcome.FAILED, "a copy that failed at $failing was reported wrongly")
        expectOwner(target.steps.last() == "delete", "a copy that failed at $failing stayed: ${target.steps}")
    }

    // The person's own file stays, with its name, until writing has begun.
    for (failing in listOf("unfinished", "open")) {
        val target = FakeCopyTarget(5, setOf(failing))
        expectOwner(copyTo(target) == CopyOutcome.FAILED, "a kept file was reported as gone at $failing")
        expectOwner(
            "delete" !in target.steps && target.steps.last() == "name" && target.content.size() == 5,
            "a file was given up for a copy that failed at $failing: ${target.steps}",
        )
    }
    for (failing in listOf("write", "close", "name")) {
        val target = FakeCopyTarget(5, setOf(failing))
        expectOwner(copyTo(target) == CopyOutcome.DELETED, "the loss of a file was not reported at $failing")
        expectOwner(target.steps.last() == "delete", "a broken file stayed at $failing: ${target.steps}")
    }

    // A place that keeps the end of the old file, and a recording that ends early.
    expectOwner(
        copyTo(FakeCopyTarget(5, keepsOldContent = true)) == CopyOutcome.DELETED,
        "a copy with the end of an old file was reported as written",
    )
    val short = FakeCopyTarget(0)
    expectOwner(copyRecording(recording::inputStream, 2, short) == CopyOutcome.FAILED, "a short copy was written")
    expectOwner(short.steps.last() == "delete", "a short copy stayed: ${short.steps}")

    // The recording is gone: only a file that is known to be empty may be deleted.
    fun copyNothingTo(target: FakeCopyTarget): CopyOutcome =
        copyRecording({ throw IOException("gone") }, 0, target)
    val empty = FakeCopyTarget(0)
    expectOwner(copyNothingTo(empty) == CopyOutcome.FAILED, "a missing recording was reported wrongly")
    expectOwner(empty.steps == listOf("size", "delete"), "an empty file stayed: ${empty.steps}")
    val own = FakeCopyTarget(5)
    expectOwner(copyNothingTo(own) == CopyOutcome.FAILED, "a kept file was reported as gone")
    expectOwner("delete" !in own.steps, "a file was deleted for a missing recording: ${own.steps}")
    val unknown = FakeCopyTarget(null)
    expectOwner(copyNothingTo(unknown) == CopyOutcome.LEFTOVER, "a file of unknown size was not mentioned")
    expectOwner("delete" !in unknown.steps, "a file of unknown size was deleted: ${unknown.steps}")

    // What cannot be cleaned up is reported.
    for (failing in listOf(setOf("write", "delete"), setOf("open", "name"), setOf("size"))) {
        expectOwner(copyTo(FakeCopyTarget(5, failing)) == CopyOutcome.LEFTOVER, "a leftover was not reported: $failing")
    }
}

/** A folder with the files [there], or one that cannot be read. New files fail as [failing] says. */
private class FakeCopyFolder(
    private val there: Map<String, Long>?,
    private val failing: Map<String, Set<String>> = emptyMap(),
) : CopyFolder {
    val copies = linkedMapOf<String, FakeCopyTarget>()

    override fun sizes(): Map<String, Long> = there ?: throw IOException("folder")
    override fun create(name: String): CopyTarget {
        val steps = failing[name].orEmpty()
        if ("create" in steps) {
            throw IOException("create")
        }
        return FakeCopyTarget(0, steps).also { copies[name] = it }
    }
}

private fun allRecordingsAreSavedIndependently() {
    val recording = byteArrayOf(7)
    fun saveAll(names: List<String>, folder: FakeCopyFolder): String = copyAllRecordings(
        names,
        { name -> FinishedRecording(1, recording::inputStream).takeIf { name != "in use" } },
        folder,
    )

    val folder = FakeCopyFolder(
        mapOf("there" to 1L, "incomplete" to 0L),
        mapOf("refused" to setOf("create"), "full" to setOf("write"), "stuck" to setOf("write", "delete")),
    )
    expectOwner(
        saveAll(listOf("refused", "full", "stuck", "in use", "there", "new", "incomplete"), folder).lines() == listOf(
            "Copies saved: {2}.",
            "Already in the folder: {1}.",
            "Not copied, in use or deleted: {1}.",
            "Not saved: {3}.",
            "Check the folder: an incomplete file can be left there, and its name can end in \".part\".",
            "If you chose a cloud service, check there that the upload has finished.",
        ),
        "the outcome of saving all recordings was told wrongly",
    )
    expectOwner(
        folder.copies.keys.toList() == listOf("full", "stuck", "new", "incomplete"),
        "the wrong recordings were copied: ${folder.copies.keys}",
    )
    for (name in listOf("new", "incomplete")) {
        expectOwner(
            folder.copies.getValue(name).content.toByteArray().contentEquals(recording),
            "a failed copy kept $name back",
        )
    }

    val again = FakeCopyFolder(mapOf("there" to 1L))
    expectOwner(
        saveAll(listOf("there"), again) == "Copies saved: {0}.\nAlready in the folder: {1}.",
        "a second attempt was told wrongly",
    )
    expectOwner(again.copies.isEmpty(), "a recording was saved twice")

    val unreadable = FakeCopyFolder(null)
    expectOwner(
        saveAll(listOf("new"), unreadable) == "No copy was saved, because the folder cannot be read.",
        "an unreadable folder was told wrongly",
    )
    expectOwner(unreadable.copies.isEmpty(), "a file was made in an unreadable folder")
}

fun main() {
    connectionTypePolicyIsClosedAndExact()
    captureOwnersRejectStaleAndUnauthorizedDemand()
    controlledInputOwnerIdentityIsExact()
    boundedInputQueuePreservesFifoAndCapacity()
    boundedInputQueueRetiresOnlyExactOwner()
    serviceStatusGenerationIsMonotonicAndIdempotent()
    serviceGenerationCommitsOnlyCompleteStartup()
    serviceGenerationRetirementPlansAreStableAndExact()
    injectedInputNeverReachesConsent()
    startsWaitOnlyForAnEndingListener()
    aCopyOfARecordingIsWholeOrGone()
    allRecordingsAreSavedIndependently()
    check(ownerAssertions == 312) { "owner-state assertion inventory changed: $ownerAssertions" }
    println("ANDROID_OWNER_STATE_TEST=pass scenarios=12 assertions=$ownerAssertions kotlin=2.2.21")
}
