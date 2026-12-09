package org.skyrod.subverse.audio

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaDataSource
import android.media.MediaPlayer
import android.media.MediaRecorder
import android.media.PlaybackParams
import android.os.SystemClock
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

data class ActiveAudioPlayback(
    val audioId: String,
    val playing: Boolean,
    val progress: Float,
    val positionMs: Long,
    val durationMs: Long,
    val speed: Float
)

private const val RECORDER_SAMPLE_RATE = 16_000
private const val LIVE_BAR_COUNT = 24

/**
 * Captures mono 16-bit PCM at 16 kHz via Android's [AudioRecord], ready to pass
 * directly into Rust `SubverseNode.ingestVoiceNotePcm`.
 */
class AndroidVoiceRecorder {
    private val _isRecording = MutableStateFlow(false)
    val isRecording: StateFlow<Boolean> = _isRecording.asStateFlow()

    private val _elapsedMs = MutableStateFlow(0L)
    val elapsedMs: StateFlow<Long> = _elapsedMs.asStateFlow()

    private val _liveBars = MutableStateFlow(List(LIVE_BAR_COUNT) { 6 })
    val liveBars: StateFlow<List<Int>> = _liveBars.asStateFlow()

    private val capturing = AtomicBoolean(false)
    private val sampleLock = Any()
    private val capturedSamples = ArrayList<Short>(RECORDER_SAMPLE_RATE * 8)

    private var audioRecord: AudioRecord? = null
    private var captureThread: Thread? = null
    private var startedAtMs: Long = 0L

    @SuppressLint("MissingPermission")
    fun start(): Result<Unit> {
        if (capturing.get()) {
            return Result.success(Unit)
        }
        val minBufBytes = AudioRecord.getMinBufferSize(
            RECORDER_SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        if (minBufBytes <= 0) {
            return Result.failure(IllegalStateException("Audio input not supported on this device"))
        }
        val bufBytes = maxOf(minBufBytes * 2, RECORDER_SAMPLE_RATE / 5 * 2)

        val record = try {
            AudioRecord(
                MediaRecorder.AudioSource.MIC,
                RECORDER_SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufBytes
            )
        } catch (se: SecurityException) {
            return Result.failure(IllegalStateException("Microphone permission denied", se))
        } catch (t: Throwable) {
            return Result.failure(IllegalStateException("Failed creating AudioRecord: ${t.message}", t))
        }

        if (record.state != AudioRecord.STATE_INITIALIZED) {
            runCatching { record.release() }
            return Result.failure(IllegalStateException("Could not initialize microphone recorder"))
        }

        synchronized(sampleLock) {
            capturedSamples.clear()
        }
        val barsWindow = ArrayDeque<Int>(LIVE_BAR_COUNT)
        repeat(LIVE_BAR_COUNT) { barsWindow.addLast(6) }
        _liveBars.value = barsWindow.toList()
        _elapsedMs.value = 0L

        try {
            record.startRecording()
        } catch (t: Throwable) {
            runCatching { record.release() }
            return Result.failure(IllegalStateException("Failed starting microphone: ${t.message}", t))
        }

        audioRecord = record
        startedAtMs = SystemClock.elapsedRealtime()
        capturing.set(true)
        _isRecording.value = true

        val thread = Thread({
            val chunk = ShortArray(1024)
            while (capturing.get()) {
                val read = try {
                    record.read(chunk, 0, chunk.size)
                } catch (_: Throwable) {
                    break
                }
                if (read > 0) {
                    var peak = 0
                    synchronized(sampleLock) {
                        for (i in 0 until read) {
                            val s = chunk[i]
                            capturedSamples.add(s)
                            val absVal = abs(s.toInt())
                            if (absVal > peak) peak = absVal
                        }
                    }
                    val norm = sqrt((peak / 24_000f).coerceIn(0f, 1f))
                    val level = (norm * 100f).roundToInt().coerceIn(6, 100)
                    if (barsWindow.size >= LIVE_BAR_COUNT) {
                        barsWindow.removeFirst()
                    }
                    barsWindow.addLast(level)
                    _liveBars.value = barsWindow.toList()
                    _elapsedMs.value = (SystemClock.elapsedRealtime() - startedAtMs).coerceAtLeast(0L)
                } else if (read < 0) {
                    break
                }
            }
        }, "subverse-voice-rec")
        captureThread = thread
        thread.start()

        return Result.success(Unit)
    }

    /** Stops recording and returns `(sampleRate, monoPcm16)` on success. Must be called off UI thread or fast. */
    fun stop(): Pair<Int, List<Short>> {
        stopInternal()
        val copy = synchronized(sampleLock) {
            val list = ArrayList<Short>(capturedSamples)
            capturedSamples.clear()
            list
        }
        return RECORDER_SAMPLE_RATE to copy
    }

    fun cancel() {
        stopInternal()
        synchronized(sampleLock) {
            capturedSamples.clear()
        }
    }

    private fun stopInternal() {
        capturing.set(false)
        _isRecording.value = false
        val rec = audioRecord
        audioRecord = null
        runCatching { rec?.stop() }
        runCatching { captureThread?.join(600L) }
        captureThread = null
        runCatching { rec?.release() }
        _elapsedMs.value = 0L
        _liveBars.value = List(LIVE_BAR_COUNT) { 6 }
    }
}

private class ByteArrayMediaDataSource(
    private val data: ByteArray
) : MediaDataSource() {
    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (position < 0L || position >= data.size.toLong()) {
            return -1
        }
        val pos = position.toInt()
        val remaining = data.size - pos
        val toCopy = min(size, remaining)
        if (toCopy <= 0) return -1
        System.arraycopy(data, pos, buffer, offset, toCopy)
        return toCopy
    }

