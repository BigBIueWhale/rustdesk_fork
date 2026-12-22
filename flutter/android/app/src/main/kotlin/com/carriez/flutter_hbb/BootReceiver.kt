package com.carriez.flutter_hbb

import android.Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/**
 * Starts the service after a restart of the phone and after an update of the app. For both, Android
 * allows it from the background, also without the exemption from battery saving.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Log.i("BootReceiver", "onReceive ${intent.action}")
        val starts = when (intent.action) {
            // The exemption is asked for when the service first starts, so a phone that has it is a
            // host. Such a phone comes back after a restart even if somebody had pressed Stop.
            Intent.ACTION_BOOT_COMPLETED ->
                ServiceKeeper.shouldRun(context) ||
                    isPermissionGranted(context, REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
            Intent.ACTION_MY_PACKAGE_REPLACED -> ServiceKeeper.shouldRun(context)
            else -> false
        }
        if (starts) {
            ServiceKeeper.start(context, ACT_ENSURE_CONTROLLED_SERVICE)
        }
    }
}
