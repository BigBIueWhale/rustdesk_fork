package com.carriez.flutter_hbb

import android.app.Application
import android.os.Build
import android.util.Log
import ffi.FFI

class MainApplication : Application() {
    companion object {
        private const val TAG = "MainApplication"
    }

    override fun onCreate() {
        super.onCreate()
        // LaunchActivity's own process needs neither the storage key nor the native library.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            Application.getProcessName() != applicationInfo.processName
        ) {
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
    }
}