    override fun getSize(): Long = data.size.toLong()

    override fun close() = Unit
}

/**
 * Single-clip voice-note player supporting in-memory FLAC [MediaDataSource] playback,
 * single-player lockout, sticky pitch-preserving speed cycling (`1× / 1.5× / 2×`),
 * waveform scrubbing, and zero auto-advance.
 */
class AndroidVoicePlayer {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val lock = Any()

    private val _activePlayback = MutableStateFlow<ActiveAudioPlayback?>(null)
    val activePlayback: StateFlow<ActiveAudioPlayback?> = _activePlayback.asStateFlow()

    private val _stickySpeed = MutableStateFlow(1.0f)
    val stickySpeed: StateFlow<Float> = _stickySpeed.asStateFlow()

    private var player: MediaPlayer? = null
    private var activeId: String? = null
    private var activeDurationMs: Long = 0L
    private var tickerJob: Job? = null

    fun playOrToggle(audioId: String, rawBytes: ByteArray, durationMs: Long): Result<Unit> {
        synchronized(lock) {
            val currentPlayer = player
            if (activeId == audioId && currentPlayer != null) {
                return runCatching {
                    if (currentPlayer.isPlaying) {
                        currentPlayer.pause()
                        stopTickerLocked()
                        val pos = currentPlayer.currentPosition.toLong().coerceAtLeast(0L)
                        val dur = effectiveDurationLocked(currentPlayer, durationMs)
                        _activePlayback.value = ActiveAudioPlayback(
                            audioId = audioId,
                            playing = false,
                            progress = fractionFor(pos, dur),
                            positionMs = pos,
                            durationMs = dur,
                            speed = _stickySpeed.value
                        )
                    } else {
                        currentPlayer.start()
                        applySpeedSafelyLocked(currentPlayer, _stickySpeed.value)
                        val pos = currentPlayer.currentPosition.toLong().coerceAtLeast(0L)
                        val dur = effectiveDurationLocked(currentPlayer, durationMs)
                        _activePlayback.value = ActiveAudioPlayback(
                            audioId = audioId,
                            playing = true,
                            progress = fractionFor(pos, dur),
                            positionMs = pos,
                            durationMs = dur,
                            speed = _stickySpeed.value
                        )
                        startTickerLocked()
                    }
                }
            }

            if (rawBytes.isEmpty()) {
                return Result.failure(IllegalStateException("Audio payload is empty"))
            }

            releasePlayerLocked()
            return startNewClipLocked(audioId, rawBytes, durationMs, initialOffsetMs = 0L)
        }
    }

    fun seekFraction(
        audioId: String,
        rawBytes: ByteArray?,
        durationMs: Long,
        fraction: Float
    ): Result<Unit> {
        val clamped = fraction.coerceIn(0f, 1f)
        synchronized(lock) {
            val currentPlayer = player
            if (activeId == audioId && currentPlayer != null) {
                return runCatching {
                    val dur = effectiveDurationLocked(currentPlayer, durationMs)
                    val targetMs = (dur.toDouble() * clamped.toDouble()).roundToInt().coerceAtLeast(0)
                    currentPlayer.seekTo(targetMs.toLong(), MediaPlayer.SEEK_CLOSEST)
                    val playing = currentPlayer.isPlaying
                    _activePlayback.value = ActiveAudioPlayback(
                        audioId = audioId,
                        playing = playing,
                        progress = clamped,
                        positionMs = targetMs.toLong(),
                        durationMs = dur,
                        speed = _stickySpeed.value
                    )
                }
            }

            val bytes = rawBytes?.takeIf { it.isNotEmpty() }
                ?: return Result.success(Unit)
            releasePlayerLocked()
            val targetMs = (durationMs.toDouble() * clamped.toDouble()).roundToInt().toLong().coerceAtLeast(0L)
            return startNewClipLocked(audioId, bytes, durationMs, initialOffsetMs = targetMs)
        }
    }

