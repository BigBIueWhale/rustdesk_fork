package com.carriez.flutter_hbb

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/** The file that a person chose for the copy of a recording. A step that fails throws. */
internal interface CopyTarget {
    /** Gives the file a name that shows that it is not whole yet, if its place allows that. */
    fun markUnfinished()

    /** Closing the stream makes sure that the data has reached the storage. */
    fun open(): OutputStream
    fun markFinished()
    fun delete()
}

internal enum class CopyOutcome {
    SAVED,
    FAILED,

    /** The copy failed, and the incomplete file could not be deleted either. */
    LEFTOVER,
}

/** Copies [size] bytes, or leaves nothing behind that looks like a whole recording. */
internal fun copyRecording(source: () -> InputStream, size: Long, target: CopyTarget): CopyOutcome =
    try {
        target.markUnfinished()
        val copied = source().use { input -> target.open().use { output -> input.copyTo(output) } }
        if (copied != size) {
            throw IOException("copied $copied of $size bytes")
        }
        target.markFinished()
        CopyOutcome.SAVED
    } catch (e: Exception) {
        try {
            target.delete()
            CopyOutcome.FAILED
        } catch (deletion: Exception) {
            CopyOutcome.LEFTOVER
        }
    }
