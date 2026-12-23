package com.carriez.flutter_hbb

import com.carriez.flutter_hbb.CaptureTrouble.*

private fun trouble(isWanted: Boolean = true, isScreenOn: Boolean = true, isActive: Boolean = true, isRefused: Boolean = false) =
    captureTrouble(isWanted, isScreenOn, isActive, isRefused)

private val cases = mapOf<String, () -> Unit>(
    "each trouble is told, and the first one that somebody has to solve" to {
        check(trouble() == NONE)
        check(trouble(isActive = false) == NOT_ALLOWED)
        check(trouble(isRefused = true) == REFUSED)
        for (isActive in listOf(true, false)) {
            check(trouble(isScreenOn = false, isActive = isActive, isRefused = isActive) == SCREEN_OFF)
            check(trouble(isWanted = false, isScreenOn = false, isActive = isActive) == NONE) { "nobody watches" }
        }
    },
    "Rust reads these numbers" to {
        check(CaptureTrouble.values().toList() == listOf(NONE, SCREEN_OFF, NOT_ALLOWED, REFUSED))
    },
    "three refusals in a row count, and one picture ends that" to {
        val answers = ScreenshotAnswers()
        for (round in 1..2) {
            for (refusal in 1..3) {
                check(!answers.isRefused) { "$round, $refusal" }
                answers.asks()
                answers.gets(isPicture = false)
            }
            check(answers.isRefused)
            answers.asks()
            check(answers.isRefused) { "it is only asked" }
            answers.gets(isPicture = true)
        }
        // Now and then one comes too soon.
        repeat(100) {
            answers.asks()
            answers.gets(isPicture = it % 3 == 0)
            check(!answers.isRefused)
        }
    },
    "no answer at all counts with the next request" to {
        val answers = ScreenshotAnswers()
        answers.asks()
        check(!answers.isRefused)
        answers.asks()
        check(answers.isRefused)
        answers.gets(isPicture = true)
        check(!answers.isRefused)
    },
)

fun main() {
    for ((name, case) in cases) {
        try {
            case()
        } catch (error: Throwable) {
            throw AssertionError(name, error)
        }
    }
    println("ANDROID_CAPTURE_TROUBLE_TEST=pass cases=${cases.size}")
}
