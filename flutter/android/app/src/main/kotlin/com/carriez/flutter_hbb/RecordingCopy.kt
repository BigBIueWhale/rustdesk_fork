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

/** A recording that nobody writes to any more. */
internal class FinishedRecording(val size: Long, val open: () -> InputStream)

/** The folder that a person chose for all recordings. A step that fails throws. */
internal interface CopyFolder {
    /** The names of the files in it, with their sizes. A file whose size its place does not tell is left out. */
    fun sizes(): Map<String, Long>

    /** Makes a new empty file. If the folder has one with this [name], the new one gets another name. */
    fun create(name: String): CopyTarget
}

/**
 * Copies the recordings [names] into [folder], except those that it holds already. One that fails does
 * not keep the others back. The answer is what a person hears: a sentence for the translation in each line.
 */
internal fun copyAllRecordings(
    names: List<String>,
    finished: (String) -> FinishedRecording?,
    folder: CopyFolder,
): String {
    val there = try {
        folder.sizes()
    } catch (e: Exception) {
        return "No copy was saved, because the folder cannot be read."
    }
    var alreadyThere = 0
    var leftOut = 0
    val outcomes = mutableListOf<CopyOutcome>()
    for (name in names) {
        val recording = finished(name)
        when {
            recording == null -> leftOut++
            there[name] == recording.size -> alreadyThere++
            else -> outcomes.add(
                try {
                    copyRecording(recording.open, recording.size, folder.create(name))
                } catch (e: Exception) {
                    CopyOutcome.FAILED
                },
            )
        }
    }
    val saved = outcomes.count { it == CopyOutcome.WRITTEN }
    val failed = outcomes.size - saved
    return listOfNotNull(
        "Copies saved: {$saved}.",
        "Already in the folder: {$alreadyThere}.".takeIf { alreadyThere > 0 },
        "Not copied, in use or deleted: {$leftOut}.".takeIf { leftOut > 0 },
        "Not saved: {$failed}.".takeIf { failed > 0 },
        "Check the folder: an incomplete file can be left there, and its name can end in \".part\"."
            .takeIf { CopyOutcome.LEFTOVER in outcomes },
        "If you chose a cloud service, check there that the upload has finished.".takeIf { saved > 0 },
    ).joinToString("\n")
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
