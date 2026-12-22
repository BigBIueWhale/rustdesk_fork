package com.carriez.flutter_hbb

import android.app.ActivityManager
import android.app.AlarmManager
import android.app.ApplicationExitInfo
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.os.Process
import android.os.SystemClock
import android.util.Log

/**
 * Brings the service back when it ended without Stop: after a crash, a kill for memory or an update of
 * the app. Nobody has to be at the phone (R-S0a).
 *
 * Android itself starts a crashed service again after some seconds, but after a second crash within two
 * minutes only after half an hour or more, and some phones never do. So one alarm asks for the service
 * a moment after each such end, and another one all the time while it should run. From Android 12 on, an
 * app in the background may start such a service only if it is exempt from battery saving. Otherwise a
 * notice asks a person to open the app.
 */
internal object ServiceKeeper {
    private const val TAG = "ServiceKeeper"
    private const val PREFERENCES = "service_keeper"
    private const val KEY_PID = "pid"
    private const val KEY_UPDATE_TIME = "update_time"
    private const val NOTIFY_ID = 2
    private const val INTERVAL_MILLIS = 10 * 60_000L

    /** Android counts crashes for two minutes. An end during that time is the one that it punishes. */
    private const val SECOND_START_MILLIS = 2 * 60_000L
    private const val REPEATING_ALARM = 0
    private const val SECOND_START_ALARM = 1

    /** Android ends the app at the start of an update and stamps the new version moments later. */
    private const val UPDATE_MILLIS = 60_000L

    /** Whether the service was started and nobody has stopped it since. */
    fun shouldRun(context: Context): Boolean = preferences(context).getInt(KEY_PID, 0) != 0

    fun serviceRuns(context: Context) {
        preferences(context).edit()
            .putInt(KEY_PID, Process.myPid())
            .putLong(KEY_UPDATE_TIME, updateTime(context))
            .apply()
        // Repeating, so that it goes on when the app crashes before it could set the next one.
        context.getSystemService(AlarmManager::class.java).setInexactRepeating(
            AlarmManager.ELAPSED_REALTIME_WAKEUP,
            SystemClock.elapsedRealtime() + INTERVAL_MILLIS,
            INTERVAL_MILLIS,
            alarm(context, REPEATING_ALARM),
        )
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
    }

    /** A person has stopped the service. */
    fun serviceStopped(context: Context) {
        preferences(context).edit().clear().apply()
        val alarms = context.getSystemService(AlarmManager::class.java)
        alarms.cancel(alarm(context, REPEATING_ALARM))
        alarms.cancel(alarm(context, SECOND_START_ALARM))
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
    }

    /** The process has just started, for whatever reason. */
    fun processStarted(context: Context) {
        try {
            val preferences = preferences(context)
            val pid = preferences.getInt(KEY_PID, 0)
            if (pid == 0) {
                return
            }
            if (endedByPerson(context, pid, preferences.getLong(KEY_UPDATE_TIME, 0L))) {
                serviceStopped(context)
            } else {
                context.getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(
                    AlarmManager.ELAPSED_REALTIME_WAKEUP,
                    SystemClock.elapsedRealtime() + SECOND_START_MILLIS,
                    alarm(context, SECOND_START_ALARM),
                )
                start(context)
            }
        } catch (e: RuntimeException) {
            // The app itself must start in any case.
            Log.e(TAG, "Could not check how the service ended", e)
        }
    }

    fun start(context: Context, action: String = ACT_KEEP_SERVICE) {
        try {
            context.startForegroundService(intent(context, action))
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Android does not let the service start from the background", e)
            startRefused(context)
        }
    }

    // The service created the notification channel when it ran for the first time.
    fun startRefused(context: Context) = showNotice(
        context,
        NOTIFY_ID,
        translate(
            "Nobody can connect to this device: Android does not let RustDesk start by itself. Open RustDesk, " +
                "and allow it to run without battery saving."
        ),
    )

    /**
     * Whether a person ended process [pid], for example in Android's list of active apps. Android
     * keeps few records for all processes of the app together, and other apps can fill them by
     * crashing the process of [LaunchActivity]. Without a record the end counts as unexpected.
     *
     * Before Android 14 the record of an update looks as if a person had ended the process. If the
     * app was updated since [updateBefore], only an end well before the update counts as such.
     */
    private fun endedByPerson(context: Context, pid: Int, updateBefore: Long): Boolean {
        val record = context.getSystemService(ActivityManager::class.java)
            .getHistoricalProcessExitReasons(null, pid, 0)
            .firstOrNull { it.processName == context.applicationInfo.processName }
            ?: return false
        val update = updateTime(context)
        if (update != updateBefore && record.timestamp > update - UPDATE_MILLIS) {
            return false
        }
        return record.reason == ApplicationExitInfo.REASON_USER_REQUESTED ||
            record.reason == ApplicationExitInfo.REASON_USER_STOPPED
    }

    private fun intent(context: Context, action: String) =
        Intent(context, MainService::class.java).setAction(action)

    private fun alarm(context: Context, request: Int): PendingIntent = PendingIntent.getForegroundService(
        context,
        request,
        intent(context, ACT_KEEP_SERVICE),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    private fun preferences(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    private fun updateTime(context: Context): Long =
        context.packageManager.getPackageInfo(context.packageName, 0).lastUpdateTime
}
