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

private const val MIME_TYPE = "video/webm"

/**
 * The recordings in the app's own directory, where Rust writes them (`video_save_directory`). No
 * other app can read them there, so a person gets at one by saving a copy.
 */
internal object Recordings {
    private const val TAG = "Recordings"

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

    /** Asks a person for a folder for copies of all recordings. */
    fun chooseFolder(): Intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)

    /** Saves every finished recording that the folder [tree] does not hold yet, see [copyAllRecordings]. */
    fun copyAll(context: Context, tree: Uri): String {
        val text = copyAllRecordings(
            files(context).map { it.name },
            { name -> finished(context, name)?.let { FinishedRecording(it.length(), it::inputStream) } },
            DocumentFolder(context.contentResolver, tree),
        )
        Log.i(TAG, text)
        return text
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

private class DocumentFolder(
    private val resolver: ContentResolver,
    private val tree: Uri,
) : CopyFolder {
    override fun sizes(): Map<String, Long> {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(
            tree, DocumentsContract.getTreeDocumentId(tree))
        val columns = arrayOf(Document.COLUMN_DISPLAY_NAME, Document.COLUMN_SIZE)
        val cursor = resolver.query(children, columns, null, null, null)
            ?: throw FileNotFoundException("the folder does not answer")
        val sizes = mutableMapOf<String, Long>()
        cursor.use {
            while (it.moveToNext()) {
                val name = it.valueOf(Document.COLUMN_DISPLAY_NAME, Cursor::getString)
                val size = it.valueOf(Document.COLUMN_SIZE, Cursor::getLong)
                if (name != null && size != null) {
                    sizes[name] = size
                }
            }
        }
        return sizes
    }

    override fun create(name: String): CopyTarget {
        val folder = DocumentsContract.buildDocumentUriUsingTree(
            tree, DocumentsContract.getTreeDocumentId(tree))
        val document = DocumentsContract.createDocument(resolver, folder, MIME_TYPE, name)
            ?: throw IOException("the folder takes no new file")
        return DocumentTarget(resolver, document, isNew = true)
    }
}

/** The value in [column], or null without one. A place can answer with other columns than it was asked for. */
private fun <T : Any> Cursor.valueOf(column: String, read: (Cursor, Int) -> T?): T? {
    val index = getColumnIndex(column)
    return if (index < 0 || isNull(index)) null else read(this, index)
}

private class DocumentTarget(
    private val resolver: ContentResolver,
    private var document: Uri,
    private val isNew: Boolean = false,
) : CopyTarget {
    private var ownName: String? = null
    private var written: Long? = null

    // A file that this app has just made is empty, even if its place does not say so.
    override fun sizeBefore(): Long? = if (isNew) 0L else query(Document.COLUMN_SIZE, Cursor::getLong)

    override fun markUnfinished() {
        val flags = query(Document.COLUMN_FLAGS, Cursor::getInt) ?: 0
        val name = displayName()
        if ((flags and Document.FLAG_SUPPORTS_RENAME) != 0 && name != null) {
            // Known before the attempt, because a place can rename the file and still report a failure.
            ownName = name
            rename("$name.part")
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
        val name = ownName ?: return
        // Android would turn "name" into "name (1)" if the file was called that already.
        if (displayName() != name) {
            rename(name)
        }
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

    private fun displayName(): String? = query(Document.COLUMN_DISPLAY_NAME, Cursor::getString)

    private fun <T : Any> query(column: String, read: (Cursor, Int) -> T?): T? {
        val cursor = resolver.query(document, arrayOf(column), null, null, null)
            ?: throw FileNotFoundException("the place of the copy does not answer")
        return cursor.use {
            if (!it.moveToFirst()) {
                throw FileNotFoundException("the target of the copy is gone")
            }
            it.valueOf(column, read)
        }
    }
}
