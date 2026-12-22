package com.carriez.flutter_hbb

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/** The way of a finger on the screen, in pixels. */
internal data class Swipe(val fromX: Int, val fromY: Int, val toX: Int, val toY: Int)

/**
 * Makes swipes of the mouse wheel of a viewer. An accessibility service can only touch the screen.
 *
 * What the wheel turns while a swipe is going on is added up. So a fast wheel makes longer swipes, and the
 * screen stands still when the hand does.
 */
internal class WheelSwipes {
    private companion object {
        /** More than any swipe needs, so the sum stays small. */
        const val MOST_STEPS = 64

        /** A step is a sixth of the shorter side, about 60 dp. */
        const val STEPS_ON_THE_SCREEN = 6

        /** At the edges a swipe belongs to Android: it goes back or home, or opens the notifications. */
        const val EDGE = 16
    }

    private var owner: ControlledInputOwner? = null
    private var x = 0
    private var y = 0
    private var steps = 0
    private var isHorizontal = false

    /** The pointer is at [x], [y]. Positive steps move the finger to the right or down, negative ones back. */
    fun turn(owner: ControlledInputOwner, x: Int, y: Int, stepsX: Int, stepsY: Int) {
        val isHorizontal = abs(stepsX) > abs(stepsY)
        if (owner != this.owner || isHorizontal != this.isHorizontal) {
            steps = 0
        }
        this.owner = owner
        this.isHorizontal = isHorizontal
        this.x = x
        this.y = y
        val turned = (if (isHorizontal) stepsX else stepsY).coerceIn(-MOST_STEPS, MOST_STEPS)
        steps = (steps + turned).coerceIn(-MOST_STEPS, MOST_STEPS)
    }

    /** The swipe for everything that was turned since the last one, or null. */
    fun next(width: Int, height: Int): Swipe? {
        val distance = steps * (min(width, height) / STEPS_ON_THE_SCREEN)
        steps = 0
        if (distance == 0) {
            return null
        }
        return if (isHorizontal) {
            val (from, to) = way(x, distance, width)
            Swipe(from, y, to, y)
        } else {
            val (from, to) = way(y, distance, height)
            Swipe(x, from, x, to)
        }
    }

    /** From [start] as far as the screen goes. Only without room for one step it starts elsewhere. */
    private fun way(start: Int, distance: Int, size: Int): Pair<Int, Int> {
        val first = size / EDGE
        val last = size - 1 - first
        val step = min(size / STEPS_ON_THE_SCREEN, abs(distance))
        return if (distance > 0) {
            val from = start.coerceIn(first, last - step)
            Pair(from, min(last, from + distance))
        } else {
            val from = start.coerceIn(first + step, last)
            Pair(from, max(first, from + distance))
        }
    }

    fun removeOwner(owner: ControlledInputOwner) {
        if (owner == this.owner) {
            clear()
        }
    }

    fun clear() {
        owner = null
        steps = 0
    }
}
