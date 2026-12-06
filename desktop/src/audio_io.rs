use crate::ui_tree::ActiveAudioView;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio::Source;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIVE_BAR_COUNT: usize = 24;

/// Microphone voice-note recorder capturing mono `i16` PCM via `cpal`.
/// Holds an OS audio input stream that is `!Send`, so it must remain on the UI thread.
pub struct VoiceRecorder {
    started_at: Instant,
    sample_rate: u32,
    samples: Arc<Mutex<Vec<i16>>>,
    bars: Arc<Mutex<Vec<u8>>>,
    _stream: cpal::Stream,
}

fn push_interleaved_chunk<T, F>(
    data: &[T],
    channels: usize,
    samples_buf: &Arc<Mutex<Vec<i16>>>,
    bars_buf: &Arc<Mutex<Vec<u8>>>,
    to_i16: F,
) where
    F: Fn(&T) -> i16,
{
    let ch = channels.max(1);
    let mut mono = Vec::with_capacity(data.len() / ch + 1);
    let mut peak: i32 = 0;

    for frame in data.chunks(ch) {
        let mut acc: i32 = 0;
        for sample in frame {
            acc += to_i16(sample) as i32;
        }
        let avg = (acc / (frame.len().max(1) as i32)).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let abs = (avg as i32).abs();
        if abs > peak {
            peak = abs;
        }
        mono.push(avg);
    }

    if let Ok(mut guard) = samples_buf.lock() {
        guard.extend_from_slice(&mono);
    }

    let level = (((peak as f32) / 24_000.0).sqrt().clamp(0.0, 1.0) * 100.0).round() as u8;
    if let Ok(mut bars) = bars_buf.lock() {
        if bars.len() >= LIVE_BAR_COUNT {
            let drain = bars.len() + 1 - LIVE_BAR_COUNT;
            bars.drain(0..drain);
        }
        bars.push(level.max(6));
    }
}

