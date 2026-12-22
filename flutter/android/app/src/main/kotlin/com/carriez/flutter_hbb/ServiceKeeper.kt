package com.carriez.flutter_hbb

import android.Manifest
import android.app.ActivityManager
import android.app.AlarmManager
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.os.Process
import android.os.SystemClock
import android.util.Log
import kotlin.concurrent.thread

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
    private const val KEY_STOPPED = "stopped_by_person"
    private const val NOTIFY_ID = 2
    private const val INTERVAL_MILLIS = 10 * 60_000L

    /** Android counts crashes for two minutes. An end during that time is the one that it punishes. */
    private const val SECOND_START_MILLIS = 2 * 60_000L
    private const val REPEATING_ALARM = 0
    private const val SECOND_START_ALARM = 1
    private const val ANY_PID = 0

    /** Not in the preferences above, which Android opens only after the first unlocking. */
    private const val NEW_STARTS = "new_starts"
    private const val KEY_COUNT = "count"
    private const val MOST_NEW_STARTS = 6
    private const val FIRST_NEW_START_MILLIS = 5_000L

    /**
     * Whether the service belongs on this phone: it ran before, and no person has stopped it since.
     * Older versions stored neither. There the exemption from battery saving shows it, which the page
     * asks for before the first start.
     */
    fun shouldRun(context: Context): Boolean {
        if (BeforeUnlock.isActive) {
            return BeforeUnlock.isPrepared(context)
        }
        return wasStarted(context) || !preferences(context).getBoolean(KEY_STOPPED, false) &&
            isPermissionGranted(context, Manifest.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
    }

    /** Whether the service has run, and no person has stopped it since. */
    fun wasStarted(context: Context): Boolean {
        val preferences = preferences(context)
        return !preferences.getBoolean(KEY_STOPPED, false) && preferences.contains(KEY_PID)
    }

    fun serviceRuns(context: Context) {
        if (!BeforeUnlock.isActive) {
            noteStart(context)
            BeforeUnlock.serviceRuns(context)
        }
        // Repeating, so that it goes on when the app crashes before it could set the next one.
        context.getSystemService(AlarmManager::class.java).setInexactRepeating(
            AlarmManager.ELAPSED_REALTIME_WAKEUP,
            SystemClock.elapsedRealtime() + INTERVAL_MILLIS,
            INTERVAL_MILLIS,
            alarm(context, REPEATING_ALARM),
        )
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
    }

    private fun noteStart(context: Context) =
        preferences(context).edit().putInt(KEY_PID, Process.myPid()).remove(KEY_STOPPED).apply()

    /** A person has stopped the service. That holds until a person starts it, also over a restart. */
    fun serviceStopped(context: Context) {
        // On the disk before anything else can end the process. The file of BeforeUnlock comes first: if
        // the power fails, it decides (see comesBack).
        BeforeUnlock.serviceStopped(context)
        if (!preferences(context).edit().putBoolean(KEY_STOPPED, true).remove(KEY_PID).commit()) {
            Log.e(TAG, "Could not store that a person has stopped the service")
        }
        val alarms = context.getSystemService(AlarmManager::class.java)
        alarms.cancel(alarm(context, REPEATING_ALARM))
        alarms.cancel(alarm(context, SECOND_START_ALARM))
        context.getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
    }

    /** The process has just started, for whatever reason. */
    fun processStarted(context: Context) {
        try {
            if (!comesBack(context)) {
                return
            }
            context.getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(
                AlarmManager.ELAPSED_REALTIME_WAKEUP,
                SystemClock.elapsedRealtime() + SECOND_START_MILLIS,
                alarm(context, SECOND_START_ALARM),
            )
            start(context)
        } catch (e: RuntimeException) {
            // The app itself must start in any case.
            Log.e(TAG, "Could not check how the service ended", e)
        }
    }

    /**
     * The key store of the phone fails, and without it nobody can connect. If the service belongs on this
     * phone, this ends the process, and an alarm starts the next one, after pauses of 5 seconds to 3 minutes.
     * After [MOST_NEW_STARTS] in a row it returns, so that a person can open the app in any case. From then on
     * this process looks from time to time whether the key store [works] again.
     */
    fun keyStoreFails(context: Context, works: () -> Boolean) {
        startAnew(context)
        thread(name = "key store", isDaemon = true) {
            do {
                Thread.sleep(INTERVAL_MILLIS)
            } while (!works())
            keyStoreWorks(context)
            startAnew(context)
        }
    }

    fun keyStoreWorks(context: Context) {
        if (newStarts(context).contains(KEY_COUNT)) {
            newStarts(context).edit().remove(KEY_COUNT).commit()
        }
    }

    private fun startAnew(context: Context) {
        val count = newStarts(context).getInt(KEY_COUNT, 0)
        try {
            if (count >= MOST_NEW_STARTS || !comesBack(context)) {
                return
            }
            newStarts(context).edit().putInt(KEY_COUNT, count + 1).commit()
            context.getSystemService(AlarmManager::class.java).setAndAllowWhileIdle(
                AlarmManager.ELAPSED_REALTIME_WAKEUP,
                SystemClock.elapsedRealtime() + (FIRST_NEW_START_MILLIS shl count),
                alarm(context, SECOND_START_ALARM),
            )
        } catch (e: RuntimeException) {
            Log.e(TAG, "Could not prepare the next start", e)
            return
        }
        Log.w(TAG, "The key store fails. The app starts anew")
        Process.killProcess(Process.myPid())
    }

    private fun newStarts(context: Context): SharedPreferences =
        context.createDeviceProtectedStorageContext().getSharedPreferences(NEW_STARTS, Context.MODE_PRIVATE)

    /** Whether the service was running when the last process or the phone ended. */
    private fun comesBack(context: Context): Boolean {
        // Whichever process was the last one, before or after the first unlocking, unless a person has
        // started the service since.
        val lastWasEnded = endedByPerson(context, ANY_PID, BeforeUnlock.changedAt(context))
        if (BeforeUnlock.isActive) {
            if (lastWasEnded) {
                BeforeUnlock.serviceStopped(context)
            }
            return shouldRun(context)
        }
        if (lastWasEnded || BeforeUnlock.wasStopped(context)) {
            // Also if the power failed before Android had stored it in the preferences.
            serviceStopped(context)
            return false
        }
        val pid = preferences(context).getInt(KEY_PID, 0)
        if (pid == 0) {
            if (!BeforeUnlock.hasValue(context)) {
                return false
            }
            Log.i(TAG, "The power failed right after a person had started the service")
            noteStart(context)
            return true
        }
        if (endedByPerson(context, pid)) {
            serviceStopped(context)
            return false
        }
        return true
    }

    fun start(context: Context) {
        try {
            context.startForegroundService(intent(context))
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
     * Whether a person stopped process [pid], or the last one for [ANY_PID], after [since] in Android's
     * list of active apps or in the settings.
     *
     * The reasons "user requested" and "user stopped" do not tell: Android also gives them when an app
     * is swiped away, cleaned up or updated, and when the phone changes its user. Only the text does.
     * From Android 14 on it begins with the kind of the end. Android 13 has the words of the first case
     * alone, and the older versions have no such list. Whatever is unknown means that the service comes
     * back: after a stop in the settings nothing starts the app before a person opens it.
     */
    private fun endedByPerson(context: Context, pid: Int, since: Long = 0): Boolean {
        val text = context.getSystemService(ActivityManager::class.java)
            .getHistoricalProcessExitReasons(null, pid, 0)
            .firstOrNull { it.processName == context.applicationInfo.processName }
            ?.takeIf { it.timestamp > since }
            ?.description
            ?: return false
        return listOf("[STOP APP]", "[FORCE STOP]", "by user request").any { it in text }
    }

    private fun intent(context: Context) =
        Intent(context, MainService::class.java).setAction(ACT_KEEP_SERVICE)

    /** Not for [BootReceiver]: Android drops the broadcasts to an app that has just crashed twice. */
    private fun alarm(context: Context, request: Int): PendingIntent = PendingIntent.getForegroundService(
        context,
        request,
        intent(context),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    private fun preferences(context: Context): SharedPreferences =
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
}
