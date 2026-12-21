package com.carriez.flutter_hbb

import android.app.Activity
import android.os.Bundle

/**
 * The only component that other apps can start (R-X6). It takes the link from their Intent, opens
 * [MainActivity] with an Intent of our own and ends without a window.
 *
 * Another app also controls the extras, the launch flags and the task of what it starts. Flutter
 * reads engine settings from the extras, and an Activity started for a result joins the caller's
 * task whatever its launch mode is. So [MainActivity], which owns the engine and the sessions, is
 * not exported.
 */
class LaunchActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        startActivity(MainActivity.startIntent(this, externalLink(intent.action, intent.dataString)))
        finish()
    }
}
