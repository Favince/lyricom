//! Song analysis: waveform peaks and beat/onset times from a decoded WAV.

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

#[cfg(test)]
mod tests {
    use super::*;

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
