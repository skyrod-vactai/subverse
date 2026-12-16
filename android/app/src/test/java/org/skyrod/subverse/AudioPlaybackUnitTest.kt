package org.skyrod.subverse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.skyrod.subverse.audio.VoicePlaybackClock
import org.skyrod.subverse.audio.fractionForPosition
import org.skyrod.subverse.audio.nextPlaybackSpeed
import org.skyrod.subverse.audio.parseFlacDurationMs
import org.skyrod.subverse.audio.resolveClipDurationMs

class AudioPlaybackUnitTest {
    private fun makeFlacStreamInfoHeader(
        sampleRateHz: Long,
        totalSamples: Long,
        channels: Int = 1,
        bitsPerSample: Int = 16,
        blockType: Int = 0,
        blockLen: Int = 34
    ): ByteArray {
        val out = ByteArray(42)
        out[0] = 'f'.code.toByte()
        out[1] = 'L'.code.toByte()
        out[2] = 'a'.code.toByte()
        out[3] = 'C'.code.toByte()
        out[4] = (0x80 or (blockType and 0x7F)).toByte()
        out[5] = ((blockLen ushr 16) and 0xFF).toByte()
        out[6] = ((blockLen ushr 8) and 0xFF).toByte()
        out[7] = (blockLen and 0xFF).toByte()

        val packed = ((sampleRateHz and 0xFFFFFL) shl 44) or
            (((channels - 1).toLong() and 0x7L) shl 41) or
            (((bitsPerSample - 1).toLong() and 0x1FL) shl 36) or
            (totalSamples and 0xFFFFFFFFFL)
        for (i in 0 until 8) {
            val shift = (7 - i) * 8
            out[18 + i] = ((packed ushr shift) and 0xFFL).toByte()
        }
        return out
    }

    @Test
    fun parseFlacDurationMsParsesValidHeadersId3AndRejectsInvalid() {
        val flac16k = makeFlacStreamInfoHeader(sampleRateHz = 16_000L, totalSamples = 56_000L)
        assertEquals(3_500L, parseFlacDurationMs(flac16k))

        val flac24k = makeFlacStreamInfoHeader(sampleRateHz = 24_000L, totalSamples = 36_000L)
        assertEquals(1_500L, parseFlacDurationMs(flac24k))

        // ID3v2 header with 150 bytes of tag payload before fLaC STREAMINFO
        val tagPayloadLen = 150
        val id3 = ByteArray(10 + tagPayloadLen)
        id3[0] = 'I'.code.toByte()
        id3[1] = 'D'.code.toByte()
        id3[2] = '3'.code.toByte()
        id3[3] = 3
        id3[6] = ((tagPayloadLen ushr 21) and 0x7F).toByte()
        id3[7] = ((tagPayloadLen ushr 14) and 0x7F).toByte()
        id3[8] = ((tagPayloadLen ushr 7) and 0x7F).toByte()
        id3[9] = (tagPayloadLen and 0x7F).toByte()
        assertEquals(3_500L, parseFlacDurationMs(id3 + flac16k))

        // Invalid / non-FLAC / truncated / unknown total_samples == 0
        assertNull(parseFlacDurationMs("RIFF....WAVE".encodeToByteArray()))
        assertNull(parseFlacDurationMs(flac16k.copyOf(20)))
        assertNull(parseFlacDurationMs(makeFlacStreamInfoHeader(sampleRateHz = 16_000L, totalSamples = 0L)))
        assertNull(parseFlacDurationMs(makeFlacStreamInfoHeader(sampleRateHz = 0L, totalSamples = 16_000L)))
        assertNull(parseFlacDurationMs(makeFlacStreamInfoHeader(sampleRateHz = 16_000L, totalSamples = 16_000L, blockType = 4)))
        assertNull(parseFlacDurationMs(makeFlacStreamInfoHeader(sampleRateHz = 16_000L, totalSamples = 16_000L, blockLen = 12)))
    }

    @Test
    fun resolveClipDurationMsPrefersFlacAndDeclaredOverInflatedMediaPlayerDuration() {
        val flac3500 = makeFlacStreamInfoHeader(sampleRateHz = 16_000L, totalSamples = 56_000L)
        assertEquals(
            3_500L,
            resolveClipDurationMs(
                rawBytes = flac3500,
                declaredDurationMs = 3_480L,
                mediaPlayerDurationMs = 3_500_000L
            )
        )
        assertEquals(
            3_500L,
            resolveClipDurationMs(
                rawBytes = "not-flac".encodeToByteArray(),
                declaredDurationMs = 3_500L,
                mediaPlayerDurationMs = 3_500_000L
            )
        )
        assertEquals(
            4_200L,
            resolveClipDurationMs(
                rawBytes = null,
                declaredDurationMs = 0L,
                mediaPlayerDurationMs = 4_200L
            )
        )
        assertEquals(
            1L,
            resolveClipDurationMs(
                rawBytes = null,
                declaredDurationMs = 0L,
                mediaPlayerDurationMs = -1L
            )
        )
    }

