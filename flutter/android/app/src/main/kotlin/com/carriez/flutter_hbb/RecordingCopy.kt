package com.carriez.flutter_hbb

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/**
 * The file that a person chose for the copy of a recording: a new empty one, or one of their own that
 * they agreed to replace. A step that fails throws.
 */
internal interface CopyTarget {
    /** The size of the file before the copy, or null if its place does not tell. */
    fun sizeBefore(): Long?

    /** Gives the file a name that shows that it is not whole yet, if its place allows that. */
    fun markUnfinished()

    /** Empties the file. Closing the stream makes sure that the data has left this app. */
    fun open(): OutputStream

    /** The size of the file after the stream was closed, or null if its place does not tell. */
    fun sizeWritten(): Long?

    /** Gives the file its own name again. */
    fun restoreName()
    fun delete()
}

/** What a person hears about a copy. Every text has to be true for each case that leads to it. */
internal enum class CopyOutcome(val text: String) {
    CANCELLED(""),
    WRITTEN("The copy is written. If you chose a cloud service, check there that the upload has finished."),
    FAILED("The copy was not saved."),
    DELETED("The copy was not saved. If it was to replace a file, that file is gone."),
    LEFTOVER("The copy was not saved. Check the file that you chose: it can be incomplete, or its name can end in \".part\"."),
}

/**
 * Copies [size] bytes, or leaves nothing behind that looks like a whole recording. A file with content
 * is the person's own: it is given up only once writing has begun, because then the content is gone.
 */
internal fun copyRecording(source: () -> InputStream, size: Long, target: CopyTarget): CopyOutcome {
    var before: Long? = null
    var emptied = false
    return try {
        before = target.sizeBefore()
        val copied = source().use { input ->
            target.markUnfinished()
            target.open().use { output ->
                emptied = true
                input.copyTo(output)
            }
        }
        val written = target.sizeWritten() ?: copied
        if (copied != size || written != size) {
            throw IOException("copied $copied and wrote $written of $size bytes")
        }
        target.restoreName()
        CopyOutcome.WRITTEN
    } catch (e: Exception) {
        try {
            giveUp(target, before, emptied)
        } catch (cleanup: Exception) {
            CopyOutcome.LEFTOVER
        }
    }
}

private fun giveUp(target: CopyTarget, before: Long?, emptied: Boolean): CopyOutcome {
    if (emptied || before == 0L) {
        target.delete()
        return if (before == 0L) CopyOutcome.FAILED else CopyOutcome.DELETED
    }
    target.restoreName()
    // Without a size this can be the person's file or an empty new one.
    return if (before == null) CopyOutcome.LEFTOVER else CopyOutcome.FAILED
}
