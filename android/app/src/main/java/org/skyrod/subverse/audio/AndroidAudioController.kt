package org.skyrod.subverse.audio

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.SystemClock
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.ByteArrayDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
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

/**
 * Single-clip voice-note player backed by Jetpack Media3 [ExoPlayer] and [ByteArrayDataSource],
 * supporting in-memory FLAC playback, single-player lockout, sticky pitch-preserving speed
 * cycling (`1× / 1.5× / 2×`), waveform scrubbing, and zero auto-advance.
 */
class AndroidVoicePlayer(context: Context) {
    private val appContext: Context = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val _activePlayback = MutableStateFlow<ActiveAudioPlayback?>(null)
    val activePlayback: StateFlow<ActiveAudioPlayback?> = _activePlayback.asStateFlow()

    private val _stickySpeed = MutableStateFlow(1.0f)
    val stickySpeed: StateFlow<Float> = _stickySpeed.asStateFlow()

    private var player: ExoPlayer? = null
    private var activeId: String? = null
    private var fallbackDurationMs: Long = 0L
    private var pendingSeekFraction: Float? = null
    private var tickerJob: Job? = null

    private fun getOrCreatePlayer(): ExoPlayer {
        player?.let { return it }
        return ExoPlayer.Builder(appContext)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setContentType(C.AUDIO_CONTENT_TYPE_SPEECH)
                    .setUsage(C.USAGE_MEDIA)
                    .build(),
                /* handleAudioFocus = */ true
            )
            .build()
            .also { ep ->
                ep.addListener(object : Player.Listener {
                    override fun onPlaybackStateChanged(playbackState: Int) {
                        if (activeId == null) return
                        when (playbackState) {
                            Player.STATE_READY -> {
                                val frac = pendingSeekFraction
                                if (frac != null && ep.duration != C.TIME_UNSET && ep.duration > 0L) {
                                    pendingSeekFraction = null
                                    val target = (ep.duration.toDouble() * frac.toDouble())
                                        .roundToLong()
                                        .coerceIn(0L, ep.duration)
                                    ep.seekTo(target)
                                }
                                publishSnapshot()
                            }
                            Player.STATE_ENDED -> stop()
                            else -> publishSnapshot()
                        }
                    }

                    override fun onIsPlayingChanged(isPlaying: Boolean) {
                        if (activeId == null) return
                        if (isPlaying) startTicker()
                        publishSnapshot()
                    }

                    override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                        if (activeId == null) return
                        if (!playWhenReady) stopTicker() else startTicker()
                        publishSnapshot()
                    }

                    override fun onPlayerError(error: PlaybackException) {
                        stop()
                    }
                })
                player = ep
            }
    }

    fun playOrToggle(audioId: String, rawBytes: ByteArray, durationMs: Long): Result<Unit> {
        val ep = player
        if (activeId == audioId && ep != null &&
            ep.playbackState != Player.STATE_IDLE &&
            ep.playbackState != Player.STATE_ENDED
        ) {
            return runCatching {
                if (ep.playWhenReady) {
                    ep.pause()
                    stopTicker()
                    publishSnapshot()
                } else {
                    val dur = effectiveDurationMs(ep)
                    if (ep.currentPosition >= dur) {
                        ep.seekTo(0L)
                    }
                    ep.setPlaybackSpeed(_stickySpeed.value)
                    ep.play()
                    startTicker()
                    publishSnapshot()
                }
            }
        }

        if (rawBytes.isEmpty()) {
            return Result.failure(IllegalStateException("Audio payload is empty"))
        }

        return startNewClip(audioId, rawBytes, durationMs, initialOffsetMs = 0L)
    }

    fun seekFraction(
        audioId: String,
        rawBytes: ByteArray?,
        durationMs: Long,
        fraction: Float
    ): Result<Unit> {
        val clamped = fraction.coerceIn(0f, 1f)
        val ep = player
        if (activeId == audioId && ep != null &&
            ep.playbackState != Player.STATE_IDLE &&
            ep.playbackState != Player.STATE_ENDED
        ) {
            return runCatching {
                if (durationMs > 0L) {
                    fallbackDurationMs = maxOf(fallbackDurationMs, durationMs)
                }
                val dur = effectiveDurationMs(ep)
                val targetMs = (dur.toDouble() * clamped.toDouble()).roundToLong().coerceIn(0L, dur)
                pendingSeekFraction = null
                ep.seekTo(targetMs)
                publishSnapshot(overridePosMs = targetMs)
            }
        }

        val bytes = rawBytes?.takeIf { it.isNotEmpty() } ?: return Result.success(Unit)
        return if (durationMs > 0L) {
            pendingSeekFraction = null
            val targetMs = (durationMs.toDouble() * clamped.toDouble())
                .roundToLong()
                .coerceIn(0L, durationMs)
            startNewClip(audioId, bytes, durationMs, initialOffsetMs = targetMs)
        } else {
            pendingSeekFraction = clamped.takeIf { it > 0f }
            startNewClip(audioId, bytes, 0L, initialOffsetMs = 0L)
        }
    }

    fun cycleSpeed() {
        val next = nextPlaybackSpeed(_stickySpeed.value)
        _stickySpeed.value = next
        player?.setPlaybackSpeed(next)
        if (activeId != null) {
            publishSnapshot()
        }
    }

    fun stop() {
        stopTicker()
        activeId = null
        fallbackDurationMs = 0L
        pendingSeekFraction = null
        _activePlayback.value = null
        player?.let { ep ->
            ep.playWhenReady = false
            ep.stop()
            ep.clearMediaItems()
        }
    }

    fun release() {
        stop()
        player?.release()
        player = null
    }

    @androidx.annotation.OptIn(UnstableApi::class)
    private fun startNewClip(
        audioId: String,
        rawBytes: ByteArray,
        durationMs: Long,
        initialOffsetMs: Long
    ): Result<Unit> {
        return runCatching {
            val ep = getOrCreatePlayer()
            stopTicker()
            activeId = audioId
            fallbackDurationMs = durationMs.coerceAtLeast(1L)
            val dataSourceFactory = DataSource.Factory { ByteArrayDataSource(rawBytes) }
            val mediaSource = ProgressiveMediaSource.Factory(dataSourceFactory)
                .createMediaSource(MediaItem.fromUri("subverse://audio/$audioId"))
            ep.setPlaybackSpeed(_stickySpeed.value)
            if (initialOffsetMs > 0L) {
                ep.setMediaSource(mediaSource, initialOffsetMs)
            } else {
                ep.setMediaSource(mediaSource)
            }
            ep.playWhenReady = true
            ep.prepare()
            publishSnapshot(overridePosMs = initialOffsetMs.coerceAtLeast(0L))
            startTicker()
        }.onFailure {
            stop()
        }.recoverCatching { t ->
            throw IllegalStateException("Failed playing voice note: ${t.message}", t)
        }
    }

    private fun effectiveDurationMs(ep: ExoPlayer): Long {
        val epDur = ep.duration.takeIf { it != C.TIME_UNSET && it > 0L }
        return (epDur ?: fallbackDurationMs).coerceAtLeast(1L)
    }

    private fun publishSnapshot(overridePosMs: Long? = null) {
        val id = activeId
        val ep = player
        if (id == null || ep == null) {
            _activePlayback.value = null
            return
        }
        val dur = effectiveDurationMs(ep)
        val pos = (overridePosMs ?: ep.currentPosition.coerceAtLeast(0L)).coerceIn(0L, dur)
        val playing = ep.playWhenReady &&
            ep.playbackState != Player.STATE_ENDED &&
            ep.playbackState != Player.STATE_IDLE &&
            ep.playbackSuppressionReason == Player.PLAYBACK_SUPPRESSION_REASON_NONE
        _activePlayback.value = ActiveAudioPlayback(
            audioId = id,
            playing = playing,
            progress = fractionForPosition(pos, dur),
            positionMs = pos,
            durationMs = dur,
            speed = _stickySpeed.value
        )
    }

    private fun startTicker() {
        if (tickerJob?.isActive == true) return
        tickerJob = scope.launch {
            while (isActive) {
                delay(50L)
                val ep = player
                if (ep == null || activeId == null || !ep.playWhenReady) {
                    stopTicker()
                    break
                }
                publishSnapshot()
            }
        }
    }

    private fun stopTicker() {
        tickerJob?.cancel()
        tickerJob = null
    }
}
