//! Song analysis (waveform peaks and beat/onset times from a decoded WAV) and the export's PCM processing
//! (EQ, normalize, volume, fades) for the phone, where there is no ffmpeg.

use rodio::Source;
use std::path::Path;

/// Decodes a WAV file to mono samples in -1..1. Returns the samples and the sample rate.
pub fn decode_wav(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let dec = rodio::Decoder::new(std::io::BufReader::new(file)).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let ch = (dec.channels() as usize).max(1);
    let rate = dec.sample_rate();
    let mut mono = Vec::new();
    let (mut acc, mut k) = (0.0f32, 0);
    for s in dec {
        acc += s as f32 / 32768.0;
        k += 1;
        if k == ch {
            mono.push(acc / ch as f32);
            acc = 0.0;
            k = 0;
        }
    }
    Ok((mono, rate))
}

/// Loudest sample per `window_s` seconds, normalized so the loudest window is 1.
pub fn peaks(mono: &[f32], rate: u32, window_s: f64) -> Vec<f32> {
    let per = ((rate as f64 * window_s) as usize).max(1);
    let out: Vec<f32> = mono.chunks(per).map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs()))).collect();
    let max = out.iter().copied().fold(0.01, f32::max);
    out.into_iter().map(|p| p / max).collect()
}

/// Shortest time between two onsets, in seconds.
const MIN_GAP_S: f64 = 0.25;

/// Onset times in seconds, from rises in short-time energy (energy flux) above a moving threshold.
pub fn onsets(mono: &[f32], rate: u32) -> Vec<f64> {
    let hop = (rate as usize / 100).max(1);
    let win = hop * 2;
    if mono.len() < win {
        return Vec::new();
    }
    // log energy per frame, so quiet and loud passages count alike
    let frames = (mono.len() - win) / hop + 1;
    let energy: Vec<f32> = (0..frames)
        .map(|i| {
            let w = &mono[i * hop..i * hop + win];
            (1.0 + 1000.0 * w.iter().map(|s| s * s).sum::<f32>() / win as f32).ln()
        })
        .collect();
    let flux: Vec<f32> = (0..frames).map(|i| if i == 0 { 0.0 } else { (energy[i] - energy[i - 1]).max(0.0) }).collect();

    // threshold: local mean over about one second, plus a floor tied to the strongest rises
    let mut sorted = flux.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() * 95 / 100] * 0.25 + 1e-3;
    let half = 50;
    let mut prefix = vec![0.0f64; frames + 1];
    for i in 0..frames {
        prefix[i + 1] = prefix[i] + flux[i] as f64;
    }

    let mut out: Vec<(f64, f32)> = Vec::new();
    for i in 1..frames {
        let (a, b) = (i.saturating_sub(half), (i + half + 1).min(frames));
        let mean = ((prefix[b] - prefix[a]) / (b - a) as f64) as f32;
        let f = flux[i];
        if f <= mean * 1.5 + floor {
            continue;
        }
        let lo = i.saturating_sub(2);
        let hi = (i + 3).min(frames);
        if flux[lo..hi].iter().any(|&g| g > f) {
            continue;
        }
        // the rise lands in the second half of the window that first contains it
        let t = (i * hop + hop) as f64 / rate as f64;
        match out.last_mut() {
            Some(last) if t - last.0 < MIN_GAP_S => {
                if f > last.1 {
                    *last = (t, f);
                }
            }
            _ => out.push((t, f)),
        }
    }
    out.into_iter().map(|o| o.0).collect()
}

/// The three EQ bands: (centre / corner Hz, Q). Desktop exports use the same values in ffmpeg's
/// `bass` / `equalizer` / `treble`, which are the same RBJ cookbook filters.
pub const EQ_BANDS: [(f64, f64); 3] = [(100.0, 0.707), (1000.0, 1.0), (8000.0, 0.707)];
/// Peak level `normalize` brings the song to (-1 dBFS).
pub const NORM_PEAK: f32 = 0.891;
/// Normalize never boosts more than this (+24 dB), so near-silence stays quiet.
const NORM_MAX_GAIN: f32 = 16.0;

