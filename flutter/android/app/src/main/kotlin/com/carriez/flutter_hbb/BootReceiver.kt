package com.carriez.flutter_hbb

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/**
 * Starts the service after a restart of the phone, already before somebody unlocks it, and after an
 * update of the app. Android allows that from the background, also without the exemption from battery
 * saving.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Log.i("BootReceiver", "onReceive ${intent.action}")
        val ours = intent.action == Intent.ACTION_LOCKED_BOOT_COMPLETED ||
            intent.action == Intent.ACTION_BOOT_COMPLETED ||
            intent.action == Intent.ACTION_MY_PACKAGE_REPLACED
        if (ours && ServiceKeeper.shouldRun(context)) {
            ServiceKeeper.start(context)
        }
    }
}
