package com.carriez.flutter_hbb

import android.app.Application
import android.os.Environment
import android.os.Process
import android.util.Log
import androidx.annotation.Keep
import ffi.FFI

class MainApplication : Application() {
    companion object {
        private const val TAG = "MainApplication"
    }

    /** For viewers, and for a controlled phone whose service started at boot without an Activity. */
    internal val clipboard by lazy { RdClipboardManager(this) }

    override fun onCreate() {
        super.onCreate()
        // LaunchActivity's own process needs neither the storage key nor the native library.
        if (Application.getProcessName() != applicationInfo.processName) {
            return
        }
        Log.d(TAG, "App start")
        endAtOnceAfterCrash()
        if (BeforeUnlock.isNow(this)) {
            BeforeUnlock.start(this)
        } else {
            startComplete()
        }
        ServiceKeeper.processStarted(this)
        if (!BeforeUnlock.isActive) {
            // The last process may have ended in the middle of a change.
            BeforeUnlock.update(this)
        }
    }

    private fun startComplete() {
        BeforeUnlock.deleteDirectory(this)
        val storageKey = MobileAtRestStorageKey.getOrCreate(applicationContext)
        if (storageKey != null) {
            ServiceKeeper.keyStoreWorks(this)
        } else if (MobileAtRestStorageKey.exists(this)) {
            // Without the key nobody knows the password, and nobody can come in.
            ServiceKeeper.keyStoreFails(this) { MobileAtRestStorageKey.getOrCreate(this) != null }
        }
        if (storageKey == null || !FFI.setMobileAtRestStorageKey(storageKey)) {
            Log.e(TAG, "Mobile at-rest storage key was not installed; encrypted config reads fail closed")
        }
        if (!FFI.onAppStart(applicationContext)) {
            Log.e(TAG, "Android application context or app directory initialization failed")
        }
        FFI.setSharedStorageDirectory(Environment.getExternalStorageDirectory().path)
        FFI.setClipboardManager(clipboard)
    }

    @Keep
    fun rustPasswordChanges(): Boolean = BeforeUnlock.passwordChanges(this)

    @Keep
    fun rustPasswordChanged() = BeforeUnlock.passwordChanged(this)

    /**
     * After an uncaught exception Android first shows a dialog, and the app hangs until somebody
     * answers it or five minutes have passed. While others need this phone, the app ends at once, so
     * that it can start again. Otherwise the person who uses the app sees the dialog.
     */
    private fun endAtOnceAfterCrash() {
        val showDialog = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            try {
                Log.e(TAG, "Uncaught exception in thread ${thread.name}", error)
                if (!ServiceKeeper.shouldRun(this)) {
                    showDialog?.uncaughtException(thread, error)
                }
            } finally {
                Process.killProcess(Process.myPid())
            }
        }
    }
}
