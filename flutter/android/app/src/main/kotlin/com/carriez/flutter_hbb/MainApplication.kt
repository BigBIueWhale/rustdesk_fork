package com.carriez.flutter_hbb

import android.app.Application
import android.content.ClipboardManager
import android.os.Environment
import android.util.Log
import ffi.FFI

class MainApplication : Application() {
    companion object {
        private const val TAG = "MainApplication"
    }

    /** For viewers, and for a controlled phone whose service started at boot without an Activity. */
    internal val clipboard by lazy { RdClipboardManager(getSystemService(ClipboardManager::class.java)) }

    override fun onCreate() {
        super.onCreate()
        // LaunchActivity's own process needs neither the storage key nor the native library.
        if (Application.getProcessName() != applicationInfo.processName) {
            return
        }
        Log.d(TAG, "App start")
        val storageKey = MobileAtRestStorageKey.getOrCreate(applicationContext)
        if (storageKey == null || !FFI.setMobileAtRestStorageKey(storageKey)) {
            Log.e(TAG, "Mobile at-rest storage key was not installed; encrypted config reads fail closed")
        }
        if (!FFI.onAppStart(applicationContext)) {
            Log.e(TAG, "Android application context or app directory initialization failed")
        }
        FFI.setStorageDirectories(
            Environment.getExternalStorageDirectory().path,
            getExternalFilesDir(null)?.path.orEmpty(),
        )
        FFI.setClipboardManager(clipboard)
        ServiceEndNotice.check(this)
    }
}