impl VoiceRecorder {
    /// Opens the default microphone input device and starts capturing immediately.
    pub fn start() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "No audio input (microphone) device available.".to_string())?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("Could not query default input config: {e}"))?;

        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let sample_rate = config.sample_rate.0.max(8_000);
        let channels = config.channels.max(1) as usize;

        let samples = Arc::new(Mutex::new(Vec::<i16>::with_capacity(sample_rate as usize * 4)));
        let bars = Arc::new(Mutex::new(vec![6u8; LIVE_BAR_COUNT]));
        let s_buf = samples.clone();
        let b_buf = bars.clone();

        let err_cb = |err| {
            eprintln!("voice recorder stream error: {err}");
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    push_interleaved_chunk(data, channels, &s_buf, &b_buf, |s| {
                        (s.clamp(-1.0, 1.0) * (i16::MAX as f32)) as i16
                    });
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    push_interleaved_chunk(data, channels, &s_buf, &b_buf, |s| *s);
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    push_interleaved_chunk(data, channels, &s_buf, &b_buf, |s| {
                        ((*s as i32) - 32_768).clamp(i16::MIN as i32, i16::MAX as i32) as i16
                    });
                },
                err_cb,
                None,
            ),
            other => {
                return Err(format!("Unsupported microphone sample format: {other:?}"));
            }
        }
        .map_err(|e| format!("Failed opening microphone stream: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("Failed starting microphone capture: {e}"))?;

        Ok(Self {
            started_at: Instant::now(),
            sample_rate,
            samples,
            bars,
            _stream: stream,
        })
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn live_bars(&self) -> Vec<u8> {
        let mut out = self.bars.lock().map(|g| g.clone()).unwrap_or_default();
        if out.len() < LIVE_BAR_COUNT {
            let mut padded = vec![6u8; LIVE_BAR_COUNT - out.len()];
            padded.extend(out);
            out = padded;
        }
        out
    }

    /// Stops capture first so the OS stream stops pushing before reading captured PCM.
    pub fn stop(self) -> (u32, Vec<i16>) {
        let sr = self.sample_rate;
        let samples_ref = self.samples;
        drop(self._stream);
        let pcm = samples_ref
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        (sr, pcm)
    }
}

struct PlaybackBackend {
    _stream: rodio::OutputStream,
    stream_handle: rodio::OutputStreamHandle,
}

struct ActiveClip {
    audio_id: String,
    raw_bytes: Vec<u8>,
    sink: Option<rodio::Sink>,
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
    speed: f32,
    last_resumed_at: Instant,
}

/// Single-voice-note player with lazy `rodio` output setup, single-player lockout,
/// speed cycling (`1×`, `1.5×`, `2×`), waveform scrubbing, and zero auto-advance.
pub struct AudioPlayer {
    backend: Option<PlaybackBackend>,
    active: Option<ActiveClip>,
    simulated_mode: bool,
}

impl AudioPlayer {
    pub fn new() -> Self {
        Self {
            backend: None,
            active: None,
            simulated_mode: false,
        }
    }

    #[cfg(test)]
    pub fn new_simulated_for_test() -> Self {
        Self {
            backend: None,
            active: None,
            simulated_mode: true,
        }
    }

    fn ensure_backend(&mut self) -> Result<&rodio::OutputStreamHandle, String> {
        if self.backend.is_none() {
            let (stream, stream_handle) = rodio::OutputStream::try_default()
                .map_err(|e| format!("No audio output device available: {e}"))?;
            self.backend = Some(PlaybackBackend {
                _stream: stream,
                stream_handle,
            });
        }
        Ok(&self
            .backend
            .as_ref()
            .expect("backend initialized above")
            .stream_handle)
    }

    fn spawn_sink_at(
        &mut self,
        raw_bytes: &[u8],
        offset_ms: u64,
        speed: f32,
        paused: bool,
    ) -> Result<Option<rodio::Sink>, String> {
        if self.simulated_mode {
            return Ok(None);
        }
        let handle = self.ensure_backend()?.clone();
        let sink = rodio::Sink::try_new(&handle)
            .map_err(|e| format!("Failed creating audio output sink: {e}"))?;
        let decoder = rodio::Decoder::new(Cursor::new(raw_bytes.to_vec()))
            .map_err(|e| format!("Failed decoding voice note audio: {e}"))?;
        if offset_ms > 0 {
            sink.append(decoder.skip_duration(Duration::from_millis(offset_ms)));
        } else {
            sink.append(decoder);
        }
        sink.set_speed(speed);
        if paused {
            sink.pause();
        }
        Ok(Some(sink))
    }

    fn advance_clip_position(clip: &mut ActiveClip) {
        if !clip.playing {
            return;
        }
        let now = Instant::now();
        let dt_ms = now.duration_since(clip.last_resumed_at).as_secs_f64() * 1000.0;
        clip.last_resumed_at = now;
        let scaled = (dt_ms * clip.speed as f64) as u64;
        clip.position_ms = clip.position_ms.saturating_add(scaled);
        if clip.duration_ms > 0 {
            clip.position_ms = clip.position_ms.min(clip.duration_ms);
        }
    }

    /// Stops any active voice note immediately.
    pub fn stop(&mut self) {
        if let Some(mut clip) = self.active.take() {
            if let Some(sink) = clip.sink.take() {
                sink.stop();
            }
        }
    }

    /// Toggles pause/resume if `audio_id` is active; otherwise stops any previous clip
    /// (single-player lockout) and starts `audio_id` from the beginning.
    pub fn play_or_toggle(
        &mut self,
        audio_id: String,
        raw_bytes: Vec<u8>,
        duration_ms: u64,
    ) -> Result<(), String> {
        if let Some(mut existing) = self.active.take() {
            if existing.audio_id == audio_id {
                Self::advance_clip_position(&mut existing);
                if existing.playing {
                    if let Some(ref sink) = existing.sink {
                        sink.pause();
                    }
                    existing.playing = false;
                    self.active = Some(existing);
                    return Ok(());
                } else {
                    let bytes = if raw_bytes.is_empty() {
                        existing.raw_bytes.clone()
                    } else {
                        raw_bytes
                    };
                    let eff_dur = duration_ms.max(existing.duration_ms);
                    let sink_finished = existing
                        .sink
                        .as_ref()
                        .is_some_and(|s| s.empty());
                    if existing.sink.is_none() || sink_finished {
                        let offset = if existing.position_ms >= eff_dur {
                            0
                        } else {
                            existing.position_ms
                        };
                        existing.position_ms = offset;
                        existing.sink = self.spawn_sink_at(&bytes, offset, existing.speed, false)?;
                    } else if let Some(ref sink) = existing.sink {
                        sink.play();
                    }
                    existing.raw_bytes = bytes;
                    existing.duration_ms = eff_dur;
                    existing.playing = true;
                    existing.last_resumed_at = Instant::now();
                    self.active = Some(existing);
                    return Ok(());
                }
            } else {
                // Single-player lockout: stop previous clip cleanly before starting the new one.
                if let Some(sink) = existing.sink.take() {
                    sink.stop();
                }
            }
        }

        let sink = self.spawn_sink_at(&raw_bytes, 0, 1.0, false)?;
        self.active = Some(ActiveClip {
            audio_id,
            raw_bytes,
            sink,
            playing: true,
            position_ms: 0,
            duration_ms,
            speed: 1.0,
            last_resumed_at: Instant::now(),
        });
        Ok(())
    }

    /// Advances playback progress on UI timer ticks and stops cleanly at EOF without auto-advance.
    pub fn tick(&mut self) {
        let Some(mut clip) = self.active.take() else {
            return;
        };
        Self::advance_clip_position(&mut clip);
        let hardware_done = clip.sink.as_ref().is_some_and(|s| s.empty());
        let duration_done =
            self.simulated_mode && clip.duration_ms > 0 && clip.position_ms >= clip.duration_ms;
        if hardware_done || duration_done {
            if let Some(sink) = clip.sink.take() {
                sink.stop();
            }
            // End of clip: stop completely and leave self.active empty (never auto-advance).
            return;
        }
        self.active = Some(clip);
    }

    /// Cycles playback speed `1.0 -> 1.5 -> 2.0 -> 1.0` for the currently loaded clip.
    pub fn cycle_speed(&mut self, audio_id: &str) {
        let Some(ref mut clip) = self.active else {
            return;
        };
        if clip.audio_id != audio_id {
            return;
        }
        Self::advance_clip_position(clip);
        let next = if (clip.speed - 1.0).abs() < 0.05 {
            1.5
        } else if (clip.speed - 1.5).abs() < 0.05 {
            2.0
        } else {
            1.0
        };
        clip.speed = next;
        if let Some(ref sink) = clip.sink {
            sink.set_speed(next);
        }
    }

    /// Seeks playback to `fraction` (`0.0..=1.0`). If `audio_id` is not yet loaded and
    /// `raw_bytes_opt` is supplied, starts playback at that position (locking out any prior clip).
    pub fn seek_fraction(
        &mut self,
        audio_id: String,
        raw_bytes_opt: Option<Vec<u8>>,
        duration_ms: u64,
        fraction: f32,
    ) -> Result<(), String> {
        let frac = fraction.clamp(0.0, 1.0);
        if let Some(mut clip) = self.active.take() {
            if clip.audio_id == audio_id {
                let eff_dur = duration_ms.max(clip.duration_ms);
                let target_ms = ((eff_dur as f64) * (frac as f64)).round() as u64;
                let target_dur = Duration::from_millis(target_ms);
                let was_playing = clip.playing;
                if let Some(ref sink) = clip.sink {
                    if sink.try_seek(target_dur).is_err() {
                        sink.stop();
                        let bytes = raw_bytes_opt.unwrap_or_else(|| clip.raw_bytes.clone());
                        clip.sink =
                            self.spawn_sink_at(&bytes, target_ms, clip.speed, !was_playing)?;
                        clip.raw_bytes = bytes;
                    }
                } else if !self.simulated_mode {
                    let bytes = raw_bytes_opt.unwrap_or_else(|| clip.raw_bytes.clone());
                    clip.sink = self.spawn_sink_at(&bytes, target_ms, clip.speed, !was_playing)?;
                    clip.raw_bytes = bytes;
                }
                clip.position_ms = target_ms;
                clip.duration_ms = eff_dur;
                clip.last_resumed_at = Instant::now();
                self.active = Some(clip);
                return Ok(());
            } else if let Some(sink) = clip.sink.take() {
                sink.stop();
            }
        }

        let Some(bytes) = raw_bytes_opt else {
            return Ok(());
        };
        let target_ms = ((duration_ms as f64) * (frac as f64)).round() as u64;
        let sink = self.spawn_sink_at(&bytes, target_ms, 1.0, false)?;
        self.active = Some(ActiveClip {
            audio_id,
            raw_bytes: bytes,
            sink,
            playing: true,
            position_ms: target_ms,
            duration_ms,
            speed: 1.0,
            last_resumed_at: Instant::now(),
        });
        Ok(())
    }

    /// Returns `true` only while audio is actively playing (paused/stopped consumes 0 CPU ticks).
    pub fn is_active(&self) -> bool {
        self.active.as_ref().is_some_and(|c| c.playing)
    }

    pub fn active_view(&self) -> Option<ActiveAudioView> {
        let clip = self.active.as_ref()?;
        let pos = if clip.playing {
            let dt = Instant::now()
                .duration_since(clip.last_resumed_at)
                .as_secs_f64()
                * 1000.0;
            let cur = clip
                .position_ms
                .saturating_add((dt * clip.speed as f64) as u64);
            if clip.duration_ms > 0 {
                cur.min(clip.duration_ms)
            } else {
                cur
            }
        } else {
            clip.position_ms
        };
        let progress = if clip.duration_ms > 0 {
            (pos as f32 / clip.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some(ActiveAudioView {
            audio_id: clip.audio_id.clone(),
            playing: clip.playing,
            progress,
            position_ms: pos,
            duration_ms: clip.duration_ms,
            speed: clip.speed,
        })
    }

    #[cfg(test)]
    pub fn advance_for_test(&mut self, delta: Duration) {
        if let Some(ref mut clip) = self.active {
            if clip.playing {
                let scaled = ((delta.as_secs_f64() * 1000.0) * clip.speed as f64) as u64;
                clip.position_ms = clip.position_ms.saturating_add(scaled);
                clip.last_resumed_at = Instant::now();
            }
        }
        self.tick();
    }
}
