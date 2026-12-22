package com.carriez.flutter_hbb

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Process
import android.os.UserManager
import android.util.Log
import ffi.FFI
import java.io.File
import java.security.SecureRandom
import kotlin.concurrent.thread

/**
 * After a restart Android keeps the data of the apps closed until somebody enters the PIN. The owner
 * may be far away, so the phone can already be controlled then (R-D7a).
 *
 * For that, one value lies where the PIN does not protect it: the one with which this phone checks its
 * password. A key of the Android key store wraps it, so it is of use only on this phone. The settings,
 * the passwords for other computers and everything else stay closed. A process that starts before the
 * PIN knows none of them and only lets itself be controlled. It ends with the first unlocking, and the
 * complete app starts in its place.
 *
 * A former password must never be valid again, also if the power fails at any moment. So the value goes
 * before a new password is stored, and with Stop, and the file is synchronized each time.
 */
internal object BeforeUnlock {
    private const val TAG = "BeforeUnlock"
    private const val FILE = "before_unlock"
    private const val STORAGE_KEY_BYTES = 32

    /** Whether this process started before the first unlocking. */
    @Volatile
    var isActive = false
        private set

    private var passwordChanges = 0

    fun isNow(context: Context): Boolean =
        !context.getSystemService(UserManager::class.java).isUserUnlocked

    /** Whether the phone shall be reachable now. */
    fun isPrepared(context: Context): Boolean = entry(context).exists

    /** Whether the service was started and not stopped since. A value without its key does not count. */
    @Synchronized
    fun hasValue(context: Context): Boolean = entry(context).load().let {
        it.value?.fill(0)
        it.value != null || !it.isKnown
    }

    /** When that was decided last. */
    fun changedAt(context: Context): Long = entry(context).changedAt

    fun start(application: Application) {
        isActive = true
        val end = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = endProcess()
        }
        application.registerReceiver(end, IntentFilter(Intent.ACTION_USER_UNLOCKED))
        if (!isNow(application)) {
            endProcess()
        }
        // Rust gets an empty directory and a key that nobody stores.
        deleteDirectory(application)
        val key = ByteArray(STORAGE_KEY_BYTES).also { SecureRandom().nextBytes(it) }
        val stored = entry(application).load()
        if (stored.isKnown) {
            ServiceKeeper.keyStoreWorks(application)
        } else {
            ServiceKeeper.keyStoreFails(application) { entry(application).load().isKnown }
        }
        val value = stored.value ?: ByteArray(0)
        if (!FFI.setMobileAtRestStorageKey(key) || !FFI.onAppStart(unprotected(application)) ||
            !FFI.startBeforeUnlock(value)
        ) {
            Log.e(TAG, "This phone cannot be controlled before it is unlocked")
        }
        value.fill(0)
    }

    /** What a process before the first unlocking has written is of no use afterwards. */
    fun deleteDirectory(context: Context) {
        if (!unprotected(context).getDir("flutter", Context.MODE_PRIVATE).deleteRecursively()) {
            Log.w(TAG, "Could not delete the directory of the time before the first unlocking")
        }
    }

    // The services and the broadcast after the start of the phone bring the app back at once.
    private fun endProcess() {
        Log.i(TAG, "The phone is unlocked. The complete app takes over")
        Process.killProcess(Process.myPid())
    }

    /** A person has stopped the service. That holds until a person starts it again. */
    @Synchronized
    fun serviceStopped(context: Context) {
        entry(context).revoke()
        entry(context).noteStop()
    }

    fun wasStopped(context: Context): Boolean = entry(context).isStopped

    @Synchronized
    fun serviceRuns(context: Context) {
        if (wasStopped(context)) {
            entry(context).noteStart()
        }
        update(context)
    }

    /**
     * A new password is about to be stored. Returns whether the value of the present one is gone. Call
     * [passwordChanged] afterwards in any case.
     */
    @Synchronized
    fun passwordChanges(context: Context): Boolean {
        passwordChanges += 1
        return entry(context).revoke()
    }

    @Synchronized
    fun passwordChanged(context: Context) {
        passwordChanges -= 1
        update(context)
    }

    /** The service goes on running. If the key store failed when the password was changed, it may work now. */
    fun serviceStillRuns(context: Context) {
        if (!isActive) {
            thread(name = "before unlock") { update(context) }
        }
    }

    /** Makes the value match the password and the wish to be reachable. */
    @Synchronized
    fun update(context: Context) {
        if (passwordChanges > 0) {
            // The password that could be read now may be the former one in a moment.
            return
        }
        val value = if (ServiceKeeper.wasStarted(context)) FFI.passwordValue() else ByteArray(0)
        entry(context).match(value)
        value?.fill(0)
    }

    private fun entry(context: Context) = BeforeUnlockValue(File(unprotected(context).filesDir, FILE))

    /** The storage that Android opens before anybody has entered the PIN. */
    private fun unprotected(context: Context): Context =
        context.createDeviceProtectedStorageContext()
}
