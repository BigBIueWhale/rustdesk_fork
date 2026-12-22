package com.carriez.flutter_hbb

import android.Manifest.permission.*
import android.annotation.SuppressLint
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioRecord
import android.media.AudioRecord.READ_BLOCKING
import android.media.MediaCodecList
import android.media.MediaFormat
import android.net.Uri
import android.os.Environment
import android.os.PowerManager
import android.provider.Settings
import android.provider.Settings.*
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat.getSystemService
import ffi.FFI
import java.nio.ByteBuffer
import java.util.*


// intent action, extra
const val ACT_REQUEST_MEDIA_PROJECTION = "REQUEST_MEDIA_PROJECTION"
const val ACT_INIT_MEDIA_PROJECTION_AND_SERVICE = "INIT_MEDIA_PROJECTION_AND_SERVICE"
const val ACT_ENSURE_CONTROLLED_SERVICE = "ENSURE_CONTROLLED_SERVICE"
const val EXT_INIT_FROM_BOOT = "EXT_INIT_FROM_BOOT"
const val EXT_FOR_RUNNING_SERVICE = "FOR_RUNNING_SERVICE"
const val EXT_MEDIA_PROJECTION_RES_INTENT = "MEDIA_PROJECTION_RES_INTENT"

// Activity requestCode
const val REQ_PERMISSION = 102
const val REQ_SAVE_RECORDING = 103
const val REQ_SAVE_ALL_RECORDINGS = 104
const val REQ_REQUEST_MEDIA_PROJECTION = 201

// Flutter channel
const val START_ACTION = "start_action"
// R-G7 (§19): get/set_start_on_boot_opt channel keys removed with the "Start on boot" toggle.
const val GET_VALUE = "get_value"

const val KEY_IS_SUPPORT_VOICE_CALL = "KEY_IS_SUPPORT_VOICE_CALL"

// Activity preference
const val KEY_MICROPHONE_REFUSED = "microphone_refused"

// Activity state
const val KEY_RECORDING_TO_COPY = "recording_to_copy"

@SuppressLint("ConstantLocale")
val LOCAL_NAME = Locale.getDefault().toString()
val SCREEN_INFO = Info(0, 0, 1, 200)

data class Info(
    var width: Int, var height: Int, var scale: Int, var dpi: Int
)

/** Whether the person has granted [permission], one of the four that this app asks for. */
internal fun isPermissionGranted(context: Context, permission: String): Boolean =
    when (permission) {
        RECORD_AUDIO, POST_NOTIFICATIONS ->
            context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
        MANAGE_EXTERNAL_STORAGE -> Environment.isExternalStorageManager()
        REQUEST_IGNORE_BATTERY_OPTIMIZATIONS ->
            context.getSystemService(PowerManager::class.java)
                .isIgnoringBatteryOptimizations(context.packageName)
        else -> false
    }

/**
 * The Intent of every start of [MainActivity], which is not exported. It is not a member of that
 * class, because [LaunchActivity] would then initialize the Flutter embedding in its own process.
 */
internal fun mainActivityIntent(context: Context, link: String? = null): Intent =
    Intent(context, MainActivity::class.java).apply {
        action = if (link == null) Intent.ACTION_MAIN else Intent.ACTION_VIEW
        data = link?.let(Uri::parse)
        flags = Intent.FLAG_ACTIVITY_NEW_TASK
    }

/** Tells a person at the phone something. A tap opens the app. */
internal fun showNotice(context: Context, id: Int, text: String) {
    val openApp = PendingIntent.getActivity(
        context,
        0,
        mainActivityIntent(context),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    val notification = NotificationCompat.Builder(context, NOTIFY_CHANNEL_ID)
        .setSmallIcon(R.mipmap.ic_stat_logo)
        .setContentTitle(DEFAULT_NOTIFY_TITLE)
        .setContentText(text)
        .setStyle(NotificationCompat.BigTextStyle().bigText(text))
        .setAutoCancel(true)
        .setOnlyAlertOnce(true)
        .setContentIntent(openApp)
        .build()
    context.getSystemService(NotificationManager::class.java).notify(id, notification)
}

fun startAction(context: Context, action: String) {
    try {
        context.startActivity(Intent(action).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            // don't pass package name when launch ACTION_ACCESSIBILITY_SETTINGS
            if (ACTION_ACCESSIBILITY_SETTINGS != action) {
                data = Uri.parse("package:" + context.packageName)
            }
        })
    } catch (e: Exception) {
        e.printStackTrace()
    }
}

class AudioReader(val bufSize: Int, private val maxFrames: Int) {
    private var currentPos = 0
    private val bufferPool: Array<ByteBuffer>

    init {
        if (maxFrames < 0 || maxFrames > 32) {
            throw Exception("Out of bounds")
        }
        if (bufSize <= 0) {
            throw Exception("Wrong bufSize")
        }
        bufferPool = Array(maxFrames) {
            ByteBuffer.allocateDirect(bufSize)
        }
    }

    private fun next() {
        currentPos++
        if (currentPos >= maxFrames) {
            currentPos = 0
        }
    }

    fun readSync(audioRecord: AudioRecord): ByteBuffer? {
        val buffer = bufferPool[currentPos]
        val res = audioRecord.read(buffer, bufSize, READ_BLOCKING)
        return if (res > 0) {
            next()
            buffer
        } else {
            null
        }
    }
}

 fun translate(input: String): String {
    Log.d("common", "translate:$LOCAL_NAME")
    return FFI.translateLocale(LOCAL_NAME, input)
}
