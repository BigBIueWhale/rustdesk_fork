package com.carriez.flutter_hbb

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.projection.MediaProjection
import android.util.Log
import androidx.annotation.Keep
import java.nio.ByteBuffer

// The format that the audio service in Rust expects.
private const val AUDIO_ENCODING = AudioFormat.ENCODING_PCM_FLOAT
private const val AUDIO_SAMPLE_RATE = 48000
private const val AUDIO_CHANNEL_MASK = AudioFormat.CHANNEL_IN_STEREO
private const val MICROPHONE_BUFFER_BYTES = 30720 // 80 ms

/**
 * One recorder, which records one source from its creation until it is stopped. One thread of Rust opens
 * it through [VoiceCallAudioCoordinator], reads it and closes it, so its samples reach no other recording.
 * Any thread may stop it.
 */
internal class AudioRecordHandle private constructor(private val recorder: AudioRecord) {
    private var closed = false

    /**
     * Waits until [buffer], a direct one, is full, and returns the number of bytes in it. There are
     * fewer only when the recorder was stopped.
     */
    @Keep
    fun rustRead(buffer: ByteBuffer): Int {
        val read = recorder.read(buffer, buffer.capacity(), AudioRecord.READ_BLOCKING)
        check(read >= 0) { "AudioRecord.read failed: $read" }
        return read
    }

    @Keep
    @Synchronized
    fun rustClose() {
        closed = true
        recorder.release()
    }

    @Synchronized
    fun stop() {
        if (closed) {
            return
        }
        try {
            recorder.stop()
        } catch (e: IllegalStateException) {
            Log.w("AudioRecordHandle", "stop audio recorder failed", e)
        }
    }

    // Each of these throws if the device cannot record. The caller holds RECORD_AUDIO.
    companion object {
        fun microphone(): AudioRecordHandle = start(
            AudioRecord.Builder()
                .setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
                .setBufferSizeInBytes(
                    maxOf(
                        MICROPHONE_BUFFER_BYTES,
                        AudioRecord.getMinBufferSize(
                            AUDIO_SAMPLE_RATE, AUDIO_CHANNEL_MASK, AUDIO_ENCODING,
                        ),
                    ),
                ),
        )

        fun systemSound(projection: MediaProjection): AudioRecordHandle = start(
            AudioRecord.Builder().setAudioPlaybackCaptureConfig(
                AudioPlaybackCaptureConfiguration.Builder(projection)
                    .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                    .addMatchingUsage(AudioAttributes.USAGE_ALARM)
                    .addMatchingUsage(AudioAttributes.USAGE_GAME)
                    .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                    .build(),
            ),
        )

        @SuppressLint("MissingPermission")
        private fun start(builder: AudioRecord.Builder): AudioRecordHandle {
            val recorder = builder.setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(AUDIO_ENCODING)
                    .setSampleRate(AUDIO_SAMPLE_RATE)
                    .setChannelMask(AUDIO_CHANNEL_MASK)
                    .build(),
            ).build()
            try {
                check(recorder.state == AudioRecord.STATE_INITIALIZED) {
                    "AudioRecord is not initialized"
                }
                recorder.startRecording()
                check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                    "AudioRecord did not start"
                }
            } catch (e: RuntimeException) {
                recorder.release()
                throw e
            }
            return AudioRecordHandle(recorder)
        }
    }
}