    fun cycleSpeed() {
        synchronized(lock) {
            val cur = _stickySpeed.value
            val next = when {
                abs(cur - 1.0f) < 0.05f -> 1.5f
                abs(cur - 1.5f) < 0.05f -> 2.0f
                else -> 1.0f
            }
            _stickySpeed.value = next
            val currentPlayer = player
            // Never assign playbackParams on a paused MediaPlayer (Android can auto-start playback).
            if (currentPlayer != null && runCatching { currentPlayer.isPlaying }.getOrDefault(false)) {
                applySpeedSafelyLocked(currentPlayer, next)
            }
            _activePlayback.value = _activePlayback.value?.copy(speed = next)
        }
    }

    fun stop() {
        synchronized(lock) {
            releasePlayerLocked()
        }
    }

    fun release() {
        stop()
    }

    private fun startNewClipLocked(
        audioId: String,
        rawBytes: ByteArray,
        durationMs: Long,
        initialOffsetMs: Long
    ): Result<Unit> {
        val mp = MediaPlayer()
        return try {
            mp.setAudioAttributes(
                AudioAttributes.Builder()
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .build()
            )
            mp.setDataSource(ByteArrayMediaDataSource(rawBytes))
            mp.prepare()
            val realDur = mp.duration.toLong().takeIf { it > 0L } ?: durationMs.coerceAtLeast(1L)
            val seekTarget = initialOffsetMs.coerceIn(0L, realDur)
            if (seekTarget > 0L) {
                mp.seekTo(seekTarget, MediaPlayer.SEEK_CLOSEST)
            }
            mp.setOnCompletionListener { finished ->
                synchronized(lock) {
                    if (player === finished) {
                        releasePlayerLocked()
                    }
                }
            }
            mp.setOnErrorListener { errored, _, _ ->
                synchronized(lock) {
                    if (player === errored) {
                        releasePlayerLocked()
                    }
                }
                true
            }
            mp.start()
            applySpeedSafelyLocked(mp, _stickySpeed.value)

            player = mp
            activeId = audioId
            activeDurationMs = realDur
            _activePlayback.value = ActiveAudioPlayback(
                audioId = audioId,
                playing = true,
                progress = fractionFor(seekTarget, realDur),
                positionMs = seekTarget,
                durationMs = realDur,
                speed = _stickySpeed.value
            )
            startTickerLocked()
            Result.success(Unit)
        } catch (t: Throwable) {
            runCatching { mp.release() }
            Result.failure(IllegalStateException("Failed playing voice note: ${t.message}", t))
        }
    }

    private fun applySpeedSafelyLocked(mp: MediaPlayer, speed: Float) {
        runCatching {
            val params = PlaybackParams()
                .setSpeed(speed.coerceIn(0.5f, 4.0f))
                .setPitch(1.0f)
            mp.playbackParams = params
        }
    }

    private fun effectiveDurationLocked(mp: MediaPlayer, fallbackMs: Long): Long {
        val mpDur = runCatching { mp.duration.toLong() }.getOrDefault(0L)
        val eff = maxOf(mpDur, activeDurationMs, fallbackMs)
        activeDurationMs = eff
        return eff.coerceAtLeast(1L)
    }

    private fun fractionFor(posMs: Long, durMs: Long): Float {
        if (durMs <= 0L) return 0f
        return (posMs.toFloat() / durMs.toFloat()).coerceIn(0f, 1f)
    }

    private fun startTickerLocked() {
        tickerJob?.cancel()
        tickerJob = scope.launch {
            while (isActive) {
                delay(80L)
                synchronized(lock) {
                    val mp = player ?: return@synchronized
                    val id = activeId ?: return@synchronized
                    val isPlaying = runCatching { mp.isPlaying }.getOrDefault(false)
                    if (!isPlaying) {
                        stopTickerLocked()
                        return@synchronized
                    }
                    val pos = runCatching { mp.currentPosition.toLong() }.getOrDefault(0L).coerceAtLeast(0L)
                    val dur = effectiveDurationLocked(mp, activeDurationMs)
                    _activePlayback.value = ActiveAudioPlayback(
                        audioId = id,
                        playing = true,
                        progress = fractionFor(pos, dur),
                        positionMs = pos,
                        durationMs = dur,
                        speed = _stickySpeed.value
                    )
                }
            }
        }
    }

    private fun stopTickerLocked() {
        tickerJob?.cancel()
        tickerJob = null
    }

    private fun releasePlayerLocked() {
        stopTickerLocked()
        val old = player
        player = null
        activeId = null
        activeDurationMs = 0L
        _activePlayback.value = null
        if (old != null) {
            runCatching { if (old.isPlaying) old.stop() }
            runCatching { old.release() }
        }
    }
}
