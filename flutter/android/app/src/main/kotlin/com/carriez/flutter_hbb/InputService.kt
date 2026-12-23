package com.carriez.flutter_hbb

/**
 * Handle remote input and dispatch android gesture
 *
 * Inspired by [droidVNC-NG] https://github.com/bk138/droidVNC-NG
 */

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.InputMethod
import android.graphics.Path
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.InputType
import android.util.Log
import android.widget.EditText
import android.view.accessibility.AccessibilityEvent
import android.view.ViewGroup.LayoutParams
import android.view.accessibility.AccessibilityNodeInfo
import android.view.KeyEvent as KeyEventAndroid
import android.view.ViewConfiguration
import android.graphics.Rect
import android.media.AudioManager
import android.accessibilityservice.AccessibilityServiceInfo
import android.accessibilityservice.AccessibilityServiceInfo.FLAG_INPUT_METHOD_EDITOR
import android.accessibilityservice.AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
import android.view.inputmethod.EditorInfo
import androidx.annotation.RequiresApi
import java.util.*
import java.lang.Character
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import hbb.MessageOuterClass.KeyEvent
import hbb.MessageOuterClass.KeyboardMode
import hbb.KeyEventConverter

// const val BUTTON_UP = 2
// const val BUTTON_BACK = 0x08

const val LEFT_DOWN = 9
const val LEFT_MOVE = 8
const val LEFT_UP = 10
const val RIGHT_UP = 18
// (BUTTON_BACK << 3) | BUTTON_UP
const val BACK_UP = 66
const val WHEEL_BUTTON_DOWN = 33
const val WHEEL_BUTTON_UP = 34

const val TOUCH_SCALE_START = 1
const val TOUCH_SCALE = 2
const val TOUCH_SCALE_END = 3
const val TOUCH_PAN_START = 4
const val TOUCH_PAN_UPDATE = 5
const val TOUCH_PAN_END = 6

const val WHEEL_DURATION = 50L
const val LONG_TAP_DELAY = 200L
private const val MAX_PENDING_KEY_ACTIONS = 64

/** Only for keys that are let go. The app on the screen must not take a key for held because others repeat. */
private const val RESERVED_KEY_ACTIONS = 16
private const val MAX_NODE_REQUESTS = 512
private const val MAX_NODE_DEPTH = 64
private const val MAX_NODE_MILLIS = 1000L

/**
 * What one step of a key event may still ask of the app on the screen. Each request for one of its
 * accessibility nodes is a call into that app, which can answer slowly or describe children without
 * end, and the main thread waits for it. It ends with the peer that sent the key, too.
 */
private class NodeBudget(private val isWanted: () -> Boolean) {
    private val deadline = SystemClock.uptimeMillis() + MAX_NODE_MILLIS
    private var requests = MAX_NODE_REQUESTS

    fun take(): Boolean =
        requests-- > 0 && SystemClock.uptimeMillis() < deadline && isWanted()
}

class InputService : AccessibilityService() {

    companion object {
        @Volatile
        var ctx: InputService? = null
        val isOpen: Boolean
            get() = ctx != null
    }

    private val logTag = "input service"
    private var leftIsDown = false
    private val touchPath = Path()
    private var stroke: GestureDescription.StrokeDescription? = null
    private var lastTouchGestureStartTime = 0L
    private var mouseX = 0
    private var mouseY = 0
    private val mainHandler = Handler(Looper.getMainLooper())
    private val activeInputOwners = mutableSetOf<ControlledInputOwner>()
    private val wheelSwipes = WheelSwipes()
    private val keyActions = ExactOwnerBoundedQueue<KeyEvent>(MAX_PENDING_KEY_ACTIONS)
    private var wheelSwipeInFlight: Swipe? = null
    private var keyDrainPosted = false
    private var destroyed = false
    private var pointerOwner: ControlledInputOwner? = null
    private var pointerSequence: PointerSequence? = null
    private var pendingLongPress: PendingOwnedAction? = null
    private var pendingRecentAction: PendingOwnedAction? = null
    private var delayedActionSequence = 0L
    // 100(tap timeout) + 400(long press timeout)
    private val longPressDuration = ViewConfiguration.getTapTimeout().toLong() + ViewConfiguration.getLongPressTimeout().toLong()

    private var isWaitingLongPress = false

    private var fakeEditTextForTextStateCalculation: EditText? = null

    private var lastX = 0
    private var lastY = 0

    /** For the clipboard: Android shows it only to the app that has the focus. */
    internal val momentOfFocus by lazy { MomentOfFocus(this) }