/// One RBJ cookbook biquad (transposed direct form II, f64 state).
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    /// Band `k` of `EQ_BANDS` (0 low shelf, 1 peak, 2 high shelf) at `gain_db`.
    fn band(k: usize, rate: u32, gain_db: f32) -> Biquad {
        let (f0, q) = EQ_BANDS[k];
        let f0 = f0.min(rate as f64 * 0.45);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w = 2.0 * std::f64::consts::PI * f0 / rate as f64;
        let (cw, alpha) = (w.cos(), w.sin() / (2.0 * q));
        let sa = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match k {
            0 => (
                a * ((a + 1.0) - (a - 1.0) * cw + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                a * ((a + 1.0) - (a - 1.0) * cw - sa),
                (a + 1.0) + (a - 1.0) * cw + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                (a + 1.0) + (a - 1.0) * cw - sa,
            ),
            1 => (1.0 + alpha * a, -2.0 * cw, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cw, 1.0 - alpha / a),
            _ => (
                a * ((a + 1.0) + (a - 1.0) * cw + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                a * ((a + 1.0) + (a - 1.0) * cw - sa),
                (a + 1.0) - (a - 1.0) * cw + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cw),
                (a + 1.0) - (a - 1.0) * cw - sa,
            ),
        };
        Biquad { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0], z: [0.0; 2] }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Song processing before the encoder: 3-band EQ, then a gain (normalize x volume). Fades are applied on
/// the output timeline with `fade_gain`, as they depend on where the song sits in the export.
pub struct Processor {
    ch: usize,
    /// Per channel, only the bands with a non-zero gain.
    eq: Vec<Vec<Biquad>>,
    gain: f32,
}

impl Processor {
    /// EQ from `eq_db` (low, mid, high) and a plain `gain` factor, for interleaved audio with `ch` channels.
    pub fn new(eq_db: [f32; 3], gain: f32, rate: u32, ch: usize) -> Processor {
        let bands: Vec<Biquad> = (0..3).filter(|&k| eq_db[k] != 0.0).map(|k| Biquad::band(k, rate.max(1), eq_db[k])).collect();
        Processor { ch: ch.max(1), eq: vec![bands; ch.max(1)], gain }
    }

    /// Processes interleaved samples in place, clipped to -1..1. Returns the loudest absolute sample after the EQ
    /// and before the gain, for a normalize pre-pass.
    pub fn run(&mut self, buf: &mut [f32]) -> f32 {
        let mut peak = 0.0f32;
        for frame in buf.chunks_exact_mut(self.ch) {
            for (s, bands) in frame.iter_mut().zip(&mut self.eq) {
                let mut x = *s as f64;
                for b in bands.iter_mut() {
                    x = b.run(x);
                }
                peak = peak.max(x.abs() as f32);
                *s = (x as f32 * self.gain).clamp(-1.0, 1.0);
            }
        }
        peak
    }
}

/// The gain that brings a song whose loudest sample (after the EQ) is `peak` to `NORM_PEAK`.
pub fn normalize_gain(peak: f32) -> f32 {
    if peak > 1e-6 { (NORM_PEAK / peak).min(NORM_MAX_GAIN) } else { 1.0 }
}

/// Fade factor at `t` seconds into an output of `total` seconds: linear in over `fade_in`, out over the last
/// `fade_out` (the same curve as ffmpeg's `afade`).
pub fn fade_gain(t: f64, total: f64, fade_in: f64, fade_out: f64) -> f32 {
    let a = if fade_in > 0.0 { (t / fade_in).clamp(0.0, 1.0) } else { 1.0 };
    let b = if fade_out > 0.0 { (1.0 - (t - (total - fade_out).max(0.0)) / fade_out).clamp(0.0, 1.0) } else { 1.0 };
    (a * b) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f64, secs: f64, amp: f32) -> Vec<f32> {
        (0..(rate as f64 * secs) as usize).map(|i| amp * (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin() as f32).collect()
    }

    /// RMS of the second half, after the filter settled.
    fn rms(x: &[f32]) -> f32 {
        let h = &x[x.len() / 2..];
        (h.iter().map(|s| s * s).sum::<f32>() / h.len() as f32).sqrt()
    }

    #[test]
    fn gain_scales_and_clips() {
        let mut x = vec![0.25, -0.5, 0.75];
        let peak = Processor::new([0.0; 3], 2.0, 44100, 1).run(&mut x);
        assert_eq!(peak, 0.75);
        assert_eq!(x, vec![0.5, -1.0, 1.0]);
    }

    #[test]
    fn eq_boosts_and_cuts_its_band() {
        let rate = 44100;
        let db = |x: f32, y: f32| 20.0 * (y / x).log10();
        for (hz, eq, band) in [(60.0, [6.0, 0.0, 0.0], 0), (1000.0, [0.0, 6.0, 0.0], 1), (14000.0, [0.0, 0.0, 6.0], 2)] {
            let clean = sine(rate, hz, 1.0, 0.1);
            let mut up = clean.clone();
            Processor::new(eq, 1.0, rate, 1).run(&mut up);
            let g = db(rms(&clean), rms(&up));
            assert!((g - 6.0).abs() < 1.0, "band {band}: {g} dB");
            let mut down = clean.clone();
            Processor::new(eq.map(|v| -v), 1.0, rate, 1).run(&mut down);
            assert!((db(rms(&clean), rms(&down)) + 6.0).abs() < 1.0, "band {band} cut");
        }
        // a 1 kHz tone barely moves under the shelves
        let clean = sine(rate, 1000.0, 1.0, 0.1);
        let mut x = clean.clone();
        Processor::new([12.0, 0.0, 12.0], 1.0, rate, 1).run(&mut x);
        assert!(db(rms(&clean), rms(&x)).abs() < 1.5);
    }

    #[test]
    fn stereo_channels_are_filtered_apart() {
        let mut x: Vec<f32> = sine(44100, 100.0, 0.5, 0.2).into_iter().flat_map(|s| [s, 0.0]).collect();
        Processor::new([6.0, 0.0, 0.0], 1.0, 44100, 2).run(&mut x);
        assert!(x.iter().skip(1).step_by(2).all(|&s| s == 0.0));
    }

    #[test]
    fn normalize_reaches_the_target_peak() {
        let mut x = sine(44100, 440.0, 0.5, 0.2);
        let peak = Processor::new([0.0; 3], 1.0, 44100, 1).run(&mut x.clone());
        let g = normalize_gain(peak);
        Processor::new([0.0; 3], g, 44100, 1).run(&mut x);
        let out = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((out - NORM_PEAK).abs() < 1e-3, "{out}");
        assert_eq!(normalize_gain(0.0), 1.0);
        assert_eq!(normalize_gain(1e-3), 16.0);
    }

    #[test]
    fn fades_follow_afade() {
        assert_eq!(fade_gain(0.0, 10.0, 0.8, 1.2), 0.0);
        assert!((fade_gain(0.4, 10.0, 0.8, 1.2) - 0.5).abs() < 1e-6);
        assert_eq!(fade_gain(5.0, 10.0, 0.8, 1.2), 1.0);
        assert!((fade_gain(9.4, 10.0, 0.8, 1.2) - 0.5).abs() < 1e-6);
        assert!(fade_gain(10.0, 10.0, 0.8, 1.2) < 1e-6);
        assert_eq!(fade_gain(0.0, 10.0, 0.0, 0.0), 1.0);
        assert_eq!(fade_gain(10.0, 10.0, 0.0, 0.0), 1.0);
    }

    fn clicks(rate: u32, secs: f64, every: f64) -> (Vec<f32>, Vec<f64>) {
        let n = (rate as f64 * secs) as usize;
        let mut x: Vec<f32> = (0..n).map(|i| ((i as f32 * 12.9898).sin() * 43758.547).fract() * 0.01).collect();
        let mut at = Vec::new();
        let mut c = every;
        while c < secs - 0.1 {
            let s0 = (c * rate as f64) as usize;
            for k in 0..(rate as usize / 100) {
                let env = (-(k as f32) / (rate as f32 * 0.002)).exp();
                x[s0 + k] += 0.8 * env * (k as f32 * 2.0 * std::f32::consts::PI * 1500.0 / rate as f32).sin();
            }
            at.push(c);
            c += every;
        }
        (x, at)
    }

    #[test]
    fn finds_clicks() {
        let rate = 44100;
        let (x, at) = clicks(rate, 6.0, 0.5);
        let found = onsets(&x, rate);
        assert_eq!(found.len(), at.len(), "{found:?}");
        for (f, a) in found.iter().zip(&at) {
            assert!((f - a).abs() < 0.03, "{f} vs {a}");
        }
    }

    #[test]
    fn silence_has_no_onsets() {
        assert!(onsets(&vec![0.0; 44100 * 2], 44100).is_empty());
        assert!(onsets(&[0.1; 10], 44100).is_empty());
    }

    #[test]
    fn peaks_are_normalized() {
        let x = [0.1, -0.5, 0.2, 0.25, 0.0, -0.1];
        assert_eq!(peaks(&x, 2, 1.0), vec![1.0, 0.5, 0.2]);
    }
}
