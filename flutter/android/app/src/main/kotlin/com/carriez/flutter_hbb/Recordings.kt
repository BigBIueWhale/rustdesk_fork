package com.carriez.flutter_hbb

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.util.Log
import java.io.File
import java.io.FileDescriptor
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

    /** Without a finished recording [name] this only clears away the empty file that Android made. */
    fun copy(context: Context, name: String?, target: Uri): CopyOutcome {
        val recording = name?.let { finished(context, it) }
        val outcome = copyRecording(
            { recording?.inputStream() ?: throw FileNotFoundException("the recording is gone") },
            recording?.length() ?: 0L,
            DocumentTarget(context.contentResolver, target),
        )
        Log.i(TAG, "Copy of a recording: $outcome")
        return outcome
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
    private var ownName: String? = null
    private var written: Long? = null

    override fun sizeBefore(): Long? = query(Document.COLUMN_SIZE) { if (it.isNull(0)) null else it.getLong(0) }

    override fun markUnfinished() {
        val flags = query(Document.COLUMN_FLAGS) { it.getInt(0) }
        if ((flags and Document.FLAG_SUPPORTS_RENAME) != 0) {
            val name = query(Document.COLUMN_DISPLAY_NAME) { it.getString(0) }
            rename("$name.part")
            ownName = name
        }
    }

    override fun open(): OutputStream {
        // "w" alone would keep what an older, longer file has behind the end of the copy.
        val descriptor = resolver.openFileDescriptor(document, "wt")
            ?: throw FileNotFoundException("the target of the copy cannot be opened")
        return object : ParcelFileDescriptor.AutoCloseOutputStream(descriptor) {
            override fun close() {
                try {
                    finish(descriptor.fileDescriptor)
                } finally {
                    super.close()
                }
            }
        }
    }

    /** Only a regular file has a size and can be synchronized. A cloud service can hand out a pipe. */
    private fun finish(file: FileDescriptor) {
        try {
            val stat = Os.fstat(file)
            if (OsConstants.S_ISREG(stat.st_mode)) {
                Os.fsync(file)
                written = stat.st_size
            }
        } catch (e: ErrnoException) {
            throw IOException(e)
        }
    }

    override fun sizeWritten(): Long? = written

    override fun restoreName() {
        ownName?.let { rename(it) }
        ownName = null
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

    private fun <T> query(column: String, read: (Cursor) -> T): T {
        val cursor = resolver.query(document, arrayOf(column), null, null, null)
            ?: throw FileNotFoundException("the place of the copy does not answer")
        return cursor.use {
            if (!it.moveToFirst()) {
                throw FileNotFoundException("the target of the copy is gone")
            }
            read(it)
        }
    }
}