    @Test
    fun voicePlaybackClockAdvancesAcrossFullClipAndHandlesPauseResumeSpeedAndSeek() {
        var nowMs = 10_000L
        val clock = VoicePlaybackClock { nowMs }

        val startSnap = clock.start(
            audioId = "voice_1",
            durationMs = 4_000L,
            initialOffsetMs = 0L,
            speed = 1.0f
        )
        assertEquals("voice_1", startSnap.audioId)
        assertTrue(startSnap.playing)
        assertEquals(0L, startSnap.positionMs)
        assertEquals(0.0f, startSnap.progress, 0.0001f)

        // 25% -> 50% -> 75% -> 100%
        nowMs = 11_000L
        val q1 = clock.snapshot()!!
        assertEquals(1_000L, q1.positionMs)
        assertEquals(0.25f, q1.progress, 0.0001f)

        nowMs = 12_000L
        val q2 = clock.snapshot()!!
        assertEquals(2_000L, q2.positionMs)
        assertEquals(0.50f, q2.progress, 0.0001f)

        nowMs = 13_000L
        val q3 = clock.snapshot()!!
        assertEquals(3_000L, q3.positionMs)
        assertEquals(0.75f, q3.progress, 0.0001f)

        nowMs = 14_000L
        val q4 = clock.snapshot()!!
        assertEquals(4_000L, q4.positionMs)
        assertEquals(1.0f, q4.progress, 0.0001f)

        // Restart clip to test pause/resume preserving exact mid-clip position
        nowMs = 20_000L
        clock.start(audioId = "voice_2", durationMs = 5_000L, initialOffsetMs = 0L, speed = 1.0f)
        nowMs = 22_000L // 2000ms / 5000ms = 0.4f
        val paused = clock.pause()!!
        assertFalse(paused.playing)
        assertEquals(2_000L, paused.positionMs)
        assertEquals(0.4f, paused.progress, 0.0001f)

        // Paused time elapses without moving or snapping back to 0
        nowMs = 30_000L
        val stillPaused = clock.snapshot()!!
        assertFalse(stillPaused.playing)
        assertEquals(2_000L, stillPaused.positionMs)
        assertEquals(0.4f, stillPaused.progress, 0.0001f)

        val resumed = clock.resume()!!
        assertTrue(resumed.playing)
        assertEquals(2_000L, resumed.positionMs)
        assertEquals(0.4f, resumed.progress, 0.0001f)

        // Speed cycling mid-clip preserves instantaneous position and scales subsequent deltas
        nowMs = 30_500L // +500ms at 1.0x -> 2500ms
        val speed1 = nextPlaybackSpeed(1.0f)
        assertEquals(1.5f, speed1, 0.001f)
        val atSwitch1 = clock.updateSpeed(speed1)!!
        assertEquals(2_500L, atSwitch1.positionMs)
        assertEquals(0.5f, atSwitch1.progress, 0.0001f)
        assertEquals(1.5f, atSwitch1.speed, 0.001f)

        nowMs = 31_500L // +1000ms at 1.5x -> +1500ms -> 4000ms
        val speed2 = nextPlaybackSpeed(speed1)
        assertEquals(2.0f, speed2, 0.001f)
        val atSwitch2 = clock.updateSpeed(speed2)!!
        assertEquals(4_000L, atSwitch2.positionMs)
        assertEquals(0.8f, atSwitch2.progress, 0.0001f)
        assertEquals(2.0f, atSwitch2.speed, 0.001f)

        nowMs = 31_750L // +250ms at 2.0x -> +500ms -> 4500ms
        val after2x = clock.snapshot()!!
        assertEquals(4_500L, after2x.positionMs)
        assertEquals(0.9f, after2x.progress, 0.0001f)

        val speedBackTo1 = nextPlaybackSpeed(speed2)
        assertEquals(1.0f, speedBackTo1, 0.001f)

        // Seek while playing
        val seekPlay = clock.seekFraction(0.2f)
        assertNotNull(seekPlay)
        assertEquals(1_000L, seekPlay!!.first)
        assertTrue(seekPlay.second.playing)
        assertEquals(0.2f, seekPlay.second.progress, 0.0001f)

        nowMs = 32_750L // +1000ms at 2.0x from 1000ms -> 3000ms
        val afterSeekPlay = clock.snapshot()!!
        assertEquals(3_000L, afterSeekPlay.positionMs)
        assertEquals(0.6f, afterSeekPlay.progress, 0.0001f)

        // Seek while paused
        clock.pause()
        val seekPaused = clock.seekFraction(0.75f)!!
        assertEquals(3_750L, seekPaused.first)
        assertFalse(seekPaused.second.playing)
        assertEquals(0.75f, seekPaused.second.progress, 0.0001f)

        nowMs = 35_000L // stays at 3750ms while paused
        val pausedAfterSeek = clock.snapshot()!!
        assertEquals(3_750L, pausedAfterSeek.positionMs)
        assertEquals(0.75f, pausedAfterSeek.progress, 0.0001f)

        val resumedAfterSeek = clock.resume(speed = 1.0f)!!
        assertEquals(3_750L, resumedAfterSeek.positionMs)
        nowMs = 35_500L // +500ms at 1.0x -> 4250ms
        assertEquals(4_250L, clock.snapshot()!!.positionMs)
        assertEquals(fractionForPosition(4_250L, 5_000L), clock.snapshot()!!.progress, 0.0001f)
    }
}