    /** For the PIN on the lock screen. */
    private val pinPad by lazy {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) PinPad(this) { fieldOnLockScreen?.asksForPassword == true } else null
    }
    private var fieldOnLockScreen: FieldOnLockScreen? = null

    private val volumeController: VolumeController by lazy { VolumeController(applicationContext.getSystemService(AUDIO_SERVICE) as AudioManager) }

    private data class PendingOwnedAction(
        val owner: ControlledInputOwner,
        val sequence: Long,
        val runnable: Runnable,
    )

    private enum class PointerSequence {
        MOUSE,
        TOUCH,
    }

    private val nextWheelSwipe = Runnable { swipeForWheel() }
    private val keyDrain = Runnable { drainKeyAction() }

    @Synchronized
    internal fun registerInputOwner(owner: ControlledInputOwner): Boolean {
        if (destroyed || !owner.isValid) {
            return false
        }
        activeInputOwners.add(owner)
        return true
    }

    @Synchronized
    internal fun retireInputOwner(owner: ControlledInputOwner) {
        activeInputOwners.remove(owner)
        wheelSwipes.removeOwner(owner)
        keyActions.removeOwner(owner)
        cancelLongPress(owner)
        cancelRecentAction(owner)
        if (pointerOwner == owner) {
            finishAndResetPointerSequence()
        }
    }

    @Synchronized
    internal fun retireServiceGeneration(serviceGeneration: Long) {
        val owners = activeInputOwners
            .filter { it.serviceGeneration == serviceGeneration }
            .toList()
        for (owner in owners) {
            retireInputOwner(owner)
        }
    }

    /**
     * An event that does not fit is dropped, for example a click while another viewer drags something
     * or the rest of a drag whose start was not delivered. False ends the session.
     */
    @Synchronized
    internal fun onMouseInput(
        owner: ControlledInputOwner,
        mask: Int,
        _x: Int,
        _y: Int,
    ): Boolean {
        if (destroyed || owner !in activeInputOwners) {
            return true
        }
        val activePointerOwner = pointerOwner
        if (activePointerOwner != null) {
            if (activePointerOwner != owner ||
                pointerSequence != PointerSequence.MOUSE ||
                (mask != 0 && mask != LEFT_MOVE && mask != LEFT_UP)
            ) {
                return true
            }
        }
        // Rust sends the position of the peer's pointer with every event, also with a button.
        val oldX = mouseX
        val oldY = mouseY
        movePointerTo(_x * SCREEN_INFO.scale, _y * SCREEN_INFO.scale)
        if (isWaitingLongPress) {
            val delta = abs(oldX - mouseX) + abs(oldY - mouseY)
            if (delta > 8) {
                isWaitingLongPress = false
            }
        }

        // left button down, was up
        if (mask == LEFT_DOWN) {
            if (leftIsDown || pointerOwner != null) {
                return true
            }
            pointerOwner = owner
            pointerSequence = PointerSequence.MOUSE
            isWaitingLongPress = true
            if (!scheduleLongPress(owner)) {
                isWaitingLongPress = false
                pointerOwner = null
                pointerSequence = null
                return false
            }

            leftIsDown = true
            startGesture(mouseX, mouseY)
            return true
        }

        // left down, was down
        if (leftIsDown) {
            if (pointerOwner != owner) {
                return true
            }
            continueGesture(mouseX, mouseY)
        }

        // left up, was down
        if (mask == LEFT_UP) {
            if (leftIsDown) {
                leftIsDown = false
                isWaitingLongPress = false
                cancelLongPress(owner)
                endGesture(mouseX, mouseY)
                pointerOwner = null
                pointerSequence = null
                return true
            }
        }

        if (mask == RIGHT_UP) {
            longPress(mouseX, mouseY)
            return true
        }

        if (mask == BACK_UP) {
            pressSystemButton(GLOBAL_ACTION_BACK)
            return true
        }

        // long WHEEL_BUTTON_DOWN -> GLOBAL_ACTION_RECENTS
        if (mask == WHEEL_BUTTON_DOWN) {
            if (pendingRecentAction != null) {
                return true
            }
            return scheduleRecentAction(owner)
        }

        // wheel button up
        if (mask == WHEEL_BUTTON_UP) {
            val pending = pendingRecentAction
            if (pending != null) {
                if (pending.owner != owner) {
                    return true
                }
                cancelRecentAction(owner)
                pressSystemButton(GLOBAL_ACTION_HOME)
            }
            return true
        }
        return true
    }

    /** Drops what does not fit, as [onMouseInput] does. */
    @Synchronized
    internal fun onTouchInput(
        owner: ControlledInputOwner,
        mask: Int,
        _x: Int,
        _y: Int,
    ): Boolean {
        if (destroyed || owner !in activeInputOwners) {
            return true
        }
        when (mask) {
            TOUCH_PAN_UPDATE -> {
                if (pointerOwner != owner || pointerSequence != PointerSequence.TOUCH) {
                    return true
                }
                movePointerTo(mouseX - _x * SCREEN_INFO.scale, mouseY - _y * SCREEN_INFO.scale)
                continueGesture(mouseX, mouseY)
            }
            TOUCH_PAN_START -> {
                if (pointerOwner != null) {
                    return true
                }
                pointerOwner = owner
                pointerSequence = PointerSequence.TOUCH
                movePointerTo(_x * SCREEN_INFO.scale, _y * SCREEN_INFO.scale)
                startGesture(mouseX, mouseY)
            }
            TOUCH_PAN_END -> {
                if (pointerOwner != owner || pointerSequence != PointerSequence.TOUCH) {
                    return true
                }
                endGesture(mouseX, mouseY)
                pointerOwner = null
                pointerSequence = null
                movePointerTo(_x * SCREEN_INFO.scale, _y * SCREEN_INFO.scale)
            }
            else -> {}
        }
        return true
    }

    /**
     * Keeps the pointer on the screen. Rust bounds what one event may ask for, but many movements
     * add up, and a gesture throws when its path leaves the range of valid positions.
     */
    private fun movePointerTo(x: Int, y: Int) {
        mouseX = x.coerceIn(0, max(0, SCREEN_INFO.width * SCREEN_INFO.scale - 1))
        mouseY = y.coerceIn(0, max(0, SCREEN_INFO.height * SCREEN_INFO.scale - 1))
    }

    /** The wheel of a viewer whose pointer is at [_x], [_y]. Nothing here can end the session. */
    @Synchronized
    internal fun onWheelInput(owner: ControlledInputOwner, _x: Int, _y: Int, stepsX: Int, stepsY: Int) {
        if (destroyed || owner !in activeInputOwners || pointerOwner != null) {
            return
        }
        movePointerTo(_x * SCREEN_INFO.scale, _y * SCREEN_INFO.scale)
        wheelSwipes.turn(owner, mouseX, mouseY, stepsX, stepsY)
        mainHandler.removeCallbacks(nextWheelSwipe)
        mainHandler.post(nextWheelSwipe)
    }

    @Synchronized
    private fun swipeForWheel() {
        if (destroyed || wheelSwipeInFlight != null) {
            return
        }
        if (pointerOwner != null) {
            // A button was pressed meanwhile. A swipe would end its gesture.
            wheelSwipes.clear()
            return
        }
        val swipe = wheelSwipes.next(
            SCREEN_INFO.width * SCREEN_INFO.scale, SCREEN_INFO.height * SCREEN_INFO.scale,
        ) ?: return
        touchesScreen()
        val path = Path().apply {
            moveTo(swipe.fromX.toFloat(), swipe.fromY.toFloat())
            lineTo(swipe.toX.toFloat(), swipe.toY.toFloat())
        }
        val callback = object : GestureResultCallback() {
            override fun onCompleted(gestureDescription: GestureDescription) = wheelSwipeEnded(swipe)

            override fun onCancelled(gestureDescription: GestureDescription) = wheelSwipeEnded(swipe)
        }
        wheelSwipeInFlight = swipe
        val dispatched = try {
            val stroke = GestureDescription.StrokeDescription(path, 0, WHEEL_DURATION)
            dispatchGesture(GestureDescription.Builder().addStroke(stroke).build(), callback, mainHandler)
        } catch (e: RuntimeException) {
            Log.e(logTag, "Dropped a wheel gesture that failed", e)
            false
        }
        if (!dispatched) {
            wheelSwipeInFlight = null
        }
    }

    @Synchronized
    private fun wheelSwipeEnded(swipe: Swipe) {
        if (wheelSwipeInFlight === swipe) {
            wheelSwipeInFlight = null
            swipeForWheel()
        }
    }

    private fun nextDelayedActionSequence(): Long? {
        if (delayedActionSequence == Long.MAX_VALUE) {
            return null
        }
        delayedActionSequence += 1
        return delayedActionSequence
    }

    @Synchronized
    private fun scheduleLongPress(owner: ControlledInputOwner): Boolean {
        cancelLongPress(null)
        val sequence = nextDelayedActionSequence() ?: return false
        val runnable = Runnable { runLongPress(owner, sequence) }
        pendingLongPress = PendingOwnedAction(owner, sequence, runnable)
        if (mainHandler.postDelayed(runnable, longPressDuration)) {
            return true
        }
        pendingLongPress = null
        return false
    }

    @Synchronized
    private fun runLongPress(owner: ControlledInputOwner, sequence: Long) {
        val pending = pendingLongPress
        if (pending?.owner != owner || pending.sequence != sequence) {
            return
        }
        pendingLongPress = null
        if (destroyed ||
            owner !in activeInputOwners ||
            pointerOwner != owner ||
            !leftIsDown ||
            !isWaitingLongPress
        ) {
            return
        }
        isWaitingLongPress = false
        continueGesture(mouseX, mouseY)
    }

    @Synchronized
    private fun cancelLongPress(owner: ControlledInputOwner?) {
        val pending = pendingLongPress ?: return
        if (owner != null && pending.owner != owner) {
            return
        }
        mainHandler.removeCallbacks(pending.runnable)
        pendingLongPress = null
    }

    @Synchronized
    private fun scheduleRecentAction(owner: ControlledInputOwner): Boolean {
        val sequence = nextDelayedActionSequence() ?: return false
        val runnable = Runnable { runRecentAction(owner, sequence) }
        pendingRecentAction = PendingOwnedAction(owner, sequence, runnable)
        if (mainHandler.postDelayed(runnable, LONG_TAP_DELAY)) {
            return true
        }
        pendingRecentAction = null
        return false
    }

    @Synchronized
    private fun runRecentAction(owner: ControlledInputOwner, sequence: Long) {
        val pending = pendingRecentAction
        if (destroyed ||
            pending?.owner != owner ||
            pending.sequence != sequence ||
            owner !in activeInputOwners
        ) {
            return
        }
        pendingRecentAction = null
        pressSystemButton(GLOBAL_ACTION_RECENTS)
    }

    @Synchronized
    private fun cancelRecentAction(owner: ControlledInputOwner?) {
        val pending = pendingRecentAction ?: return
        if (owner != null && pending.owner != owner) {
            return
        }
        mainHandler.removeCallbacks(pending.runnable)
        pendingRecentAction = null
    }

    private fun finishAndResetPointerSequence() {
        cancelLongPress(pointerOwner)
        if (stroke != null) {
            endGesture(mouseX, mouseY)
        }
        leftIsDown = false
        isWaitingLongPress = false
        pointerOwner = null
        pointerSequence = null
        stroke = null
        touchPath.reset()
    }

    private fun performClick(x: Int, y: Int, duration: Long) {
        touchesScreen()
        val path = Path()
        path.moveTo(x.toFloat(), y.toFloat())
        try {
            val longPressStroke = GestureDescription.StrokeDescription(path, 0, duration)
            val builder = GestureDescription.Builder()
            builder.addStroke(longPressStroke)
            dispatchGesture(builder.build(), null, null)
        } catch (e: Exception) {
            Log.e(logTag, "performClick, error:$e")
        }
    }

    private fun longPress(x: Int, y: Int) {
        performClick(x, y, longPressDuration)
    }

    private fun startGesture(x: Int, y: Int) {
        touchesScreen()
        touchPath.reset()
        touchPath.moveTo(x.toFloat(), y.toFloat())
        lastTouchGestureStartTime = System.currentTimeMillis()
        lastX = x
        lastY = y
    }

    private fun doDispatchGesture(x: Int, y: Int, willContinue: Boolean) {
        touchPath.lineTo(x.toFloat(), y.toFloat())
        var duration = System.currentTimeMillis() - lastTouchGestureStartTime
        if (duration <= 0) {
            duration = 1
        }
        try {
            stroke = stroke?.continueStroke(touchPath, 0, duration, willContinue)
                ?: GestureDescription.StrokeDescription(touchPath, 0, duration, willContinue)
            stroke?.let {
                val builder = GestureDescription.Builder()
                builder.addStroke(it)
                dispatchGesture(builder.build(), null, null)
            }
        } catch (e: Exception) {
            Log.e(logTag, "doDispatchGesture, willContinue:$willContinue, error:$e")
        }
    }

    private fun continueGesture(x: Int, y: Int) {
        doDispatchGesture(x, y, true)
        touchPath.reset()
        touchPath.moveTo(x.toFloat(), y.toFloat())
        lastTouchGestureStartTime = System.currentTimeMillis()
        lastX = x
        lastY = y
    }

    private fun endGesture(x: Int, y: Int) {
        doDispatchGesture(x, y, false)
        touchPath.reset()
        stroke = null
    }

    /**
     * An event that does not fit is dropped: on Android 11 and 12 the app on the screen can be slower than
     * a held key repeats. False ends the session.
     */
    @Synchronized
    internal fun onKeyEvent(owner: ControlledInputOwner, data: ByteArray): Boolean {
        if (destroyed || owner !in activeInputOwners) {
            return true
        }
        val keyEvent = try {
            KeyEvent.parseFrom(data)
        } catch (e: Exception) {
            Log.w(logTag, "Rejected malformed Android key input", e)
            return false
        }
        // Android would go on with the repeats after the key was let go. Text can be the same twice.
        if (keyEvent.getDown() && !keyEvent.getPress() && !keyEvent.hasSeq() && keyActions.isLast(owner, keyEvent)) {
            return true
        }
        val isRelease = !keyEvent.getDown() && !keyEvent.getPress()
        val hasRoom = isRelease || keyActions.size < MAX_PENDING_KEY_ACTIONS - RESERVED_KEY_ACTIONS
        if (!hasRoom || !keyActions.offer(owner, keyEvent)) {
            Log.w(logTag, "Dropped a key event: the app on the screen does not keep up")
        }
        if (!scheduleKeyDrain()) {
            keyActions.removeOwner(owner)
        }
        return true
    }

    @Synchronized
    private fun scheduleKeyDrain(): Boolean {
        if (destroyed || keyDrainPosted || keyActions.size == 0) {
            return !destroyed
        }
        keyDrainPosted = true
        if (mainHandler.post(keyDrain)) {
            return true
        }
        keyDrainPosted = false
        return false
    }

    /**
     * Takes one key event under the monitor and processes it outside. On Android 11 and 12 the app on
     * the screen can delay every step, and all peers and their removal would wait for the monitor.
     * Only the main thread comes here, so key events stay in order.
     */
    private fun drainKeyAction() {
        val next = nextKeyAction()
        if (next != null) {
            try {
                processKeyEvent(next.owner, next.value)
            } catch (e: RuntimeException) {
                // An exception that leaves the main thread's handler ends the whole service.
                Log.e(logTag, "Dropped a key event that failed", e)
            }
        }
        scheduleKeyDrain()
    }

    @Synchronized
    private fun nextKeyAction(): OwnedControlledInput<KeyEvent>? {
        keyDrainPosted = false
        var next = keyActions.poll()
        while (next != null && !isActive(next.owner)) {
            next = keyActions.poll()
        }
        return next
    }

    @Synchronized
    private fun isActive(owner: ControlledInputOwner): Boolean =
        !destroyed && owner in activeInputOwners

    private fun processKeyEvent(owner: ControlledInputOwner, keyEvent: KeyEvent) {
        val keyboardMode = keyEvent.getMode()

        var textToCommit: String? = null

        // [down] indicates the key's state(down or up).
        // [press] indicates a click event(down and up).
        // https://github.com/rustdesk/rustdesk/blob/3a7594755341f023f56fa4b6a43b60d6b47df88d/flutter/lib/models/input_model.dart#L688
        if (keyEvent.hasSeq()) {
            textToCommit = keyEvent.getSeq()
        } else if (keyboardMode == KeyboardMode.Legacy) {
            // A letter with Ctrl is no text: Ctrl+C copies.
            if (keyEvent.hasChr() && !KeyEventConverter.isShortcut(keyEvent) &&
                (keyEvent.getDown() || keyEvent.getPress())) {
                val chr = keyEvent.getChr()
                if (chr != null) {
                    textToCommit = String(Character.toChars(chr))
                }
            }
        } else if (keyboardMode == KeyboardMode.Translate) {
        } else {
        }

        var ke: KeyEventAndroid? = null
        if (Build.VERSION.SDK_INT < 33 || textToCommit == null) {
            ke = KeyEventConverter.toAndroidKeyEvent(keyEvent)
        }
        ke?.let { event ->
            if (tryHandleVolumeKeyEvent(event)) {
                return
            } else if (tryHandlePowerKeyEvent(event)) {
                return
            }
        }

        if (!isActive(owner)) {
            return
        }
        if (Build.VERSION.SDK_INT >= 33) {
            val pad = pinPad
            if (pad != null && pad.isLocked() && !lockScreenTakes(textToCommit)) {
                if (textToCommit != null) {
                    pad.type(textToCommit)
                } else if (keyEvent.getDown() || keyEvent.getPress()) {
                    ke?.let { pad.press(it.keyCode) }
                }
                return
            }
            getInputMethod()?.let { inputMethod ->
                inputMethod.getCurrentInputConnection()?.let { inputConnection ->
                    if (textToCommit != null) {
                        textToCommit?.let { text ->
                            inputConnection.commitText(text, 1, null)
                        }
                    } else {
                        ke?.let { event ->
                            inputConnection.sendKeyEvent(event)
                            if (keyEvent.getPress()) {
                                val actionUpEvent = KeyEventAndroid(KeyEventAndroid.ACTION_UP, event.keyCode)
                                inputConnection.sendKeyEvent(actionUpEvent)
                            }
                        }
                    }
                }
            }
        } else {
            ke?.let { event ->
                val possibleNodes = possibleAccessibiltyNodes(NodeBudget { isActive(owner) })
                val budget = NodeBudget { isActive(owner) }
                for (item in possibleNodes) {
                    val success = trySendKeyEvent(event, item, textToCommit, budget)
                    if (success) {
                        if (keyEvent.getPress()) {
                            val actionUpEvent = KeyEventAndroid(KeyEventAndroid.ACTION_UP, event.keyCode)
                            trySendKeyEvent(actionUpEvent, item, textToCommit, budget)
                        }
                        break
                    }
                }
            }
        }
    }

    private fun tryHandleVolumeKeyEvent(event: KeyEventAndroid): Boolean {
        when (event.keyCode) {
            KeyEventAndroid.KEYCODE_VOLUME_UP -> {
                if (event.action == KeyEventAndroid.ACTION_DOWN) {
                    volumeController.raiseVolume(null, true, AudioManager.STREAM_SYSTEM)
                }
                return true
            }
            KeyEventAndroid.KEYCODE_VOLUME_DOWN -> {
                if (event.action == KeyEventAndroid.ACTION_DOWN) {
                    volumeController.lowerVolume(null, true, AudioManager.STREAM_SYSTEM)
                }
                return true
            }
            KeyEventAndroid.KEYCODE_VOLUME_MUTE -> {
                if (event.action == KeyEventAndroid.ACTION_DOWN) {
                    volumeController.toggleMute(true, AudioManager.STREAM_SYSTEM)
                }
                return true
            }
            else -> {
                return false
            }
        }
    }

    private fun tryHandlePowerKeyEvent(event: KeyEventAndroid): Boolean {
        if (event.keyCode == KeyEventAndroid.KEYCODE_POWER) {
            // Perform power dialog action when action is up
            if (event.action == KeyEventAndroid.ACTION_UP) {
                performGlobalAction(GLOBAL_ACTION_POWER_DIALOG);
            }
            return true
        }
        return false
    }

    private fun insertAccessibilityNode(list: LinkedList<AccessibilityNodeInfo>, node: AccessibilityNodeInfo) {
        if (node == null) {
            return
        }
        if (list.contains(node)) {
            return
        }
        list.add(node)
    }

    private fun findChildNode(
        node: AccessibilityNodeInfo?,
        budget: NodeBudget,
        depth: Int = 0,
    ): AccessibilityNodeInfo? {
        if (node == null) {
            return null
        }
        if (node.isEditable() && node.isFocusable()) {
            return node
        }
        if (depth >= MAX_NODE_DEPTH) {
            return null
        }
        val childCount = node.getChildCount()
        for (i in 0 until childCount) {
            if (!budget.take()) {
                return null
            }
            val child = node.getChild(i)
            if (child != null) {
                if (child.isEditable() && child.isFocusable()) {
                    return child
                }
                if (Build.VERSION.SDK_INT < 33) {
                    child.recycle()
                }
            }
        }
        for (i in 0 until childCount) {
            if (!budget.take()) {
                return null
            }
            val child = node.getChild(i)
            if (child != null) {
                val result = findChildNode(child, budget, depth + 1)
                if (Build.VERSION.SDK_INT < 33) {
                    if (child != result) {
                        child.recycle()
                    }
                }
                if (result != null) {
                    return result
                }
            }
        }
        return null
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    override fun onCreateInputMethod(): InputMethod {
        val field = FieldOnLockScreen()
        fieldOnLockScreen = field
        return object : InputMethod(this) {
            override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
                val isPassword = isPasswordType(attribute.inputType)
                field.begins(attribute.packageName, attribute.fieldId, isPassword, restarting, pinPad?.isLocked() == true)
            }
        }
    }

    /** The screen goes off, or the phone was unlocked. */
    internal fun lockScreenIsOver() {
        fieldOnLockScreen?.isOver()
    }

    private fun touchesScreen() {
        pinPad?.touched()
        fieldOnLockScreen?.touched()
    }

    private fun pressSystemButton(action: Int) {
        fieldOnLockScreen?.touched()
        performGlobalAction(action)
    }

    /** [text] is null for a key without any. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun lockScreenTakes(text: String?): Boolean =
        inputMethod?.currentInputConnection != null &&
            fieldOnLockScreen?.takes(text, SystemClock.uptimeMillis()) == true

    private fun isPasswordType(type: Int): Boolean = when (type and InputType.TYPE_MASK_CLASS) {
        InputType.TYPE_CLASS_TEXT -> type and InputType.TYPE_MASK_VARIATION in listOf(
            InputType.TYPE_TEXT_VARIATION_PASSWORD, InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
        )
        InputType.TYPE_CLASS_NUMBER ->
            type and InputType.TYPE_MASK_VARIATION == InputType.TYPE_NUMBER_VARIATION_PASSWORD
        else -> false
    }

    private fun possibleAccessibiltyNodes(budget: NodeBudget): LinkedList<AccessibilityNodeInfo> {
        val linkedList = LinkedList<AccessibilityNodeInfo>()
        val latestList = LinkedList<AccessibilityNodeInfo>()

        val focusInput =
            if (budget.take()) findFocus(AccessibilityNodeInfo.FOCUS_INPUT) else null
        val focusAccessibilityInput =
            if (budget.take()) findFocus(AccessibilityNodeInfo.FOCUS_ACCESSIBILITY) else null

        val rootInActiveWindow = if (budget.take()) getRootInActiveWindow() else null

        if (focusInput != null) {
            if (focusInput.isFocusable() && focusInput.isEditable()) {
                insertAccessibilityNode(linkedList, focusInput)
            } else {
                insertAccessibilityNode(latestList, focusInput)
            }
        }

        if (focusAccessibilityInput != null) {
            if (focusAccessibilityInput.isFocusable() && focusAccessibilityInput.isEditable()) {
                insertAccessibilityNode(linkedList, focusAccessibilityInput)
            } else {
                insertAccessibilityNode(latestList, focusAccessibilityInput)
            }
        }

        val childFromFocusInput = findChildNode(focusInput, budget)

        if (childFromFocusInput != null) {
            insertAccessibilityNode(linkedList, childFromFocusInput)
        }

        val childFromFocusAccessibilityInput = findChildNode(focusAccessibilityInput, budget)
        if (childFromFocusAccessibilityInput != null) {
            insertAccessibilityNode(linkedList, childFromFocusAccessibilityInput)
        }

        if (rootInActiveWindow != null) {
            insertAccessibilityNode(linkedList, rootInActiveWindow)
        }

        for (item in latestList) {
            insertAccessibilityNode(linkedList, item)
        }

        return linkedList
    }

    private fun trySendKeyEvent(
        event: KeyEventAndroid,
        node: AccessibilityNodeInfo,
        textToCommit: String?,
        budget: NodeBudget,
    ): Boolean {
        if (!budget.take() || !node.refresh()) {
            return false
        }
        if (textToCommit == null && event.isCtrlPressed) {
            shortcutAction(event.keyCode)?.let { action ->
                return event.action != KeyEventAndroid.ACTION_DOWN ||
                    (budget.take() && performShortcut(node, action))
            }
        }
        this.fakeEditTextForTextStateCalculation?.setSelection(0,0)
        this.fakeEditTextForTextStateCalculation?.setText(null)

        // Only the characters matter, not the styles that the app put on them.
        val text = node.getText()?.toString()
        val isShowingHint = node.isShowingHintText()

        var textSelectionStart = node.textSelectionStart
        var textSelectionEnd = node.textSelectionEnd

        // The app reports any selection it likes, but the editor below throws on one that is not
        // within its own text. That text is empty where the app shows a hint.
        val editorLength =
            if (text == null || (isShowingHint && textToCommit == null)) 0 else text.length
        if (textSelectionStart < 0 || textSelectionEnd < 0) {
            textSelectionStart = -1
            textSelectionEnd = -1
        } else {
            textSelectionEnd = min(textSelectionEnd, editorLength)
            textSelectionStart = min(textSelectionStart, textSelectionEnd)
        }

        var success = false

        if (textToCommit != null) {
            if ((textSelectionStart == -1) || (textSelectionEnd == -1)) {
                val newText = textToCommit
                this.fakeEditTextForTextStateCalculation?.setText(newText)
                success = updateTextForAccessibilityNode(node, budget)
            } else if (text != null) {
                this.fakeEditTextForTextStateCalculation?.setText(text)
                this.fakeEditTextForTextStateCalculation?.setSelection(
                    textSelectionStart,
                    textSelectionEnd
                )
                this.fakeEditTextForTextStateCalculation?.text?.insert(textSelectionStart, textToCommit)
                success = updateTextAndSelectionForAccessibiltyNode(node, budget)
            }
        } else {
            if (isShowingHint) {
                this.fakeEditTextForTextStateCalculation?.setText(null)
            } else {
                this.fakeEditTextForTextStateCalculation?.setText(text)
            }
            if (textSelectionStart != -1 && textSelectionEnd != -1) {
                this.fakeEditTextForTextStateCalculation?.setSelection(
                    textSelectionStart,
                    textSelectionEnd
                )
            }

            this.fakeEditTextForTextStateCalculation?.let {
                // This is essiential to make sure layout object is created. OnKeyDown may not work if layout is not created.
                val rect = Rect()
                node.getBoundsInScreen(rect)

                it.layout(rect.left, rect.top, rect.right, rect.bottom)
                it.onPreDraw()
                if (event.action == KeyEventAndroid.ACTION_DOWN) {
                    it.onKeyDown(event.getKeyCode(), event)
                } else if (event.action == KeyEventAndroid.ACTION_UP) {
                    it.onKeyUp(event.getKeyCode(), event)
                } else {}
            }

            success = updateTextAndSelectionForAccessibiltyNode(node, budget)
        }
        return success
    }

    /** Before Android 13 a field gets no keys from this service, but it can be asked for the same. */
    private fun shortcutAction(keyCode: Int): Int? = when (keyCode) {
        KeyEventAndroid.KEYCODE_A -> AccessibilityNodeInfo.ACTION_SET_SELECTION
        KeyEventAndroid.KEYCODE_C -> AccessibilityNodeInfo.ACTION_COPY
        KeyEventAndroid.KEYCODE_V -> AccessibilityNodeInfo.ACTION_PASTE
        KeyEventAndroid.KEYCODE_X -> AccessibilityNodeInfo.ACTION_CUT
        else -> null
    }

    private fun performShortcut(node: AccessibilityNodeInfo, action: Int): Boolean {
        if (action != AccessibilityNodeInfo.ACTION_SET_SELECTION) {
            return node.performAction(action)
        }
        val all = Bundle()
        all.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, 0)
        all.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, node.text?.length ?: 0)
        return node.performAction(action, all)
    }

    private fun updateTextForAccessibilityNode(
        node: AccessibilityNodeInfo,
        budget: NodeBudget,
    ): Boolean {
        if (!budget.take()) {
            return false
        }
        var success = false
        this.fakeEditTextForTextStateCalculation?.text?.let {
            val arguments = Bundle()
            arguments.putCharSequence(
                AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE,
                it.toString()
            )
            success = node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, arguments)
        }
        return success
    }

    private fun updateTextAndSelectionForAccessibiltyNode(
        node: AccessibilityNodeInfo,
        budget: NodeBudget,
    ): Boolean {
        var success = updateTextForAccessibilityNode(node, budget)

        if (success && budget.take()) {
            val selectionStart = this.fakeEditTextForTextStateCalculation?.selectionStart
            val selectionEnd = this.fakeEditTextForTextStateCalculation?.selectionEnd

            if (selectionStart != null && selectionEnd != null) {
                val arguments = Bundle()
                arguments.putInt(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT,
                    selectionStart
                )
                arguments.putInt(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT,
                    selectionEnd
                )
                success = node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, arguments)
            }
        }

        return success
    }


    override fun onAccessibilityEvent(event: AccessibilityEvent) {
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        synchronized(this) {
            destroyed = false
        }
        ctx = this
        val info = AccessibilityServiceInfo()
        // From Android 13 on this service types like a keyboard and needs no other app's windows.
        info.flags = if (Build.VERSION.SDK_INT >= 33) {
            FLAG_INPUT_METHOD_EDITOR
        } else {
            FLAG_RETRIEVE_INTERACTIVE_WINDOWS
        }
        setServiceInfo(info)
        fakeEditTextForTextStateCalculation = EditText(this)
        // Size here doesn't matter, we won't show this view.
        fakeEditTextForTextStateCalculation?.layoutParams = LayoutParams(100, 100)
        fakeEditTextForTextStateCalculation?.onPreDraw()
        pinPad?.start()
        MainService.inputControlStarted()
        Log.d(logTag, "onServiceConnected!")
    }

    override fun onDestroy() {
        synchronized(this) {
            destroyed = true
            activeInputOwners.clear()
            wheelSwipes.clear()
            keyActions.clear()
            wheelSwipeInFlight = null
            keyDrainPosted = false
            cancelLongPress(null)
            cancelRecentAction(null)
            pointerOwner = null
            pointerSequence = null
            leftIsDown = false
            isWaitingLongPress = false
            stroke = null
            touchPath.reset()
            fakeEditTextForTextStateCalculation = null
            mainHandler.removeCallbacks(nextWheelSwipe)
            mainHandler.removeCallbacks(keyDrain)
        }
        momentOfFocus.end()
        pinPad?.end()
        if (ctx === this) {
            ctx = null
        }
        MainService.inputControlEnded()
        super.onDestroy()
    }

    override fun onInterrupt() {
        synchronized(this) {
            val owners = activeInputOwners.toList()
            for (owner in owners) {
                retireInputOwner(owner)
            }
        }
    }
}
