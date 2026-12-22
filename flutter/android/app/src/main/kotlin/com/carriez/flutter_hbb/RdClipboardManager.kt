package com.carriez.flutter_hbb

import java.nio.ByteBuffer

import android.app.KeyguardManager
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.util.Log
import android.widget.Toast
import androidx.annotation.Keep

import com.google.protobuf.ByteString

import hbb.MessageOuterClass.ClipboardFormat
import hbb.MessageOuterClass.Clipboard
import hbb.MessageOuterClass.MultiClipboards

import ffi.FFI

// Holds the number of a clip that a peer put on this phone, so that it does not go back to that peer.
private const val EXTRA_PEER_CLIP = "com.carriez.flutter_hbb.PEER_CLIP"
// The value of ClipDescription.EXTRA_IS_SENSITIVE, a name that exists only from Android 13 on.
// Password managers set it on older versions too. The mark travels with the clip.
private const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

/**
 * Reads and writes the phone's clipboard for Rust. It keeps no clip and does not decide who gets one:
 * `src/clipboard/viewer_clip.rs` does for the sessions of this phone's viewer, and `phone_clip.rs` for
 * the viewers that control this phone.
 */
class RdClipboardManager(private val context: Context) {
    private val logTag = "RdClipboardManager"
    private val clipboardManager = context.getSystemService(ClipboardManager::class.java)

    /** The user has returned to the viewer. */
    fun offerToViewerSession() = offerClip(returned = true)

    /** A viewer session has opened. The clip that is on the phone may be for it. */
    @Keep
    fun rustOfferClip() {
        Handler(Looper.getMainLooper()).post { offerClip(returned = false) }
    }

    private fun offerClip(returned: Boolean) = readClip(
        { copiedAt, peerClip -> FFI.admitViewerClip(copiedAt, peerClip, returned) },
        FFI::onViewerClip
    )

    /** A viewer that controls this phone asks for what was copied, whichever app is on the screen. */
    @Keep
    fun rustLookForPeers() {
        Handler(Looper.getMainLooper()).post {
            // Android shows a locked phone's clipboard to nobody.
            if (!context.getSystemService(KeyguardManager::class.java).isKeyguardLocked) {
                val look = { readClip(FFI::admitPhoneClip, FFI::onPhoneClip) }
                // Without the accessibility service only what is copied in this app can be seen.
                InputService.ctx?.momentOfFocus?.use(look) ?: look()
            }
        }
    }

    private fun readClip(isWanted: (Long, Long) -> Boolean, take: (Long, ByteBuffer?) -> Unit) {
        try {
            val description = clipboardManager.primaryClipDescription ?: return
            val peerClip = description.extras?.getLong(EXTRA_PEER_CLIP) ?: 0L
            // Android tells the user when an app reads a clip, so read only one that will be sent.
            if (!isWanted(description.timestamp, peerClip)) {
                return
            }
            val clip = clipboardManager.primaryClip ?: return
            take(clip.description.timestamp, serialize(clip))
        } catch (e: RuntimeException) {
            // The clipboard service failed, or another app's clip is malformed.
            Log.e(logTag, "Failed to read the clipboard", e)
        }
    }

    private fun serialize(clip: ClipData): ByteBuffer? {
        if (clip.itemCount == 0) {
            return null
        }
        // Only the first item is handled for now.
        val item = clip.getItemAt(0)
        val sensitive = clip.description.extras?.getBoolean(EXTRA_IS_SENSITIVE) ?: false
        val clips = MultiClipboards.newBuilder()
        item.text?.let {
            clips.addClipboards(part(ClipboardFormat.Text, it.toString(), sensitive))
        }
        item.htmlText?.let { clips.addClipboards(part(ClipboardFormat.Html, it, sensitive)) }
        if (clips.clipboardsCount == 0) {
            return null
        }
        val bytes = clips.build().toByteArray()
        return ByteBuffer.allocateDirect(bytes.size).apply { put(bytes) }
    }

    private fun part(format: ClipboardFormat, value: String, sensitive: Boolean): Clipboard =
        Clipboard.newBuilder()
            .setFormat(format)
            .setContent(ByteString.copyFromUtf8(value))
            .setSensitive(sensitive)
            .build()

    /** Rust turns an exception, for example for a clip that is too large, into an error. */
    @Keep
    fun rustSetPeerClip(text: String, html: String?, number: Long, sensitive: Boolean) {
        val mimeTypes = if (html == null) {
            arrayOf(ClipDescription.MIMETYPE_TEXT_PLAIN)
        } else {
            arrayOf(ClipDescription.MIMETYPE_TEXT_PLAIN, ClipDescription.MIMETYPE_TEXT_HTML)
        }
        val description = ClipDescription("clipboard", mimeTypes)
        description.extras = PersistableBundle().apply {
            putLong(EXTRA_PEER_CLIP, number)
            if (sensitive) {
                putBoolean(EXTRA_IS_SENSITIVE, true)
            }
        }
        val item = if (html == null) ClipData.Item(text) else ClipData.Item(text, html)
        clipboardManager.setPrimaryClip(ClipData(description, item))
    }

    @Keep
    fun rustShowNotice(context: Context, text: String) {
        Handler(Looper.getMainLooper()).post {
            Toast.makeText(context, translate(text), Toast.LENGTH_LONG).show()
        }
    }
}
