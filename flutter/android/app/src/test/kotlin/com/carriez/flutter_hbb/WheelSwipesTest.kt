package com.carriez.flutter_hbb

import kotlin.math.abs

private const val WIDTH = 720
private const val HEIGHT = 1520
private const val STEP = WIDTH / 6
private val VIEWER = ControlledInputOwner(1, 1, 1)
private val ANOTHER = ControlledInputOwner(1, 2, 2)

private fun WheelSwipes.swipe(width: Int = WIDTH, height: Int = HEIGHT) = next(width, height)

private val cases = mapOf<String, (WheelSwipes) -> Unit>(
    "one step begins at the pointer, and a finger that goes up scrolls down" to { wheel ->
        wheel.turn(VIEWER, 300, 800, 0, -1)
        check(wheel.swipe() == Swipe(300, 800, 300, 800 - STEP))
        check(wheel.swipe() == null) { "it goes on by itself" }
        wheel.turn(VIEWER, 300, 800, 0, 1)
        check(wheel.swipe() == Swipe(300, 800, 300, 800 + STEP))
        wheel.turn(VIEWER, 300, 800, -1, 0)
        check(wheel.swipe() == Swipe(300, 800, 300 - STEP, 800))
    },
    "a fast wheel makes one long swipe" to { wheel ->
        repeat(3) { wheel.turn(VIEWER, 300, 1200, 0, -1) }
        check(wheel.swipe() == Swipe(300, 1200, 300, 1200 - 3 * STEP))
        repeat(1000) { wheel.turn(VIEWER, 300, 1200, 0, -64) }
        val swipe = wheel.swipe()!!
        check(swipe.fromY == 1200 && swipe.toY in 1 until 200) { "$swipe" }
        check(wheel.swipe() == null)
    },
    "back and forth is nothing" to { wheel ->
        wheel.turn(VIEWER, 300, 800, 0, -2)
        wheel.turn(VIEWER, 300, 800, 0, 2)
        check(wheel.swipe() == null)
    },
    "another direction or another viewer begins anew" to { wheel ->
        wheel.turn(VIEWER, 300, 800, 0, -5)
        wheel.turn(VIEWER, 300, 800, 1, 0)
        check(wheel.swipe() == Swipe(300, 800, 300 + STEP, 800))
        wheel.turn(VIEWER, 300, 800, 0, -5)
        wheel.turn(ANOTHER, 400, 700, 0, -1)
        check(wheel.swipe() == Swipe(400, 700, 400, 700 - STEP))
        wheel.turn(VIEWER, 300, 800, 0, -5)
        wheel.removeOwner(ANOTHER)
        wheel.removeOwner(VIEWER)
        check(wheel.swipe() == null)
    },
    "every swipe is long enough and leaves the edges to Android" to { wheel ->
        for ((width, height) in listOf(WIDTH to HEIGHT, HEIGHT to WIDTH, 1440 to 3200, 7 to 7, 1 to 1, 65535 to 65535)) {
            for (x in listOf(0, width / 2, width - 1)) for (y in listOf(0, height / 2, height - 1)) {
                for (steps in listOf(-64, -3, -1, 1, 3, 64)) for (isHorizontal in listOf(false, true)) {
                    wheel.turn(VIEWER, x, y, if (isHorizontal) steps else 0, if (isHorizontal) 0 else steps)
                    val swipe = wheel.next(width, height) ?: continue
                    check(swipe.fromX in 0 until width && swipe.toX in 0 until width) { "$width x $height: $swipe" }
                    check(swipe.fromY in 0 until height && swipe.toY in 0 until height) { "$width x $height: $swipe" }
                    val way = if (isHorizontal) swipe.toX - swipe.fromX else swipe.toY - swipe.fromY
                    check(way != 0 && way > 0 == steps > 0) { "$width x $height, $steps steps: $swipe" }
                    if (width >= WIDTH && height >= WIDTH) {
                        val size = if (isHorizontal) width else height
                        check(abs(way) >= minOf(width, height) / 6) { "$width x $height, $steps steps: $swipe" }
                        val ends = if (isHorizontal) listOf(swipe.fromX, swipe.toX) else listOf(swipe.fromY, swipe.toY)
                        check(ends.all { it in size / 16 until size - size / 16 }) { "$width x $height: $swipe" }
                    }
                }
            }
        }
    },
)

fun main() {
    for ((name, case) in cases) {
        try {
            case(WheelSwipes())
        } catch (error: Throwable) {
            throw AssertionError(name, error)
        }
    }
    println("ANDROID_WHEEL_SWIPES_TEST=pass cases=${cases.size}")
}
