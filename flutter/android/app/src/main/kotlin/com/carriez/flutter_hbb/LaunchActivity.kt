package com.carriez.flutter_hbb

import android.app.Activity
import android.app.ActivityOptions
import android.content.Intent
import android.os.Bundle

/**
 * The only component that other apps can start (R-X6). It takes the link from their Intent, opens
 * [MainActivity] with an Intent of our own and ends without a window.
 *
 * Another app also controls the extras, the launch flags and the task of what it starts. Android
 * reads some extras in the receiving process, partly before [onCreate], and malformed ones end that
 * process. So this Activity has a process of its own, without the service and the native library.
 */
class LaunchActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val link = externalLink(intent.action, intent.dataString)
        // Android copies autofill extras from the received Intent, and without options also the
        // caller's transition, into the next start.
        intent = Intent()
        startActivity(mainActivityIntent(this, link), ActivityOptions.makeBasic().toBundle())
        finish()
    }
}
