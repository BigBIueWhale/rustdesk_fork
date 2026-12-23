// ffi.kt

package ffi

import android.content.Context
import android.hardware.HardwareBuffer
import java.nio.ByteBuffer

import com.carriez.flutter_hbb.RdClipboardManager

object FFI {
    init {
        System.loadLibrary("rustdesk")
    }

    external fun init(service: Context, applicationContext: Context): Boolean
    external fun releaseService(service: Context): Boolean
    external fun setMobileAtRestStorageKey(key: ByteArray): Boolean
    external fun onAppStart(ctx: Context): Boolean
    external fun startBeforeUnlock(value: ByteArray): Boolean
    external fun passwordValue(): ByteArray?
    external fun setSharedStorageDirectory(path: String)
    external fun setClipboardManager(clipboardManager: RdClipboardManager)
    external fun startServer(service: Context): Long
    external fun activateServer(service: Context, generation: Long): Boolean
    external fun isServerGenerationActive(service: Context, generation: Long): Boolean
    external fun deactivateServer(service: Context, generation: Long): Boolean
    external fun retireServerGeneration(service: Context, generation: Long): Boolean
    external fun beginClientSessionOwner(): Long
    external fun registerClientSessionOwner(generation: Long, sessionId: String): Boolean
    external fun resumeClientSessionOwner(generation: Long, sessionId: String): Long
    external fun retireClientSessions(generation: Long, sessionId: String): Int
    external fun onVideoFrameUpdate(generation: Long, buf: ByteBuffer)
    external fun onHardwarePicture(generation: Long, buffer: HardwareBuffer): Boolean
    external fun translateLocale(localeName: String, input: String): String
    external fun updateScreenInfo(generation: Long, width: Int, height: Int, scale: Int): Boolean
    external fun setVideoFrameRawEnable(generation: Long, value: Boolean): Boolean
    external fun setCaptureTrouble(generation: Long, trouble: Int): Boolean
    external fun setAudioCoordinator(coordinator: Any): Boolean
    external fun admitViewerClip(copiedAt: Long, peerClip: Long, returned: Boolean): Boolean
    external fun onViewerClip(copiedAt: Long, clips: ByteBuffer?)
    external fun admitPhoneClip(copiedAt: Long, peerClip: Long): Boolean
    external fun onPhoneClip(copiedAt: Long, clips: ByteBuffer?)
}
