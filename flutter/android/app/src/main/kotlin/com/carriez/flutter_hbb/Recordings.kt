package com.carriez.flutter_hbb

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.io.OutputStream

/**
 * The recordings in the app's own directory, where Rust writes them (`video_save_directory`). No
 * other app can read them there, so a person gets at one by saving a copy.
 */
internal object Recordings {
    private const val TAG = "Recordings"
    private const val MIME_TYPE = "video/webm"

    /** Newest first. `open` means that a recorder may still write to the file. */
    fun list(context: Context): List<Map<String, Any>> {
        val open = openFileNames()
        return files(context).sortedByDescending { it.lastModified() }.map {
            mapOf(
                "name" to it.name,
                "size" to it.length(),
                "time" to it.lastModified(),
                "open" to (open == null || it.name in open),
            )
        }
    }

    /** The recording [name], unless it is still written to. No recorder opens a closed one again. */
    fun finished(context: Context, name: String): File? {
        val open = openFileNames() ?: return null
        return files(context).firstOrNull { it.name == name && name !in open }
    }

    /** Asks a person where to save a copy of the recording [name]. */
    fun chooseTarget(name: String): Intent =
        Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(MIME_TYPE)
            .putExtra(Intent.EXTRA_TITLE, name)

    fun copy(context: Context, name: String, target: Uri): CopyOutcome {
        val recording = finished(context, name)
        if (recording == null) {
            return discard(context, target)
        }
        val outcome = copyRecording(
            recording::inputStream, recording.length(), DocumentTarget(context.contentResolver, target),
        )
        if (outcome != CopyOutcome.SAVED) {
            Log.e(TAG, "Could not save a copy of a recording: $outcome")
        }
        return outcome
    }

    /** Deletes the empty file that Android made for a copy that will not come. */
    fun discard(context: Context, target: Uri): CopyOutcome =
        try {
            DocumentTarget(context.contentResolver, target).delete()
            CopyOutcome.FAILED
        } catch (e: Exception) {
            Log.e(TAG, "Could not delete the file of an abandoned copy", e)
            CopyOutcome.LEFTOVER
        }

    private fun files(context: Context): List<File> {
        val own = context.getExternalFilesDir(null) ?: return emptyList()
        return File(own, "ScreenRecord").listFiles { file -> file.isFile }.orEmpty().toList()
    }

    /** The names of all files that this process has open. Names of recordings are unique. */
    private fun openFileNames(): Set<String>? =
        File("/proc/self/fd").listFiles()?.mapNotNull {
            try {
                File(Os.readlink(it.path)).name
            } catch (e: ErrnoException) {
                null // Closed since the list was made.
            }
        }?.toSet()
}

private class DocumentTarget(
    private val resolver: ContentResolver,
    private var document: Uri,
) : CopyTarget {
    private var finalName: String? = null

    override fun markUnfinished() {
        val columns = arrayOf(Document.COLUMN_DISPLAY_NAME, Document.COLUMN_FLAGS)
        val (name, flags) = resolver.query(document, columns, null, null, null)?.use {
            if (it.moveToFirst()) Pair(it.getString(0), it.getInt(1)) else null
        } ?: throw FileNotFoundException("the target of the copy is gone")
        if ((flags and Document.FLAG_SUPPORTS_RENAME) != 0) {
            rename("$name.part")
            finalName = name
        }
    }

    override fun open(): OutputStream {
        val descriptor = resolver.openFileDescriptor(document, "w")
            ?: throw FileNotFoundException("the target of the copy cannot be opened")
        return object : ParcelFileDescriptor.AutoCloseOutputStream(descriptor) {
            override fun close() {
                try {
                    if (descriptor.fileDescriptor.valid()) {
                        Os.fsync(descriptor.fileDescriptor)
                    }
                } catch (e: ErrnoException) {
                    // A provider without local files hands out a pipe, which cannot be synchronized.
                    if (e.errno != OsConstants.EINVAL) {
                        throw IOException(e)
                    }
                } finally {
                    super.close()
                }
            }
        }
    }

    override fun markFinished() {
        finalName?.let { rename(it) }
    }

    override fun delete() {
        if (!DocumentsContract.deleteDocument(resolver, document)) {
            throw IOException("the target of the copy cannot be deleted")
        }
    }

    private fun rename(name: String) {
        document = DocumentsContract.renameDocument(resolver, document, name)
            ?: throw IOException("the target of the copy cannot be renamed")
    }
}
