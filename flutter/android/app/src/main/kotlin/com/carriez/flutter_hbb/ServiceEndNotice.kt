package com.carriez.flutter_hbb

import android.Manifest
import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.SharedPreferences
import android.os.Process
import android.provider.Settings
import android.util.Log
import androidx.core.app.NotificationCompat

/**
 * Tells a person at the phone that the service ended without Stop. Nothing starts it again (R-D7a),
 * so nobody can connect until a person does. The check runs at the next start of the process. With
 * input control enabled that is at once, because Android restarts the accessibility service.
 */
internal object ServiceEndNotice {
    private const val TAG = "ServiceEndNotice"
    private const val PREFERENCES = "service_end_notice"
    private const val KEY_PID = "pid"
    private const val KEY_BOOT_COUNT = "boot_count"
    private const val KEY_UPDATE_TIME = "update_time"
    private const val NOTIFY_ID = 2

    fun serviceRuns(context: Context) {
        preferences(context).edit()
            .putInt(KEY_PID, Process.myPid())
            .putInt(KEY_BOOT_COUNT, bootCount(context))
            .putLong(KEY_UPDATE_TIME, updateTime(context))
            .apply()
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
    }

    fun serviceStopped(context: Context) {
        preferences(context).edit().clear().apply()
    }

    fun check(context: Context) {
        try {
            val preferences = preferences(context)
            val pid = preferences.getInt(KEY_PID, 0)
            if (pid == 0) {
                return
            }
            val phoneRestarted = preferences.getInt(KEY_BOOT_COUNT, 0) != bootCount(context)
            // Before Android 14 the record of an update looks as if a person had ended the process.
            val appUpdated = preferences.getLong(KEY_UPDATE_TIME, 0L) != updateTime(context)
            preferences.edit().clear().apply()
            // BootReceiver starts the service again, but only with the battery exemption.
            val startsByItself = phoneRestarted && isPermissionGranted(
                context, Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            )
            if (!startsByItself && (appUpdated || !endedByPerson(context, pid))) {
                show(context)
            }
        } catch (e: RuntimeException) {
            // This runs while the process starts. It must not keep the app from starting.
            Log.e(TAG, "Could not check how the service ended", e)
        }
    }

    /**
     * Whether a person ended process [pid], for example in Android's list of active apps. Android
     * keeps few records for all processes of the app together, and other apps can fill them by
     * crashing the process of [LaunchActivity]. Without a record the end counts as unexpected.
     */
    private fun endedByPerson(context: Context, pid: Int): Boolean {
        val record = context.getSystemService(ActivityManager::class.java)
            .getHistoricalProcessExitReasons(null, pid, 0)
            .firstOrNull { it.processName == context.applicationInfo.processName }
            ?: return false
        return record.reason == ApplicationExitInfo.REASON_USER_REQUESTED ||
            record.reason == ApplicationExitInfo.REASON_USER_STOPPED
    }

    private fun show(context: Context) {
        val text = translate("The service ended unexpectedly. Open RustDesk to start it again.")
        val openApp = PendingIntent.getActivity(
            context,
            0,
            mainActivityIntent(context),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        // The service created the channel before it could end.
        val notification = NotificationCompat.Builder(context, NOTIFY_CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_stat_logo)
            .setContentTitle(DEFAULT_NOTIFY_TITLE)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .setContentIntent(openApp)
            .build()
        context.getSystemService(NotificationManager::class.java).notify(NOTIFY_ID, notification)
    }

    private fun preferences(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    private fun bootCount(context: Context): Int =
        Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, 0)

    private fun updateTime(context: Context): Long =
        context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
}
