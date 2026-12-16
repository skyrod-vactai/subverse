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
import kotlin.math.roundToLong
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
        if (size == 0) return 0
        if (size < 0) return -1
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

internal fun parseFlacDurationMs(data: ByteArray): Long? {
    var offset = 0
    if (data.size >= 10 &&
        data[0] == 'I'.code.toByte() &&
        data[1] == 'D'.code.toByte() &&
        data[2] == '3'.code.toByte()
    ) {
        val id3Len = 10 + (
            ((data[6].toInt() and 0x7F) shl 21) or
                ((data[7].toInt() and 0x7F) shl 14) or
                ((data[8].toInt() and 0x7F) shl 7) or
                (data[9].toInt() and 0x7F)
            )
        offset = id3Len
    }
    if (offset < 0 || offset.toLong() + 42L > data.size.toLong()) return null
    if (data[offset] != 0x66.toByte() ||
        data[offset + 1] != 0x4C.toByte() ||
        data[offset + 2] != 0x61.toByte() ||
        data[offset + 3] != 0x43.toByte()
    ) {
        return null
    }
    val blockType = data[offset + 4].toInt() and 0x7F
    if (blockType != 0) return null
    val blockLen = ((data[offset + 5].toInt() and 0xFF) shl 16) or
        ((data[offset + 6].toInt() and 0xFF) shl 8) or
        (data[offset + 7].toInt() and 0xFF)
    if (blockLen < 34) return null

    var packed = 0L
    for (i in 0 until 8) {
        packed = (packed shl 8) or (data[offset + 18 + i].toLong() and 0xFFL)
    }
    val sampleRate = (packed ushr 44) and 0xFFFFFL
    val totalSamples = packed and 0xFFFFFFFFFL
    if (sampleRate <= 0L || totalSamples <= 0L) return null
    return ((totalSamples * 1000L) / sampleRate).coerceAtLeast(1L)
}

internal fun resolveClipDurationMs(
    rawBytes: ByteArray?,
    declaredDurationMs: Long,
    mediaPlayerDurationMs: Long
): Long {
    return rawBytes?.let { parseFlacDurationMs(it) }?.takeIf { it > 0L }
        ?: declaredDurationMs.takeIf { it > 0L }
        ?: mediaPlayerDurationMs.takeIf { it > 0L }
        ?: 1L
}

internal fun nextPlaybackSpeed(current: Float): Float {
    return when {
        abs(current - 1.0f) < 0.05f -> 1.5f
        abs(current - 1.5f) < 0.05f -> 2.0f
        else -> 1.0f
    }
}

internal fun fractionForPosition(posMs: Long, durMs: Long): Float {
    if (durMs <= 0L) return 0f
    return (posMs.toFloat() / durMs.toFloat()).coerceIn(0f, 1f)
}

