package com.carriez.flutter_hbb

import java.nio.ByteBuffer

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

// Marks a clip that a peer put on this phone. The viewer never sends such a clip on.
private const val EXTRA_FROM_PEER = "com.carriez.flutter_hbb.FROM_PEER"
// The value of ClipDescription.EXTRA_IS_SENSITIVE, a name that exists only from Android 13 on.
// Password managers set it on older versions too.
private const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

/**
 * Reads and writes the phone's clipboard for Rust. It keeps no clip and decides nothing about the
 * session that may get one: `src/clipboard/viewer_clip.rs` does.
 */
class RdClipboardManager(private val clipboardManager: ClipboardManager) {
    private val logTag = "RdClipboardManager"

    /** The user has returned to the viewer ([isClient]), or sends this phone's clip to its peers. */
    fun syncClipboard(isClient: Boolean) {
        try {
            if (isClient) {
                offerToViewerSession()
            } else {
                clipboardManager.primaryClip?.let { serialize(it) }?.let { FFI.onClipboardUpdate(it) }
            }
        } catch (e: RuntimeException) {
            // The clipboard service failed, or another app's clip is malformed.
            Log.e(logTag, "Failed to read the clipboard", e)
        }
    }

    private fun offerToViewerSession() {
        val description = clipboardManager.primaryClipDescription ?: return
        if (!description.hasMimeType("text/*") || !maySendUnasked(description)) {
            return
        }
        // Android tells the user when an app reads a clip, so read only one that will be sent.
        val copiedAt = description.timestamp
        val session = FFI.admitViewerClip(copiedAt)
        if (session == 0L) {
            return
        }
        val clip = clipboardManager.primaryClip ?: return
        if (clip.description.timestamp != copiedAt) {
            // Another app has replaced the clip since. The next look finds the new one.
            return
        }
        serialize(clip)?.let { FFI.onViewerClip(session, copiedAt, it) }
    }

    /**
     * A clip that its app marks as sensitive, such as a password, leaves the phone only when the
     * user asks for it with "Send clipboard keystrokes".
     */
    private fun maySendUnasked(description: ClipDescription): Boolean {
        val extras = description.extras ?: return true
        return !extras.getBoolean(EXTRA_FROM_PEER) && !extras.getBoolean(EXTRA_IS_SENSITIVE)
    }

    private fun serialize(clip: ClipData): ByteBuffer? {
        if (clip.itemCount == 0) {
            return null
        }
        // Only the first item is handled for now.
        val item = clip.getItemAt(0)
        val clips = MultiClipboards.newBuilder()
        item.text?.let { clips.addClipboards(part(ClipboardFormat.Text, it.toString())) }
        item.htmlText?.let { clips.addClipboards(part(ClipboardFormat.Html, it)) }
        if (clips.clipboardsCount == 0) {
            return null
        }
        val bytes = clips.build().toByteArray()
        return ByteBuffer.allocateDirect(bytes.size).apply { put(bytes) }
    }

    private fun part(format: ClipboardFormat, value: String): Clipboard =
        Clipboard.newBuilder().setFormat(format).setContent(ByteString.copyFromUtf8(value)).build()

    /** When the clip that this app can see now was copied, or 0 if it can see none. */
    @Keep
    fun rustClipTime(): Long = clipboardManager.primaryClipDescription?.timestamp ?: 0L

    /** Rust has bounded the size and turns an exception into an error, which the user hears about. */
    @Keep
    fun rustSetPeerClip(text: String, html: String?) {
        val mimeTypes = if (html == null) {
            arrayOf(ClipDescription.MIMETYPE_TEXT_PLAIN)
        } else {
            arrayOf(ClipDescription.MIMETYPE_TEXT_PLAIN, ClipDescription.MIMETYPE_TEXT_HTML)
        }
        val description = ClipDescription("clipboard", mimeTypes)
        description.extras = PersistableBundle().apply { putBoolean(EXTRA_FROM_PEER, true) }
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
