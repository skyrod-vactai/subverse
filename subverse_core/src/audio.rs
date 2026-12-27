use flacenc::component::BitRepr;
use flacenc::error::Verify;

pub const VOICE_NOTE_SAMPLE_RATE: u32 = 16_000;
pub const VOICE_WAVEFORM_BARS: usize = 48;

/// Downsamples or resamples mono `i16` audio via linear interpolation to `16_000` Hz.
pub fn resample_to_16khz_mono(samples: &[i16], src_rate: u32) -> (u32, Vec<i16>) {
    if samples.is_empty() || src_rate == 0 {
        return (VOICE_NOTE_SAMPLE_RATE, Vec::new());
    }
    if src_rate == VOICE_NOTE_SAMPLE_RATE || src_rate == 24_000 {
        return (src_rate, samples.to_vec());
    }
    let ratio = src_rate as f64 / VOICE_NOTE_SAMPLE_RATE as f64;
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let idx = (pos.floor() as usize).min(samples.len() - 1);
        let next = (idx + 1).min(samples.len() - 1);
        let frac = pos - (idx as f64);
        let a = samples[idx] as f64;
        let b = samples[next] as f64;
        let interp = (a + (b - a) * frac).round().clamp(-32768.0, 32767.0) as i16;
        out.push(interp);
    }
    (VOICE_NOTE_SAMPLE_RATE, out)
}

/// Computes `num_bars` peak-normalized amplitude bars in `0..=100`.
pub fn compute_waveform_bars(samples: &[i16], num_bars: usize) -> Vec<u8> {
    let bars = num_bars.max(1);
    if samples.is_empty() {
        return vec![4; bars];
    }
    let mut peaks = Vec::with_capacity(bars);
    let mut global_peak: f32 = 0.0;
    for bar in 0..bars {
        let start = bar * samples.len() / bars;
        let end = ((bar + 1) * samples.len() / bars).max(start + 1).min(samples.len());
        let mut peak: f32 = 0.0;
        let mut sum_sq: f64 = 0.0;
        for &s in &samples[start..end] {
            let v = (s as f32).abs();
            if v > peak {
                peak = v;
            }
            sum_sq += (v as f64) * (v as f64);
        }
        let rms = (sum_sq / ((end - start).max(1) as f64)).sqrt() as f32;
        let level = (rms * 0.7 + peak * 0.3).max(0.0);
        if level > global_peak {
            global_peak = level;
        }
        peaks.push(level);
    }
    if global_peak < 32.0 {
        return vec![6; bars];
    }
    peaks
        .into_iter()
        .map(|p| ((p / global_peak) * 94.0).round().clamp(6.0, 100.0) as u8)
        .collect()
}

/// Encodes mono `i16` PCM samples to pure-Rust lossless FLAC (`audio/flac`),
/// returning `(flac_bytes, waveform_bars_48, duration_ms)`.
pub fn encode_mono_i16_to_flac(
    samples_i16: &[i16],
    sample_rate: u32,
) -> Result<(Vec<u8>, Vec<u8>, u64), String> {
    if samples_i16.is_empty() {
        return Err("Recorded audio is empty.".to_string());
    }
    let (target_rate, resampled) = resample_to_16khz_mono(samples_i16, sample_rate);
    if resampled.is_empty() {
        return Err("Recorded audio is empty after resampling.".to_string());
    }

    let duration_ms = ((resampled.len() as u64) * 1000) / (target_rate as u64).max(1);
    let waveform = compute_waveform_bars(&resampled, VOICE_WAVEFORM_BARS);

    let samples_i32: Vec<i32> = resampled.iter().map(|&s| s as i32).collect();
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| format!("FLAC config error: {e:?}"))?;
    let source =
        flacenc::source::MemSource::from_samples(&samples_i32, 1, 16, target_rate as usize);
    let flac_stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("FLAC encode failed: {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    flac_stream
        .write(&mut sink)
        .map_err(|e| format!("FLAC write failed: {e:?}"))?;

    Ok((sink.as_slice().to_vec(), waveform, duration_ms.max(1)))
}
