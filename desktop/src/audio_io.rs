use crate::ui_tree::ActiveAudioView;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio::Source;
use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicU32, Ordering};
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

/// Pure-Rust WSOLA (Waveform Similarity Overlap-Add) time-stretching `rodio::Source`
/// that adjusts playback tempo (`speed_bits`) in real time while preserving pitch.
pub(crate) struct TimeStretchSource<S>
where
    S: Source<Item = i16>,
{
    input: S,
    sample_rate: u32,
    channels: usize,
    speed_bits: Arc<AtomicU32>,
    window_frames: usize,
    hop_frames: usize,
    search_delta: usize,
    fade_in: Vec<f32>,
    in_buf: Vec<f32>,
    in_eof: bool,
    prev_tail: Vec<f32>,
    nominal_pos: f64,
    initialized: bool,
    finished: bool,
    out_buf: VecDeque<i16>,
}

#[inline]
fn mono_frame(buf: &[f32], frame_idx: usize, channels: usize) -> f32 {
    let base = frame_idx * channels;
    if channels == 1 {
        buf[base]
    } else {
        let mut acc = 0.0f32;
        for c in 0..channels {
            acc += buf[base + c];
        }
        acc / (channels as f32)
    }
}

impl<S> TimeStretchSource<S>
where
    S: Source<Item = i16>,
{
    pub(crate) fn new(input: S, speed_bits: Arc<AtomicU32>) -> Self {
        let sample_rate = input.sample_rate().max(8_000);
        let channels = input.channels().max(1) as usize;
        let window_frames = (((sample_rate as f32 * 0.032).round() as usize) & !1).max(64);
        let hop_frames = window_frames / 2;
        let search_delta = ((sample_rate as f32 * 0.014).round() as usize).max(16);
        let fade_in = (0..hop_frames)
            .map(|i| {
                0.5 * (1.0 - (std::f32::consts::PI * (i as f32) / (hop_frames as f32)).cos())
            })
            .collect();

        Self {
            input,
            sample_rate,
            channels,
            speed_bits,
            window_frames,
            hop_frames,
            search_delta,
            fade_in,
            in_buf: Vec::with_capacity((window_frames + search_delta * 2) * channels),
            in_eof: false,
            prev_tail: vec![0.0; hop_frames * channels],
            nominal_pos: 0.0,
            initialized: false,
            finished: false,
            out_buf: VecDeque::with_capacity(hop_frames * channels * 2),
        }
    }

    fn fill_input_frames(&mut self, needed_frames: usize) {
        if self.in_eof {
            return;
        }
        let needed_samples = needed_frames.saturating_mul(self.channels);
        while self.in_buf.len() < needed_samples {
            match self.input.next() {
                Some(s) => self.in_buf.push(s as f32),
                None => {
                    self.in_eof = true;
                    break;
                }
            }
        }
    }

    fn push_frame_slice_i16(&mut self, slice: &[f32]) {
        for &v in slice {
            let clamped = v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            self.out_buf.push_back(clamped);
        }
    }

    fn init_stream(&mut self) {
        self.initialized = true;
        self.fill_input_frames(self.window_frames);
        let ch = self.channels;
        let avail = self.in_buf.len() / ch;
        if avail == 0 {
            self.finished = true;
            return;
        }
        if avail < self.window_frames {
            let len = avail * ch;
            for i in 0..len {
                let s = self.in_buf[i].round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                self.out_buf.push_back(s);
            }
            self.finished = true;
            return;
        }

        let hop_samples = self.hop_frames * ch;
        for i in 0..hop_samples {
            let s = self.in_buf[i].round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            self.out_buf.push_back(s);
        }
        self.prev_tail
            .copy_from_slice(&self.in_buf[hop_samples..(self.window_frames * ch)]);
        self.nominal_pos = 0.0;
    }

    fn ncc_score(&self, cand: usize, sample_step: usize) -> f32 {
        let ch = self.channels;
        let mut dot = 0.0f32;
        let mut energy_cand = 0.0f32;
        let mut i = 0;
        while i < self.hop_frames {
            let p = mono_frame(&self.prev_tail, i, ch);
            let q = mono_frame(&self.in_buf, cand + i, ch);
            dot += p * q;
            energy_cand += q * q;
            i += sample_step;
        }
        dot / (energy_cand.sqrt() + 1e-6)
    }

    fn prev_tail_energy(&self) -> f32 {
        let ch = self.channels;
        let mut e = 0.0f32;
        for i in 0..self.hop_frames {
            let p = mono_frame(&self.prev_tail, i, ch);
            e += p * p;
        }
        e
    }

    fn synthesize_hop(&mut self) {
        if !self.initialized {
            self.init_stream();
            return;
        }
        if self.finished {
            return;
        }

        let ch = self.channels;
        let speed = f32::from_bits(self.speed_bits.load(Ordering::Relaxed)).clamp(0.5, 4.0);
        let hop_a = (self.hop_frames as f64) * (speed as f64);
        self.nominal_pos += hop_a;
        let nominal = self.nominal_pos.round().max(0.0) as usize;
        let is_unity = (speed - 1.0).abs() < 0.01;

        let search_min = if is_unity {
            nominal
        } else {
            nominal.saturating_sub(self.search_delta)
        };
        let search_max = if is_unity {
            nominal
        } else {
            nominal + self.search_delta
        };

        self.fill_input_frames(search_max + self.window_frames);
        let avail = self.in_buf.len() / ch;

        if self.in_eof && search_min + self.window_frames > avail {
            if is_unity {
                let start = nominal.min(avail) * ch;
                let end = avail * ch;
                for i in start..end {
                    let s = self.in_buf[i].round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                    self.out_buf.push_back(s);
                }
            } else if avail > self.hop_frames && search_min + self.hop_frames <= avail {
                let hi_tail = search_max.min(avail - self.hop_frames);
                let tail_off = if search_min < hi_tail && self.prev_tail_energy() >= 1e-3 {
                    let mut best = nominal.clamp(search_min, hi_tail);
                    let mut best_score = f32::NEG_INFINITY;
                    for cand in search_min..=hi_tail {
                        let sc = self.ncc_score(cand, 1);
                        if sc > best_score {
                            best_score = sc;
                            best = cand;
                        }
                    }
                    best
                } else {
                    nominal.clamp(search_min, hi_tail)
                };
                for i in 0..self.hop_frames {
                    let a = self.fade_in[i];
                    let b = 1.0 - a;
                    for c in 0..ch {
                        let v = self.prev_tail[i * ch + c] * b
                            + self.in_buf[(tail_off + i) * ch + c] * a;
                        self.out_buf
                            .push_back(v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
                    }
                }
            } else {
                let tail = std::mem::take(&mut self.prev_tail);
                self.push_frame_slice_i16(&tail);
            }
            self.finished = true;
            return;
        }

        let hi = search_max.min(avail.saturating_sub(self.window_frames));
        let best = if is_unity || search_min >= hi || self.prev_tail_energy() < 1e-3 {
            nominal.clamp(search_min, hi)
        } else {
            let coarse_step = (self.sample_rate / 8_000).max(1) as usize;
            let mut best_coarse = nominal.clamp(search_min, hi);
            let mut best_coarse_score = f32::NEG_INFINITY;
            for cand in (search_min..=hi).step_by(coarse_step) {
                let sc = self.ncc_score(cand, coarse_step);
                if sc > best_coarse_score {
                    best_coarse_score = sc;
                    best_coarse = cand;
                }
            }
            let fine_lo = best_coarse.saturating_sub(coarse_step).max(search_min);
            let fine_hi = (best_coarse + coarse_step).min(hi);
            let mut best_fine = best_coarse;
            let mut best_fine_score = f32::NEG_INFINITY;
            for cand in fine_lo..=fine_hi {
                let sc = self.ncc_score(cand, 1);
                if sc > best_fine_score {
                    best_fine_score = sc;
                    best_fine = cand;
                }
            }
            best_fine
        };

        for i in 0..self.hop_frames {
            let a = self.fade_in[i];
            let b = 1.0 - a;
            for c in 0..ch {
                let v = self.prev_tail[i * ch + c] * b + self.in_buf[(best + i) * ch + c] * a;
                self.out_buf
                    .push_back(v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
            }
        }

        let next_tail_start = (best + self.hop_frames) * ch;
        let next_tail_end = (best + self.window_frames) * ch;
        self.prev_tail
            .copy_from_slice(&self.in_buf[next_tail_start..next_tail_end]);

        let drop_frames = (self.nominal_pos.floor().max(0.0) as usize)
            .saturating_sub(self.search_delta + self.hop_frames);
        if drop_frames > 0 {
            let actual = drop_frames.min(avail);
            self.in_buf.drain(0..(actual * ch));
            self.nominal_pos -= actual as f64;
        }
    }
}

impl<S> Iterator for TimeStretchSource<S>
where
    S: Source<Item = i16>,
{
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        while self.out_buf.is_empty() && !self.finished {
            self.synthesize_hop();
        }
        self.out_buf.pop_front()
    }
}

impl<S> Source for TimeStretchSource<S>
where
    S: Source<Item = i16>,
{
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels as u16
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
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
/// sticky UI-wide speed cycling (`1×`, `1.5×`, `2×`) with pitch-preserving WSOLA,
/// waveform scrubbing, and zero auto-advance.
pub struct AudioPlayer {
    backend: Option<PlaybackBackend>,
    active: Option<ActiveClip>,
    playback_speed: f32,
    shared_speed: Arc<AtomicU32>,
    simulated_mode: bool,
}

impl AudioPlayer {
    pub fn new() -> Self {
        Self {
            backend: None,
            active: None,
            playback_speed: 1.0,
            shared_speed: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            simulated_mode: false,
        }
    }

    #[cfg(test)]
    pub fn new_simulated_for_test() -> Self {
        Self {
            backend: None,
            active: None,
            playback_speed: 1.0,
            shared_speed: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            simulated_mode: true,
        }
    }

    pub fn playback_speed(&self) -> f32 {
        self.playback_speed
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
        paused: bool,
    ) -> Result<Option<rodio::Sink>, String> {
        if self.simulated_mode {
            return Ok(None);
        }
        self.shared_speed
            .store(self.playback_speed.to_bits(), Ordering::Relaxed);
        let handle = self.ensure_backend()?.clone();
        let sink = rodio::Sink::try_new(&handle)
            .map_err(|e| format!("Failed creating audio output sink: {e}"))?;
        let decoder = rodio::Decoder::new(Cursor::new(raw_bytes.to_vec()))
            .map_err(|e| format!("Failed decoding voice note audio: {e}"))?;
        if offset_ms > 0 {
            let skipped = decoder.skip_duration(Duration::from_millis(offset_ms));
            sink.append(TimeStretchSource::new(skipped, self.shared_speed.clone()));
        } else {
            sink.append(TimeStretchSource::new(decoder, self.shared_speed.clone()));
        }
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

    /// Stops any active voice note immediately while preserving sticky playback speed.
    pub fn stop(&mut self) {
        if let Some(mut clip) = self.active.take() {
            if let Some(sink) = clip.sink.take() {
                sink.stop();
            }
        }
    }

    /// Toggles pause/resume if `audio_id` is active; otherwise stops any previous clip
    /// (single-player lockout) and starts `audio_id` from the beginning at `playback_speed`.
    pub fn play_or_toggle(
        &mut self,
        audio_id: String,
        raw_bytes: Vec<u8>,
        duration_ms: u64,
    ) -> Result<(), String> {
        if let Some(mut existing) = self.active.take() {
            if existing.audio_id == audio_id {
                Self::advance_clip_position(&mut existing);
                existing.speed = self.playback_speed;
                self.shared_speed
                    .store(self.playback_speed.to_bits(), Ordering::Relaxed);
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
                        existing.sink = self.spawn_sink_at(&bytes, offset, false)?;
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

        let sink = self.spawn_sink_at(&raw_bytes, 0, false)?;
        self.active = Some(ActiveClip {
            audio_id,
            raw_bytes,
            sink,
            playing: true,
            position_ms: 0,
            duration_ms,
            speed: self.playback_speed,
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

    /// Cycles sticky UI-wide playback speed `1.0 -> 1.5 -> 2.0 -> 1.0`, updating any active clip live.
    pub fn cycle_speed(&mut self) {
        let next = if (self.playback_speed - 1.0).abs() < 0.05 {
            1.5
        } else if (self.playback_speed - 1.5).abs() < 0.05 {
            2.0
        } else {
            1.0
        };
        self.playback_speed = next;
        self.shared_speed.store(next.to_bits(), Ordering::Relaxed);
        if let Some(ref mut clip) = self.active {
            Self::advance_clip_position(clip);
            clip.speed = next;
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
                Self::advance_clip_position(&mut clip);
                let eff_dur = duration_ms.max(clip.duration_ms);
                let target_ms = ((eff_dur as f64) * (frac as f64)).round() as u64;
                let was_playing = clip.playing;
                if let Some(old_sink) = clip.sink.take() {
                    old_sink.stop();
                }
                let bytes = raw_bytes_opt.unwrap_or_else(|| clip.raw_bytes.clone());
                clip.sink = self.spawn_sink_at(&bytes, target_ms, !was_playing)?;
                clip.raw_bytes = bytes;
                clip.speed = self.playback_speed;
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
        let sink = self.spawn_sink_at(&bytes, target_ms, false)?;
        self.active = Some(ActiveClip {
            audio_id,
            raw_bytes: bytes,
            sink,
            playing: true,
            position_ms: target_ms,
            duration_ms,
            speed: self.playback_speed,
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

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn synth_harmonic_tone(sample_rate: u32, secs: f32, f0_hz: f32) -> Vec<i16> {
        let total = (sample_rate as f32 * secs).round() as usize;
        (0..total)
            .map(|i| {
                let t = (i as f32) / (sample_rate as f32);
                let w = 2.0 * std::f32::consts::PI * f0_hz * t;
                let s = w.sin() + 0.4 * (2.0 * w).sin() + 0.2 * (3.0 * w).sin();
                (s * 9_000.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16
            })
            .collect()
    }

    fn measure_dominant_freq_hz(samples: &[i16], sample_rate: u32, min_hz: f32, max_hz: f32) -> f32 {
        let slice = if samples.len() > 8_000 {
            &samples[1_000..(samples.len() - 1_000)]
        } else {
            samples
        };
        let n = slice.len() as f32;
        let mut best_hz = min_hz;
        let mut best_mag = -1.0f32;
        let mut hz = min_hz;
        while hz <= max_hz {
            let coeff = 2.0 * (2.0 * std::f32::consts::PI * hz / (sample_rate as f32)).cos();
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            for &x in slice {
                let s0 = (x as f32) + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let mag = (s1 * s1 + s2 * s2 - coeff * s1 * s2) / (n * n).max(1.0);
            if mag > best_mag {
                best_mag = mag;
                best_hz = hz;
            }
            hz += 0.5;
        }
        best_hz
    }

    #[test]
    fn wsola_preserves_pitch_across_speeds_and_is_bit_exact_at_unity() {
        let sr = 16_000;
        let input = synth_harmonic_tone(sr, 2.0, 220.0);

        // 1.0x bit-exact
        let speed_1x = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let out_1x: Vec<i16> =
            TimeStretchSource::new(SamplesBuffer::new(1, sr, input.clone()), speed_1x).collect();
        assert_eq!(out_1x.len(), input.len());
        let max_diff = out_1x
            .iter()
            .zip(input.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap_or(0);
        assert_eq!(max_diff, 0);

        // 1.5x length & pitch (~220 Hz, not 330 Hz)
        let speed_15x = Arc::new(AtomicU32::new(1.5f32.to_bits()));
        let out_15x: Vec<i16> =
            TimeStretchSource::new(SamplesBuffer::new(1, sr, input.clone()), speed_15x).collect();
        let expected_15x = (input.len() as f32) / 1.5;
        assert!(
            ((out_15x.len() as f32 - expected_15x).abs() / expected_15x) < 0.06,
            "1.5x length {} out of +/-6% tolerance vs {}",
            out_15x.len(),
            expected_15x
        );
        let pitch_15x = measure_dominant_freq_hz(&out_15x, sr, 100.0, 600.0);
        assert!(
            (pitch_15x - 220.0).abs() <= 5.0,
            "1.5x shifted pitch unexpectedly to {pitch_15x} Hz (expected ~220 Hz)"
        );

        // 2.0x length & pitch (~220 Hz, not 440 Hz)
        let speed_2x = Arc::new(AtomicU32::new(2.0f32.to_bits()));
        let out_2x: Vec<i16> =
            TimeStretchSource::new(SamplesBuffer::new(1, sr, input.clone()), speed_2x).collect();
        let expected_2x = (input.len() as f32) / 2.0;
        assert!(
            ((out_2x.len() as f32 - expected_2x).abs() / expected_2x) < 0.06,
            "2.0x length {} out of +/-6% tolerance vs {}",
            out_2x.len(),
            expected_2x
        );
        let pitch_2x = measure_dominant_freq_hz(&out_2x, sr, 100.0, 600.0);
        assert!(
            (pitch_2x - 220.0).abs() <= 5.0,
            "2.0x shifted pitch unexpectedly to {pitch_2x} Hz (expected ~220 Hz)"
        );

        // Live mid-stream switch 1.0x -> 2.0x
        let dyn_speed = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let mut src = TimeStretchSource::new(SamplesBuffer::new(1, sr, input.clone()), dyn_speed.clone());
        let mut dyn_out = Vec::new();
        for _ in 0..(sr as usize) {
            if let Some(s) = src.next() {
                dyn_out.push(s);
            }
        }
        dyn_speed.store(2.0f32.to_bits(), Ordering::Relaxed);
        dyn_out.extend(src);
        let expected_dyn = (sr as f32) + ((sr as f32) / 2.0);
        assert!(
            ((dyn_out.len() as f32 - expected_dyn).abs() / expected_dyn) < 0.06,
            "dynamic 1x->2x length {} out of tolerance vs {}",
            dyn_out.len(),
            expected_dyn
        );
        let pitch_dyn = measure_dominant_freq_hz(&dyn_out, sr, 100.0, 600.0);
        assert!(
            (pitch_dyn - 220.0).abs() <= 5.0,
            "dynamic 1x->2x pitch {pitch_dyn} Hz drifted from 220 Hz"
        );

        // Edge cases: short clip (< window_frames) and silence
        let short = vec![100i16; 120];
        let short_out: Vec<i16> = TimeStretchSource::new(
            SamplesBuffer::new(1, sr, short.clone()),
            Arc::new(AtomicU32::new(1.5f32.to_bits())),
        )
        .collect();
        assert_eq!(short_out, short);

        let silence = vec![0i16; 16_000];
        let silence_out: Vec<i16> = TimeStretchSource::new(
            SamplesBuffer::new(1, sr, silence),
            Arc::new(AtomicU32::new(2.0f32.to_bits())),
        )
        .collect();
        assert!(!silence_out.is_empty());
        assert!(silence_out.iter().all(|&s| s == 0));
    }
}