internal class VoicePlaybackClock(
    private val nowMs: () -> Long
) {
    var audioId: String? = null
        private set
    var durationMs: Long = 0L
        private set
    var playing: Boolean = false
        private set
    var speed: Float = 1.0f
        private set

    private var anchorPositionMs: Long = 0L
    private var anchorRealtimeMs: Long = 0L

    fun start(
        audioId: String,
        durationMs: Long,
        initialOffsetMs: Long,
        speed: Float
    ): ActiveAudioPlayback {
        val dur = durationMs.coerceAtLeast(1L)
        val offset = initialOffsetMs.coerceIn(0L, dur)
        val now = nowMs()
        this.audioId = audioId
        this.durationMs = dur
        this.playing = true
        this.speed = speed
        this.anchorPositionMs = offset
        this.anchorRealtimeMs = now
        return snapshotAt(now)!!
    }

    fun pause(): ActiveAudioPlayback? {
        if (audioId == null) return null
        val now = nowMs()
        anchorPositionMs = positionMsAt(now)
        anchorRealtimeMs = now
        playing = false
        return snapshotAt(now)
    }

    fun resume(
        updatedDurationMs: Long = durationMs,
        speed: Float = this.speed
    ): ActiveAudioPlayback? {
        if (audioId == null) return null
        val now = nowMs()
        val effDur = if (this.durationMs > 0L) {
            this.durationMs
        } else {
            updatedDurationMs.coerceAtLeast(1L)
        }
        this.durationMs = effDur
        if (anchorPositionMs >= effDur) {
            anchorPositionMs = 0L
        }
        this.anchorRealtimeMs = now
        this.speed = speed
        this.playing = true
        return snapshotAt(now)
    }

    fun seekFraction(
        fraction: Float,
        updatedDurationMs: Long = durationMs
    ): Pair<Long, ActiveAudioPlayback>? {
        if (audioId == null) return null
        val clamped = fraction.coerceIn(0f, 1f)
        val now = nowMs()
        val effDur = if (this.durationMs > 0L) {
            this.durationMs
        } else {
            updatedDurationMs.coerceAtLeast(1L)
        }
        this.durationMs = effDur
        val targetMs = (effDur.toDouble() * clamped.toDouble()).roundToLong().coerceIn(0L, effDur)
        anchorPositionMs = targetMs
        anchorRealtimeMs = now
        return targetMs to snapshotAt(now)!!
    }

    fun updateSpeed(newSpeed: Float): ActiveAudioPlayback? {
        if (audioId == null) return null
        val now = nowMs()
        if (playing) {
            anchorPositionMs = positionMsAt(now)
            anchorRealtimeMs = now
        }
        this.speed = newSpeed
        return snapshotAt(now)
    }

    fun rawUnclampedPositionMsAt(now: Long = nowMs()): Long {
        if (!playing) return anchorPositionMs
        val delta = (now - anchorRealtimeMs).coerceAtLeast(0L)
        return anchorPositionMs + (delta.toDouble() * speed.toDouble()).roundToLong()
    }

    fun positionMsAt(now: Long = nowMs()): Long {
        return rawUnclampedPositionMsAt(now).coerceIn(0L, durationMs.coerceAtLeast(1L))
    }

    fun elapsedSinceAnchorMs(now: Long = nowMs()): Long {
        return (now - anchorRealtimeMs).coerceAtLeast(0L)
    }

    fun snapshot(now: Long = nowMs()): ActiveAudioPlayback? = snapshotAt(now)

    fun clear() {
        audioId = null
        durationMs = 0L
        playing = false
        speed = 1.0f
        anchorPositionMs = 0L
        anchorRealtimeMs = 0L
    }

    private fun snapshotAt(now: Long): ActiveAudioPlayback? {
        val id = audioId ?: return null
        val dur = durationMs.coerceAtLeast(1L)
        val pos = positionMsAt(now)
        return ActiveAudioPlayback(
            audioId = id,
            playing = playing,
            progress = fractionForPosition(pos, dur),
            positionMs = pos,
            durationMs = dur,
            speed = speed
        )
    }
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
    private val playbackClock = VoicePlaybackClock { SystemClock.elapsedRealtime() }
    private var activeRawBytes: ByteArray? = null
    private var appliedPlayerSpeed: Float = 1.0f
    private var tickerJob: Job? = null

    fun playOrToggle(audioId: String, rawBytes: ByteArray, durationMs: Long): Result<Unit> {
        synchronized(lock) {
            val currentPlayer = player
            if (playbackClock.audioId == audioId && currentPlayer != null) {
                return runCatching {
                    if (playbackClock.playing) {
                        runCatching {
                            if (currentPlayer.isPlaying) {
                                currentPlayer.pause()
                            }
                        }
                        stopTickerLocked()
                        _activePlayback.value = playbackClock.pause()
                    } else {
                        if (playbackClock.positionMsAt() >= playbackClock.durationMs.coerceAtLeast(1L)) {
                            currentPlayer.seekTo(0L, MediaPlayer.SEEK_CLOSEST)
                        }
                        currentPlayer.start()
                        val targetSpeed = _stickySpeed.value
                        if (abs(targetSpeed - appliedPlayerSpeed) > 0.01f) {
                            applySpeedSafelyLocked(currentPlayer, targetSpeed)
                            appliedPlayerSpeed = targetSpeed
                        }
                        _activePlayback.value = playbackClock.resume(durationMs, targetSpeed)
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
            if (playbackClock.audioId == audioId && currentPlayer != null) {
                return runCatching {
                    val (targetMs, snap) = playbackClock.seekFraction(clamped, durationMs)
                        ?: return@runCatching
                    currentPlayer.seekTo(targetMs, MediaPlayer.SEEK_CLOSEST)
                    _activePlayback.value = snap
                    if (playbackClock.playing && tickerJob?.isActive != true) {
                        startTickerLocked()
                    }
                }
            }

            val bytes = rawBytes?.takeIf { it.isNotEmpty() }
                ?: return Result.success(Unit)
            releasePlayerLocked()
            val estDur = resolveClipDurationMs(bytes, durationMs, 0L)
            val targetMs = (estDur.toDouble() * clamped.toDouble()).roundToLong().coerceIn(0L, estDur)
            return startNewClipLocked(audioId, bytes, estDur, initialOffsetMs = targetMs)
        }
    }

    fun cycleSpeed() {
        synchronized(lock) {
            val next = nextPlaybackSpeed(_stickySpeed.value)
            _stickySpeed.value = next
            val snap = playbackClock.updateSpeed(next)
            val currentPlayer = player
            // Never assign playbackParams on a paused MediaPlayer (Android can auto-start playback).
            if (currentPlayer != null && playbackClock.playing) {
                applySpeedSafelyLocked(currentPlayer, next)
                appliedPlayerSpeed = next
            }
            _activePlayback.value = snap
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
            val mpDur = runCatching { mp.duration.toLong() }.getOrDefault(0L)
            val realDur = resolveClipDurationMs(rawBytes, durationMs, mpDur)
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
            appliedPlayerSpeed = 1.0f
            val targetSpeed = _stickySpeed.value
            if (abs(targetSpeed - 1.0f) > 0.01f) {
                applySpeedSafelyLocked(mp, targetSpeed)
                appliedPlayerSpeed = targetSpeed
            }

            player = mp
            activeRawBytes = rawBytes
            _activePlayback.value = playbackClock.start(audioId, realDur, seekTarget, targetSpeed)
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

    private fun startTickerLocked() {
        tickerJob?.cancel()
        tickerJob = scope.launch {
            while (isActive) {
                delay(50L)
                synchronized(lock) {
                    val mp = player ?: return@synchronized
                    if (!playbackClock.playing) {
                        stopTickerLocked()
                        return@synchronized
                    }
                    val snap = playbackClock.snapshot() ?: return@synchronized
                    if (snap.positionMs >= snap.durationMs && playbackClock.elapsedSinceAnchorMs() >= 250L) {
                        val mpPlaying = runCatching { mp.isPlaying }.getOrDefault(false)
                        val overrunMs = playbackClock.rawUnclampedPositionMsAt() - snap.durationMs
                        if (!mpPlaying || overrunMs >= 400L) {
                            releasePlayerLocked()
                            return@synchronized
                        }
                    }
                    _activePlayback.value = snap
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
        activeRawBytes = null
        appliedPlayerSpeed = 1.0f
        playbackClock.clear()
        _activePlayback.value = null
        if (old != null) {
            runCatching { if (old.isPlaying) old.stop() }
            runCatching { old.release() }
        }
    }
}
