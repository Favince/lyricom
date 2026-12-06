//! Auto sync: lines up pasted lyrics with the song, offline, using OpenAI Whisper run on the CPU
//! by candle. Steps: decode the song to 16 kHz mono, log-mel spectrogram, transcribe 30 s windows
//! with timestamp tokens, then a fuzzy monotonic word alignment gives each lyric line a start time.
//!
//! Models come from the official OpenAI repos on Hugging Face and are only downloaded on request.

use crate::convert::{fmt_stamp, normalize_lrc, strip_stamp};
use candle_core::{Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as wh, Config, audio};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokenizers::Tokenizer;

/// A Whisper model the user can download.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelSpec {
    /// Suffix of the Hugging Face repo `openai/whisper-<name>`.
    pub name: &'static str,
    /// Size of the three files together, in bytes (float32 weights as published by OpenAI).
    pub bytes: u64,
    pub english_only: bool,
}

pub const MODELS: [ModelSpec; 6] = [
    ModelSpec { name: "tiny.en", bytes: 153_467_752, english_only: true },
    ModelSpec { name: "tiny", bytes: 153_544_121, english_only: false },
    ModelSpec { name: "base.en", bytes: 292_809_504, english_only: true },
    ModelSpec { name: "base", bytes: 292_886_385, english_only: false },
    ModelSpec { name: "small.en", bytes: 969_399_630, english_only: true },
    ModelSpec { name: "small", bytes: 969_477_513, english_only: false },
];

/// Files of a model, in download order (the weights last, so their presence means "installed").
const FILES: [&str; 3] = ["config.json", "tokenizer.json", "model.safetensors"];

/// Languages offered in the picker: (Whisper code, name). `None` code means auto-detect.
pub const LANGUAGES: [(Option<&str>, &str); 8] = [
    (None, "Auto-detect"),
    (Some("en"), "English"),
    (Some("id"), "Indonesian"),
    (Some("ms"), "Malay"),
    (Some("es"), "Spanish"),
    (Some("pt"), "Portuguese"),
    (Some("ja"), "Japanese"),
    (Some("ko"), "Korean"),
];

/// Every language code Whisper knows, for auto-detection.
const ALL_LANGUAGES: [&str; 99] = [
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it", "id", "hi", "fi", "vi", "he", "uk",
    "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn",
    "sr", "az", "sl", "kn", "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si", "km", "sn",
    "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo", "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my",
    "bo", "tl", "mg", "as", "tt", "haw", "ln", "ha", "ba", "jw", "su",
];

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl ModelSpec {
    pub fn by_name(name: &str) -> Option<ModelSpec> {
        MODELS.iter().copied().find(|m| m.name == name)
    }

    pub fn repo(&self) -> String {
        format!("openai/whisper-{}", self.name)
    }

    /// Download size rounded to megabytes, for the picker.
    pub fn size_mb(&self) -> u64 {
        (self.bytes + 500_000) / 1_000_000
    }

    /// `<data_dir>/models/whisper-<name>/`
    pub fn dir(&self, data_dir: &Path) -> PathBuf {
        data_dir.join("models").join(format!("whisper-{}", self.name))
    }

    pub fn installed(&self, data_dir: &Path) -> bool {
        let dir = self.dir(data_dir);
        FILES.iter().all(|f| dir.join(f).is_file())
    }

    pub fn delete(&self, data_dir: &Path) -> Result<(), String> {
        let dir = self.dir(data_dir);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
        }
        Ok(())
    }
}

/// Shared state of a model download: bytes so far, and a cancel flag the UI sets.
#[derive(Default)]
pub struct Download {
    pub done: AtomicU64,
    pub cancel: AtomicBool,
}

/// Largest file we accept from the model repo, against a broken or hostile response.
const MAX_FILE_BYTES: u64 = 1_500_000_000;

/// Downloads a model into `spec.dir(data_dir)`, verifying each file. Writes `*.part` files first
/// and only renames them once everything checked out, so a cancelled download leaves nothing behind.
pub fn download(spec: ModelSpec, data_dir: &Path, state: &Download) -> Result<(), String> {
    let dir = spec.dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let parts: Vec<PathBuf> = FILES.iter().map(|f| dir.join(format!("{f}.part"))).collect();
    let result = (|| {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(60)).build();
        for (file, part) in FILES.iter().zip(&parts) {
            let url = format!("https://huggingface.co/{}/resolve/main/{file}", spec.repo());
            let mut out = std::io::BufWriter::new(std::fs::File::create(part).map_err(err)?);
            let mut buf = vec![0u8; 1 << 16];
            let (mut written, mut expected, mut retries) = (0u64, None::<u64>, 0);
            // a dropped connection (common on phones) resumes where it stopped, a few times
            'attempt: loop {
                let mut req = agent.get(&url).set("User-Agent", concat!("Lyricom/", env!("CARGO_PKG_VERSION")));
                if written > 0 {
                    req = req.set("Range", &format!("bytes={written}-"));
                }
                let resp = req.call().map_err(|e| match e {
                    ureq::Error::Status(code, _) => format!("Hugging Face returned HTTP {code} for {file}."),
                    ureq::Error::Transport(_) => "Could not reach Hugging Face. Check your internet connection.".to_string(),
                })?;
                let len: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
                if written == 0 {
                    expected = len;
                } else if resp.status() != 206 || len.zip(expected).is_some_and(|(l, e)| l + written != e) {
                    return Err(format!("The download of {file} was interrupted."));
                }
                if expected.is_some_and(|n| n > MAX_FILE_BYTES) {
                    return Err(format!("{file} is unexpectedly large."));
                }
                let mut reader = resp.into_reader().take(MAX_FILE_BYTES + 1 - written);
                loop {
                    if state.cancel.load(Ordering::Relaxed) {
                        return Err("Download cancelled.".into());
                    }
                    let n = match reader.read(&mut buf) {
                        Ok(n) => n,
                        Err(_) if retries < 3 && expected.is_some() => {
                            retries += 1;
                            continue 'attempt;
                        }
                        Err(_) => return Err(format!("The download of {file} was interrupted.")),
                    };
                    if n == 0 {
                        break 'attempt;
                    }
                    out.write_all(&buf[..n]).map_err(|e| format!("Could not write the model: {e}"))?;
                    written += n as u64;
                    state.done.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
            out.flush().map_err(|e| format!("Could not write the model: {e}"))?;
            if expected.is_some_and(|n| n != written) || written > MAX_FILE_BYTES {
                return Err(format!("{file} arrived incomplete. Try again."));
            }
        }
        serde_json::from_str::<Config>(&std::fs::read_to_string(&parts[0]).map_err(err)?)
            .map_err(|_| "The model's config.json is not a Whisper config.".to_string())?;
        Tokenizer::from_file(&parts[1]).map_err(|_| "The model's tokenizer.json could not be read.".to_string())?;
        check_safetensors(&parts[2])?;
        for (file, part) in FILES.iter().zip(&parts) {
            std::fs::rename(part, dir.join(file)).map_err(err)?;
        }
        Ok(())
    })();
    if result.is_err() {
        for p in &parts {
            let _ = std::fs::remove_file(p);
        }
        if std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_none()) {
            let _ = std::fs::remove_dir(&dir);
        }
    }
    result
}

/// Checks that a .safetensors file is complete: its JSON header parses and the tensor data it
/// describes ends exactly at the end of the file.
pub fn check_safetensors(path: &Path) -> Result<(), String> {
    let bad = || format!("{} is not a complete model file.", path.file_name().unwrap_or_default().to_string_lossy());
    let mut f = std::fs::File::open(path).map_err(err)?;
    let len = f.metadata().map_err(err)?.len();
    let mut n = [0u8; 8];
    f.read_exact(&mut n).map_err(|_| bad())?;
    let n = u64::from_le_bytes(n);
    if n > 100_000_000 || 8 + n > len {
        return Err(bad());
    }
    let mut header = vec![0u8; n as usize];
    f.read_exact(&mut header).map_err(|_| bad())?;
    let header: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&header).map_err(|_| bad())?;
    let mut end = 0u64;
    for (name, t) in &header {
        if name == "__metadata__" {
            continue;
        }
        let off = t.get("data_offsets").and_then(|o| o.as_array()).ok_or_else(bad)?;
        end = end.max(off.get(1).and_then(|v| v.as_u64()).ok_or_else(bad)?);
    }
    if header.is_empty() || 8 + n + end != len {
        return Err(bad());
    }
    Ok(())
}

// ---- audio ----

/// Resamples mono audio with a windowed-sinc low-pass filter (Blackman window).
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    use rayon::prelude::*;
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let cutoff = ratio.min(1.0) * 0.94;
    let half = 16.0 / ratio.min(1.0);
    let n_out = (x.len() as f64 * ratio).floor() as usize;
    (0..n_out)
        .into_par_iter()
        .map(|n| {
            let t = n as f64 / ratio;
            let lo = (t - half).ceil().max(0.0) as usize;
            let hi = ((t + half).floor() as usize).min(x.len() - 1);
            let (mut acc, mut wsum) = (0.0f64, 0.0f64);
            for (k, &s) in x.iter().enumerate().take(hi + 1).skip(lo) {
                let d = t - k as f64;
                let arg = std::f64::consts::PI * cutoff * d;
                let sinc = if arg.abs() < 1e-9 { 1.0 } else { arg.sin() / arg };
                let p = std::f64::consts::PI * (d / half + 1.0);
                let win = 0.42 - 0.5 * p.cos() + 0.08 * (2.0 * p).cos();
                let w = sinc * win;
                acc += w * s as f64;
                wsum += w;
            }
            if wsum.abs() > 1e-9 { (acc / wsum) as f32 } else { 0.0 }
        })
        .collect()
}

/// The mel filter bank Whisper was trained with: librosa.filters.mel(sr=16000, n_fft=400,
/// n_mels) with the Slaney mel scale and Slaney area normalisation. Row-major, n_mels x 201.
pub fn mel_filters(n_mels: usize) -> Vec<f32> {
    let sr = wh::SAMPLE_RATE as f64;
    let n_freq = wh::N_FFT / 2 + 1;
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = 6.4f64.ln() / 27.0;
    let hz_to_mel = |f: f64| if f >= min_log_hz { min_log_mel + (f / min_log_hz).ln() / logstep } else { f / f_sp };
    let mel_to_hz = |m: f64| if m >= min_log_mel { min_log_hz * (logstep * (m - min_log_mel)).exp() } else { f_sp * m };
    let (m_lo, m_hi) = (hz_to_mel(0.0), hz_to_mel(sr / 2.0));
    let mel_f: Vec<f64> = (0..n_mels + 2).map(|i| mel_to_hz(m_lo + (m_hi - m_lo) * i as f64 / (n_mels + 1) as f64)).collect();
    let fft_f: Vec<f64> = (0..n_freq).map(|k| k as f64 * sr / wh::N_FFT as f64).collect();
    let mut out = vec![0f32; n_mels * n_freq];
    for i in 0..n_mels {
        let enorm = 2.0 / (mel_f[i + 2] - mel_f[i]);
        for (k, &f) in fft_f.iter().enumerate() {
            let lower = (f - mel_f[i]) / (mel_f[i + 1] - mel_f[i]);
            let upper = (mel_f[i + 2] - f) / (mel_f[i + 2] - mel_f[i + 1]);
            out[i * n_freq + k] = (lower.min(upper).max(0.0) * enorm) as f32;
        }
    }
    out
}

// ---- transcription ----

/// Recognised text between two timestamps, in seconds from the start of the audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Where a job is, for the progress line.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Loading,
    Decoding,
    Mel,
    Language,
    Transcribing { window: usize, of: usize },
    Aligning,
}

impl Stage {
    pub fn label(&self) -> String {
        match self {
            Stage::Loading => "Loading the model\u{2026}".into(),
            Stage::Decoding => "Decoding the song\u{2026}".into(),
            Stage::Mel => "Computing the spectrogram\u{2026}".into(),
            Stage::Language => "Detecting the language\u{2026}".into(),
            Stage::Transcribing { window, of } => format!("Listening: window {window}/{of}"),
            Stage::Aligning => "Aligning the lines\u{2026}".into(),
        }
    }
}

/// Whisper's transformer with key/value caches, so each decoding step runs only the new token
/// (candle's whisper::model re-runs the whole token sequence every step, which is several times
/// slower on a phone). Same weights and names as the Hugging Face checkpoints.
mod net {
    use candle_core::{Device, Module, Result, Tensor};
    use candle_nn::{Conv1d, Conv1dConfig, LayerNorm, Linear, VarBuilder, linear, linear_no_bias};
    use candle_transformers::models::whisper::Config;

    fn layer_norm(n: usize, vb: VarBuilder) -> Result<LayerNorm> {
        Ok(LayerNorm::new(vb.get(n, "weight")?, vb.get(n, "bias")?, 1e-5))
    }

    struct Attn {
        q: Linear,
        k: Linear,
        v: Linear,
        out: Linear,
        heads: usize,
        cache: Option<(Tensor, Tensor)>,
    }

    impl Attn {
        fn load(n: usize, heads: usize, vb: VarBuilder) -> Result<Attn> {
            Ok(Attn {
                q: linear(n, n, vb.pp("q_proj"))?,
                k: linear_no_bias(n, n, vb.pp("k_proj"))?,
                v: linear(n, n, vb.pp("v_proj"))?,
                out: linear(n, n, vb.pp("out_proj"))?,
                heads,
                cache: None,
            })
        }

        fn heads(&self, x: &Tensor) -> Result<Tensor> {
            let (b, t, n) = x.dims3()?;
            x.reshape((b, t, self.heads, n / self.heads))?.transpose(1, 2)?.contiguous()
        }

        fn attend(&self, q: &Tensor, k: &Tensor, v: &Tensor, mask: Option<&Tensor>) -> Result<Tensor> {
            let (_, _, n) = q.dims3()?;
            let scale = ((n / self.heads) as f64).powf(-0.25);
            let q = (self.heads(q)? * scale)?;
            let k = (self.heads(k)? * scale)?.transpose(2, 3)?;
            let mut w = q.matmul(&k)?;
            if let Some(m) = mask {
                w = w.broadcast_add(m)?;
            }
            let w = candle_nn::ops::softmax_last_dim(&w)?;
            let y = w.matmul(&self.heads(v)?)?.transpose(1, 2)?.flatten_from(2)?;
            self.out.forward(&y)
        }

        /// Full self-attention without a mask (the encoder).
        fn full(&self, x: &Tensor) -> Result<Tensor> {
            self.attend(&self.q.forward(x)?, &self.k.forward(x)?, &self.v.forward(x)?, None)
        }

        /// Causal self-attention over the cached tokens plus the new ones in `x`.
        fn causal(&mut self, x: &Tensor) -> Result<Tensor> {
            let (k, v) = (self.k.forward(x)?, self.v.forward(x)?);
            let (k, v) = match &self.cache {
                Some((pk, pv)) => (Tensor::cat(&[pk, &k], 1)?, Tensor::cat(&[pv, &v], 1)?),
                None => (k, v),
            };
            let new = x.dim(1)?;
            let total = k.dim(1)?;
            let mask = if new > 1 {
                let past = total - new;
                let m: Vec<f32> =
                    (0..new).flat_map(|i| (0..total).map(move |j| if j > past + i { f32::NEG_INFINITY } else { 0.0 })).collect();
                Some(Tensor::from_vec(m, (new, total), x.device())?)
            } else {
                None
            };
            let y = self.attend(&self.q.forward(x)?, &k, &v, mask.as_ref())?;
            self.cache = Some((k, v));
            Ok(y)
        }

        /// Attention over the audio features; their keys and values are computed once per window.
        fn cross(&mut self, x: &Tensor, xa: &Tensor) -> Result<Tensor> {
            if self.cache.is_none() {
                self.cache = Some((self.k.forward(xa)?, self.v.forward(xa)?));
            }
            let (k, v) = self.cache.as_ref().expect("set above");
            self.attend(&self.q.forward(x)?, k, v, None)
        }
    }

    struct Block {
        attn: Attn,
        attn_ln: LayerNorm,
        cross: Option<(Attn, LayerNorm)>,
        fc1: Linear,
        fc2: Linear,
        mlp_ln: LayerNorm,
    }

    impl Block {
        fn load(n: usize, heads: usize, cross: bool, vb: VarBuilder) -> Result<Block> {
            Ok(Block {
                attn: Attn::load(n, heads, vb.pp("self_attn"))?,
                attn_ln: layer_norm(n, vb.pp("self_attn_layer_norm"))?,
                cross: if cross {
                    Some((Attn::load(n, heads, vb.pp("encoder_attn"))?, layer_norm(n, vb.pp("encoder_attn_layer_norm"))?))
                } else {
                    None
                },
                fc1: linear(n, n * 4, vb.pp("fc1"))?,
                fc2: linear(n * 4, n, vb.pp("fc2"))?,
                mlp_ln: layer_norm(n, vb.pp("final_layer_norm"))?,
            })
        }

        fn mlp(&self, x: Tensor) -> Result<Tensor> {
            let h = self.fc2.forward(&self.fc1.forward(&self.mlp_ln.forward(&x)?)?.gelu()?)?;
            x + h
        }
    }

    pub struct Net {
        conv1: Conv1d,
        conv2: Conv1d,
        enc_pos: Tensor,
        enc: Vec<Block>,
        enc_ln: LayerNorm,
        embed: Tensor,
        dec_pos: Tensor,
        dec: Vec<Block>,
        dec_ln: LayerNorm,
        /// Tokens in the decoder's self-attention cache.
        len: usize,
    }

    fn sinusoids(length: usize, channels: usize, dev: &Device) -> Result<Tensor> {
        let step = 10000f32.ln() / (channels / 2 - 1) as f32;
        let inv: Vec<f32> = (0..channels / 2).map(|i| (-(i as f32) * step).exp()).collect();
        let inv = Tensor::new(inv.as_slice(), dev)?.unsqueeze(0)?;
        let t = Tensor::arange(0u32, length as u32, dev)?.to_dtype(candle_core::DType::F32)?.unsqueeze(1)?;
        let s = t.broadcast_mul(&inv)?;
        Tensor::cat(&[s.sin()?, s.cos()?], 1)
    }

    impl Net {
        pub fn load(vb: VarBuilder, cfg: &Config) -> Result<Net> {
            let (e, d) = (vb.pp("model.encoder"), vb.pp("model.decoder"));
            let n = cfg.d_model;
            let conv = |vb: VarBuilder, cin: usize, stride: usize| -> Result<Conv1d> {
                let w = vb.get((n, cin, 3), "weight")?;
                let b = vb.get(n, "bias")?;
                Ok(Conv1d::new(w, Some(b), Conv1dConfig { padding: 1, stride, ..Default::default() }))
            };
            Ok(Net {
                conv1: conv(e.pp("conv1"), cfg.num_mel_bins, 1)?,
                conv2: conv(e.pp("conv2"), n, 2)?,
                enc_pos: sinusoids(cfg.max_source_positions, n, vb.device())?,
                enc: (0..cfg.encoder_layers)
                    .map(|i| Block::load(n, cfg.encoder_attention_heads, false, e.pp(format!("layers.{i}"))))
                    .collect::<Result<_>>()?,
                enc_ln: layer_norm(n, e.pp("layer_norm"))?,
                embed: d.get((cfg.vocab_size, n), "embed_tokens.weight")?,
                dec_pos: d.get((cfg.max_target_positions, n), "embed_positions.weight")?,
                dec: (0..cfg.decoder_layers)
                    .map(|i| Block::load(n, cfg.decoder_attention_heads, true, d.pp(format!("layers.{i}"))))
                    .collect::<Result<_>>()?,
                dec_ln: layer_norm(n, d.pp("layer_norm"))?,
                len: 0,
            })
        }

        /// Audio features of one (1, n_mels, 3000) mel window. Clears all decoder caches.
        pub fn encode(&mut self, mel: &Tensor) -> Result<Tensor> {
            let x = self.conv1.forward(mel)?.gelu()?;
            let x = self.conv2.forward(&x)?.gelu()?.transpose(1, 2)?;
            let mut x = x.broadcast_add(&self.enc_pos.narrow(0, 0, x.dim(1)?)?)?;
            for b in &self.enc {
                let a = b.attn.full(&b.attn_ln.forward(&x)?)?;
                x = b.mlp((x + a)?)?;
            }
            for b in &mut self.dec {
                b.attn.cache = None;
                if let Some((c, _)) = &mut b.cross {
                    c.cache = None;
                }
            }
            self.len = 0;
            self.enc_ln.forward(&x)
        }

        /// Forgets the decoded tokens (keeps the audio features' keys and values).
        pub fn restart(&mut self) {
            for b in &mut self.dec {
                b.attn.cache = None;
            }
            self.len = 0;
        }

        /// Feeds `tokens` after the cached ones; returns the logits at the given offsets into `tokens`.
        pub fn step(&mut self, tokens: &[u32], xa: &Tensor, rows: &[usize]) -> Result<Vec<Vec<f32>>> {
            let dev = xa.device();
            let ids = Tensor::new(tokens, dev)?;
            let mut x = self.embed.index_select(&ids, 0)?.broadcast_add(&self.dec_pos.narrow(0, self.len, tokens.len())?)?.unsqueeze(0)?;
            for b in &mut self.dec {
                let a = b.attn.causal(&b.attn_ln.forward(&x)?)?;
                x = (x + a)?;
                if let Some((c, ln)) = &mut b.cross {
                    let a = c.cross(&ln.forward(&x)?, xa)?;
                    x = (x + a)?;
                }
                x = b.mlp(x)?;
            }
            self.len += tokens.len();
            let h = self.dec_ln.forward(&x)?.squeeze(0)?;
            rows.iter().map(|&r| h.narrow(0, r, 1)?.matmul(&self.embed.t()?)?.squeeze(0)?.to_vec1::<f32>()).collect()
        }
    }
}

struct Decoded {
    tokens: Vec<u32>,
    avg_logprob: f64,
    no_speech_prob: f64,
    hit_limit: bool,
}

/// A loaded Whisper model with its tokenizer and special token ids.
pub struct Transcriber {
    net: net::Net,
    cfg: Config,
    tok: Tokenizer,
    filters: Vec<f32>,
    english_only: bool,
    sot: u32,
    eot: u32,
    transcribe: Option<u32>,
    ts_begin: u32,
    no_speech: Option<u32>,
    space: Option<u32>,
    /// Logit offsets applied every step: -inf for suppressed tokens.
    suppress: Vec<f32>,
    rng: u64,
}

fn softmax_log(logits: &[f32]) -> Vec<f32> {
    let m = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let lse = m + logits.iter().map(|&l| (l - m).exp()).sum::<f32>().ln();
    logits.iter().map(|&l| l - lse).collect()
}

impl Transcriber {
    pub fn load(dir: &Path, english_only: bool) -> Result<Transcriber, String> {
        let cfg: Config = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).map_err(err)?)
            .map_err(|_| "The model's config.json is not a Whisper config.".to_string())?;
        let tok = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|_| "The model's tokenizer could not be read.".to_string())?;
        let id = |t: &str| tok.token_to_id(t);
        let need = |t: &str| id(t).ok_or_else(|| format!("The tokenizer has no {t} token."));
        let (sot, eot, no_ts) = (need(wh::SOT_TOKEN)?, need(wh::EOT_TOKEN)?, need(wh::NO_TIMESTAMPS_TOKEN)?);
        let ts_begin = no_ts + 1;
        if ts_begin as usize + 1501 > cfg.vocab_size {
            return Err("This model has no timestamp tokens.".into());
        }
        let mut suppress = vec![0f32; cfg.vocab_size];
        for &t in &cfg.suppress_tokens {
            if let Some(s) = suppress.get_mut(t as usize) {
                *s = f32::NEG_INFINITY;
            }
        }
        // special tokens (start, languages, tasks, no-speech, no-timestamps) are never sampled
        for s in &mut suppress[eot as usize + 1..ts_begin as usize] {
            *s = f32::NEG_INFINITY;
        }
        // SAFETY: the weights file is only read, and nothing else writes it while it is mapped
        // (downloads write a .part file and rename it into place).
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], wh::DTYPE, &Device::Cpu) }.map_err(err)?;
        let filters = mel_filters(cfg.num_mel_bins);
        let net = net::Net::load(vb, &cfg).map_err(|e| format!("Could not load the model: {e}"))?;
        Ok(Transcriber {
            net,
            cfg,
            filters,
            english_only,
            sot,
            eot,
            transcribe: id(wh::TRANSCRIBE_TOKEN),
            ts_begin,
            no_speech: wh::NO_SPEECH_TOKENS.iter().find_map(|t| id(t)),
            space: tok.encode(" ", false).ok().and_then(|e| e.get_ids().first().copied()),
            tok,
            suppress,
            rng: 0x9e37_79b9_7f4a_7c15,
        })
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Log-mel spectrogram of 16 kHz audio, padded with 30 s of silence so every window is full.
    pub fn mel(&self, pcm: &[f32]) -> Result<Tensor, String> {
        let mut padded = pcm.to_vec();
        padded.extend(std::iter::repeat_n(0.0, wh::N_SAMPLES));
        let mel = audio::pcm_to_mel(&self.cfg, &padded, &self.filters);
        let n_mels = self.cfg.num_mel_bins;
        let frames = mel.len() / n_mels;
        Tensor::from_vec(mel, (1, n_mels, frames), &Device::Cpu).map_err(err)
    }

    /// The most likely language code of one 30 s mel window (multilingual models only).
    pub fn detect_language(&mut self, window: &Tensor) -> Result<Option<String>, String> {
        if self.english_only {
            return Ok(Some("en".into()));
        }
        let ids: Vec<(&str, u32)> = ALL_LANGUAGES.iter().filter_map(|c| Some((*c, self.tok.token_to_id(&format!("<|{c}|>"))?))).collect();
        let features = self.net.encode(window).map_err(err)?;
        let logits = self.net.step(&[self.sot], &features, &[0]).map_err(err)?.remove(0);
        Ok(ids.iter().max_by(|a, b| logits[a.1 as usize].total_cmp(&logits[b.1 as usize])).map(|(c, _)| c.to_string()))
    }

    /// Greedy (temperature 0) or sampled decoding of one window with OpenAI's timestamp rules.
    fn decode(&mut self, features: &Tensor, prefix: &[u32], temperature: f32) -> Result<Decoded, String> {
        let sot_pos = prefix.iter().position(|&t| t == self.sot).unwrap_or(0);
        let mut tokens = prefix.to_vec();
        let begin = tokens.len();
        let max_len = self.cfg.max_target_positions;
        let sample_len = max_len / 2;
        let (mut sum_logprob, mut no_speech_prob, mut hit_limit) = (0.0f64, 0.0f64, true);
        self.net.restart();
        for i in 0..sample_len {
            let mut logits = if i == 0 {
                let mut rows = self.net.step(&tokens, features, &[sot_pos, tokens.len() - 1]).map_err(err)?;
                if let Some(ns) = self.no_speech {
                    no_speech_prob = softmax_log(&rows[0])[ns as usize].exp() as f64;
                }
                rows.pop().expect("two rows")
            } else {
                self.net.step(&tokens[tokens.len() - 1..], features, &[0]).map_err(err)?.remove(0)
            };
            for (l, s) in logits.iter_mut().zip(&self.suppress) {
                *l += s;
            }
            self.timestamp_rules(&mut logits, &tokens[begin..]);
            let logprobs = softmax_log(&logits);
            let next = if temperature > 0.0 {
                let scaled: Vec<f32> = logits.iter().map(|l| l / temperature).collect();
                let probs: Vec<f32> = softmax_log(&scaled).iter().map(|l| l.exp()).collect();
                let mut r = self.random();
                let mut pick = self.eot;
                for (k, p) in probs.iter().enumerate() {
                    r -= p;
                    if r <= 0.0 {
                        pick = k as u32;
                        break;
                    }
                }
                pick
            } else {
                logprobs.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(self.eot, |(k, _)| k as u32)
            };
            sum_logprob += logprobs[next as usize] as f64;
            if next == self.eot {
                hit_limit = false;
                break;
            }
            tokens.push(next);
            if tokens.len() >= max_len {
                break;
            }
        }
        let tokens: Vec<u32> = tokens[begin..].to_vec();
        Ok(Decoded { avg_logprob: sum_logprob / (tokens.len() + 1) as f64, tokens, no_speech_prob, hit_limit })
    }

    /// OpenAI's ApplyTimestampRules and SuppressBlank, on one step's logits.
    fn timestamp_rules(&self, logits: &mut [f32], sampled: &[u32]) {
        let tb = self.ts_begin as usize;
        let len = logits.len();
        let neg = f32::NEG_INFINITY;
        if sampled.is_empty() {
            if let Some(s) = self.space {
                logits[s as usize] = neg;
            }
            logits[self.eot as usize] = neg;
        }
        let last_ts = sampled.last().is_some_and(|&t| t >= self.ts_begin);
        let penult_ts = sampled.len() < 2 || sampled[sampled.len() - 2] >= self.ts_begin;
        if last_ts {
            if penult_ts {
                logits[tb..].fill(neg);
            } else {
                logits[..self.eot as usize].fill(neg);
            }
        }
        if let Some(&last) = sampled.iter().rev().find(|&&t| t >= self.ts_begin) {
            let floor = if last_ts && !penult_ts { last } else { last + 1 } as usize;
            logits[tb..floor.min(len)].fill(neg);
        }
        if sampled.is_empty() {
            // the first token is a timestamp no later than 1 s
            logits[..tb].fill(neg);
            logits[(tb + 51).min(len)..].fill(neg);
        }
        let logprobs = softmax_log(logits);
        let ts_mass = {
            let m = logprobs[tb..].iter().copied().fold(neg, f32::max);
            if m == neg { neg } else { m + logprobs[tb..].iter().map(|l| (l - m).exp()).sum::<f32>().ln() }
        };
        let text_max = logprobs[..tb].iter().copied().fold(neg, f32::max);
        if ts_mass > text_max {
            logits[..tb].fill(neg);
        }
    }

    fn text(&self, tokens: &[u32]) -> String {
        let ids: Vec<u32> = tokens.iter().copied().filter(|&t| t < self.eot).collect();
        self.tok.decode(&ids, true).unwrap_or_default().trim().to_string()
    }

    /// Transcribes 16 kHz mono audio. `language` is a Whisper code, or `None` to detect it.
    /// Returns the segments and the language used.
    pub fn transcribe(
        &mut self,
        pcm: &[f32],
        language: Option<&str>,
        progress: &dyn Fn(Stage),
        cancel: &AtomicBool,
    ) -> Result<(Vec<Segment>, Option<String>), String> {
        let cancelled = || cancel.load(Ordering::Relaxed);
        progress(Stage::Mel);
        let mel = self.mel(pcm)?;
        let content = pcm.len() / wh::HOP_LENGTH;
        let window = |seek: usize| mel.narrow(2, seek, wh::N_FRAMES).map_err(err);
        let language = match (self.english_only, language) {
            (true, _) => None,
            (false, Some(l)) => Some(l.to_string()),
            (false, None) => {
                progress(Stage::Language);
                // the middle of a song almost always has vocals
                let mid = (content / 2).saturating_sub(wh::N_FRAMES / 2);
                self.detect_language(&window(mid)?)?
            }
        };
        let mut prefix = vec![self.sot];
        if !self.english_only {
            if let Some(l) = &language {
                prefix
                    .push(self.tok.token_to_id(&format!("<|{l}|>")).ok_or_else(|| format!("This model does not know language \"{l}\"."))?);
            }
            prefix.extend(self.transcribe);
        }
        let frame_s = wh::HOP_LENGTH as f64 / wh::SAMPLE_RATE as f64;
        let ts_s = 0.02;
        let of = content.div_ceil(wh::N_FRAMES).max(1);
        let (mut seek, mut k, mut segments) = (0usize, 0usize, Vec::new());
        while seek + 10 < content {
            if cancelled() {
                return Err("Cancelled.".into());
            }
            k += 1;
            progress(Stage::Transcribing { window: k, of: of.max(k) });
            let features = self.net.encode(&window(seek)?).map_err(err)?;
            let mut best: Option<Decoded> = None;
            for &temp in &wh::TEMPERATURES {
                if cancelled() {
                    return Err("Cancelled.".into());
                }
                let d = self.decode(&features, &prefix, temp as f32)?;
                let silent = d.no_speech_prob > wh::NO_SPEECH_THRESHOLD;
                let looping = d.hit_limit || repetitive(&d.tokens);
                let done = silent || (!looping && d.avg_logprob >= wh::LOGPROB_THRESHOLD);
                best = Some(d);
                if done {
                    break;
                }
            }
            let d = best.expect("at least one temperature");
            let window_s = seek as f64 * frame_s;
            let seg_frames = wh::N_FRAMES.min(content - seek);
            let seg_end_s = window_s + seg_frames as f64 * frame_s;
            if d.no_speech_prob > wh::NO_SPEECH_THRESHOLD && d.avg_logprob < wh::LOGPROB_THRESHOLD {
                seek += seg_frames;
                continue;
            }
            let toks = &d.tokens;
            let is_ts = |t: u32| t >= self.ts_begin;
            let time = |t: u32| window_s + (t - self.ts_begin) as f64 * ts_s;
            let single_end = toks.len() >= 2 && is_ts(toks[toks.len() - 1]) && !is_ts(toks[toks.len() - 2]);
            let mut cuts: Vec<usize> = (1..toks.len()).filter(|&i| is_ts(toks[i]) && is_ts(toks[i - 1])).collect();
            let mut add = |slice: &[u32], start: f64, end: f64| {
                let text = self.text(slice);
                if !text.is_empty() && end > start {
                    segments.push(Segment { start: start.min(seg_end_s), end: end.min(seg_end_s), text });
                }
            };
            if cuts.is_empty() {
                let end = toks.iter().rev().find(|&&t| is_ts(t) && t != self.ts_begin).map_or(seg_end_s, |&t| time(t));
                add(toks, window_s, end);
                seek += seg_frames;
            } else {
                if single_end {
                    cuts.push(toks.len());
                }
                let mut last = 0;
                for &c in &cuts {
                    let s = &toks[last..c];
                    if s.len() >= 2 && is_ts(s[0]) && is_ts(s[s.len() - 1]) {
                        add(s, time(s[0]), time(s[s.len() - 1]));
                    }
                    last = c;
                }
                let advance = if single_end { seg_frames } else { ((toks[last - 1] - self.ts_begin) as usize) * 2 };
                seek += if advance == 0 { seg_frames } else { advance.min(seg_frames) };
            }
        }
        Ok((segments, language))
    }
}

/// A decode stuck in a loop repeats the same few tokens: few distinct trigrams for its length.
fn repetitive(tokens: &[u32]) -> bool {
    if tokens.len() < 40 {
        return false;
    }
    let tri: std::collections::HashSet<&[u32]> = tokens.windows(3).collect();
    (tri.len() as f64) < tokens.len() as f64 * 0.3
}

// ---- alignment ----

/// Lowercase words of a lyric or transcript, with contractions expanded and punctuation dropped,
/// so "I'm" and the code form `I.am` compare equal. Code syntax is ignored: identifiers are split
/// at camelCase humps and a few code-only keywords are dropped.
pub fn words(text: &str) -> Vec<String> {
    const CODE_WORDS: [&str; 5] = ["else", "return", "print", "true", "hasbeen"];
    let mut spaced = String::with_capacity(text.len() + 8);
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_uppercase() && prev_lower {
            spaced.push(' ');
        }
        prev_lower = c.is_lowercase();
        spaced.push(c);
    }
    let lower = spaced.to_lowercase().replace(['\u{2019}', '`'], "'");
    let mut out = Vec::new();
    for raw in lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')) {
        let w = raw.trim_matches('\'');
        if w.is_empty() || CODE_WORDS.contains(&w) {
            continue;
        }
        let expanded: &[&str] = match w {
            "i'm" => &["i", "am"],
            "can't" => &["cannot"],
            "won't" => &["will", "not"],
            "ain't" => &["is", "not"],
            _ => &[],
        };
        if !expanded.is_empty() {
            out.extend(expanded.iter().map(|s| s.to_string()));
            continue;
        }
        let suffixes = [("n't", "not"), ("'re", "are"), ("'ve", "have"), ("'ll", "will"), ("'d", "would"), ("'s", "is")];
        match suffixes.iter().find(|(s, _)| w.len() > s.len() && w.ends_with(s)) {
            Some((s, full)) => {
                out.push(w[..w.len() - s.len()].replace('\'', ""));
                out.push(full.to_string());
            }
            None => out.push(w.replace('\'', "")),
        }
    }
    out
}

/// Words of each cue line: the line itself plus the `+` continuation lines after it.
pub fn cue_words(src: &str, cues: &[usize]) -> Vec<Vec<String>> {
    let normalized = normalize_lrc(src);
    let lines: Vec<&str> = normalized.split('\n').collect();
    cues.iter()
        .enumerate()
        .map(|(ci, &li)| {
            let stop = cues.get(ci + 1).copied().unwrap_or(lines.len()).min(lines.len());
            let mut ws = Vec::new();
            for (j, line) in lines.iter().enumerate().take(stop).skip(li) {
                let text = strip_stamp(line).trim_start();
                if j > li && !text.starts_with('+') {
                    continue;
                }
                let text = text.trim_start_matches('+').trim_start().trim_start_matches('!');
                ws.extend(words(text));
            }
            ws
        })
        .collect()
}

fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (diag + usize::from(ca != cb)).min(row[j] + 1).min(up + 1);
            diag = up;
        }
    }
    1.0 - row[b.len()] as f64 / a.len().max(b.len()).max(1) as f64
}

/// Words below this similarity do not count as the same word.
const SIMILAR: f64 = 0.6;

/// Global alignment over lyric words (every one is aligned or skipped) and semi-global over the
/// transcript (unrelated speech before and after the lyrics is free). Returns, for each lyric
/// word, the transcript word it matched.
pub fn align_words(lyric: &[String], heard: &[String]) -> Vec<Option<usize>> {
    const GAP_LYRIC: f64 = -0.3;
    const GAP_HEARD: f64 = -0.5;
    let (n, m) = (lyric.len(), heard.len());
    let mut score = vec![0f64; (n + 1) * (m + 1)];
    let mut back = vec![0u8; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in 1..=n {
        score[at(i, 0)] = score[at(i - 1, 0)] + GAP_LYRIC;
        back[at(i, 0)] = 1;
    }
    for j in 1..=m {
        back[at(0, j)] = 2;
    }
    for i in 1..=n {
        for j in 1..=m {
            let s = similarity(&lyric[i - 1], &heard[j - 1]);
            let sub = if s >= SIMILAR { 2.0 * s - 0.4 } else { -1.0 };
            let gap_heard = if i == n { 0.0 } else { GAP_HEARD };
            let options = [score[at(i - 1, j - 1)] + sub, score[at(i - 1, j)] + GAP_LYRIC, score[at(i, j - 1)] + gap_heard];
            let (k, best) = options.iter().enumerate().fold((0, f64::NEG_INFINITY), |b, (k, &v)| if v > b.1 { (k, v) } else { b });
            score[at(i, j)] = best;
            back[at(i, j)] = k as u8;
        }
    }
    let mut out = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 {
        match back[at(i, j)] {
            0 => {
                if similarity(&lyric[i - 1], &heard[j - 1]) >= SIMILAR {
                    out[i - 1] = Some(j - 1);
                }
                i -= 1;
                j -= 1;
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    out
}

/// Transcript words with a start time each, spread over their segment by length.
pub fn timed_words(segments: &[Segment]) -> (Vec<String>, Vec<f64>) {
    let (mut ws, mut ts) = (Vec::new(), Vec::new());
    for s in segments {
        let w = words(&s.text);
        let total: usize = w.iter().map(|x| x.chars().count() + 1).sum();
        let mut acc = 0usize;
        for x in w {
            ts.push(s.start + (s.end - s.start) * acc as f64 / total.max(1) as f64);
            acc += x.chars().count() + 1;
            ws.push(x);
        }
    }
    (ws, ts)
}

/// A start time per cue line, and whether it was heard (`true`) or estimated between neighbours.
#[derive(Clone, Debug, PartialEq)]
pub struct LineTimes {
    pub times: Vec<f64>,
    pub matched: Vec<bool>,
}

impl LineTimes {
    pub fn matched_count(&self) -> usize {
        self.matched.iter().filter(|&&m| m).count()
    }
}

/// Seconds per word used to place lines before the first or after the last heard line.
const WORD_S: f64 = 0.35;

/// Times each cue line from the transcript. `None` when not a single line could be matched.
pub fn align_lines(cues: &[Vec<String>], segments: &[Segment], duration: f64) -> Option<LineTimes> {
    let (heard, at) = timed_words(segments);
    let lyric: Vec<String> = cues.iter().flatten().cloned().collect();
    let hit = align_words(&lyric, &heard);
    let mut times = vec![0.0; cues.len()];
    let mut matched = vec![false; cues.len()];
    let mut w0 = 0;
    let mut prev = f64::NEG_INFINITY;
    for (ci, ws) in cues.iter().enumerate() {
        let hits = &hit[w0..w0 + ws.len()];
        let count = hits.iter().filter(|h| h.is_some()).count();
        if count > 0
            && count * 10 >= ws.len() * 3
            && let Some((k, Some(j))) = hits.iter().enumerate().find(|(_, h)| h.is_some())
        {
            let t = (at[*j] - k as f64 * WORD_S * 0.7).max(0.0);
            if t > prev + 0.05 {
                times[ci] = t;
                matched[ci] = true;
                prev = t;
            }
        }
        w0 += ws.len();
    }
    let first = matched.iter().position(|&m| m)?;
    let weight = |ci: usize| (cues[ci].len() + 1) as f64;
    // before the first heard line: back off by word count
    let mut t = times[first];
    for ci in (0..first).rev() {
        t = (t - weight(ci) * WORD_S).max(0.0);
        times[ci] = t;
    }
    let mut ci = first;
    while ci < cues.len() {
        let next = (ci + 1..cues.len()).find(|&k| matched[k]);
        match next {
            Some(nx) if nx > ci + 1 => {
                let total: f64 = (ci..nx).map(weight).sum();
                let mut acc = 0.0;
                for k in ci + 1..nx {
                    acc += weight(k - 1);
                    times[k] = times[ci] + (times[nx] - times[ci]) * acc / total;
                }
                ci = nx;
            }
            Some(nx) => ci = nx,
            None => {
                let mut t = times[ci];
                for (k, slot) in times.iter_mut().enumerate().skip(ci + 1) {
                    t = (t + weight(k - 1) * WORD_S).min(duration.max(t));
                    *slot = t;
                }
                break;
            }
        }
    }
    Some(LineTimes { times, matched })
}

/// Writes `[mm:ss.xx]` stamps on the cue lines, the way Tap sync does; other lines stay as they are.
/// `times` are seconds into the song clip; `to_stamp` maps them to lyric source time.
pub fn write_stamps(src: &str, cues: &[usize], times: &[f64], to_stamp: impl Fn(f64) -> f64) -> String {
    let mut lines: Vec<String> = normalize_lrc(src).split('\n').map(str::to_owned).collect();
    for (&li, &t) in cues.iter().zip(times) {
        if let Some(line) = lines.get_mut(li) {
            *line = fmt_stamp(to_stamp(t).max(0.0)) + strip_stamp(line);
        }
    }
    lines.join("\n")
}

// ---- the whole job ----

/// Everything a background auto-sync run needs.
#[derive(Clone, Debug)]
pub struct Request {
    /// The decoded song (WAV).
    pub wav: PathBuf,
    /// Part of the song to listen to, in song-file seconds (the audio clip's trim range).
    pub in_s: f64,
    pub out_s: f64,
    pub model_dir: PathBuf,
    pub english_only: bool,
    /// Whisper language code, `None` to detect it.
    pub language: Option<String>,
    pub src: String,
    pub cues: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    /// Seconds into the clip, one per cue.
    pub lines: LineTimes,
    pub language: Option<String>,
    pub segments: usize,
    /// Length of audio listened to, and how long the whole job took (both seconds).
    pub audio_s: f64,
    pub elapsed_s: f64,
}

/// Runs auto sync: decode, resample, transcribe, align. Blocks; call it from a worker thread.
pub fn run(req: &Request, progress: &dyn Fn(Stage), cancel: &AtomicBool) -> Result<Outcome, String> {
    let started = Instant::now();
    let cues = cue_words(&req.src, &req.cues);
    if cues.iter().all(|c| c.is_empty()) {
        return Err("Nothing to sync: paste some lyrics first.".into());
    }
    progress(Stage::Decoding);
    let (mono, rate) = crate::audio::decode_wav(&req.wav)?;
    let a = ((req.in_s.max(0.0) * rate as f64) as usize).min(mono.len());
    let b = ((req.out_s * rate as f64) as usize).clamp(a, mono.len());
    let pcm = resample(&mono[a..b], rate, wh::SAMPLE_RATE as u32);
    drop(mono);
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    let audio_s = pcm.len() as f64 / wh::SAMPLE_RATE as f64;
    if audio_s < 1.0 {
        return Err("The audio clip is too short to listen to.".into());
    }
    progress(Stage::Loading);
    let mut tr = Transcriber::load(&req.model_dir, req.english_only)?;
    let (segments, language) = tr.transcribe(&pcm, req.language.as_deref(), progress, cancel)?;
    progress(Stage::Aligning);
    let lines = align_lines(&cues, &segments, audio_s)
        .ok_or_else(|| "Could not hear any of the lyrics in the song. Try a larger model or Tap sync.".to_string())?;
    Ok(Outcome { lines, language, segments: segments.len(), audio_s, elapsed_s: started.elapsed().as_secs_f64() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(s: &str) -> Vec<String> {
        words(s)
    }

    fn seg(start: f64, end: f64, text: &str) -> Segment {
        Segment { start, end, text: text.into() }
    }

    #[test]
    fn words_ignore_code_syntax() {
        assert_eq!(ws("I.was = \"waiting by the door\";"), ["i", "was", "waiting", "by", "the", "door"]);
        assert_eq!(ws("your.coffeeCup.is = \"cold again\";"), ["your", "coffee", "cup", "is", "cold", "again"]);
        assert_eq!(ws("I'm sure we can't"), ["i", "am", "sure", "we", "cannot"]);
        assert_eq!(ws("Don\u{2019}t stop"), ["do", "not", "stop"]);
        assert_eq!(ws("return \"the only thing\";"), ["the", "only", "thing"]);
    }

    #[test]
    fn cue_words_join_continuations() {
        let src = "if (hope) {\n+     you.find(\"a quiet place\");\n}\n[00:03.00]Paper boats";
        let cues = [0, 3];
        // `if` stays: it is often a sung word ("if I could"), and extra words cost little in the alignment
        assert_eq!(cue_words(src, &cues), vec![ws("if hope you find a quiet place"), ws("paper boats")]);
    }

    #[test]
    fn alignment_survives_insertions_deletions_and_mishearing() {
        let lyric = ws("paper boats drift on the silver river under lanterns glowing slow");
        // extra words, a missing word ("silver") and misheard ones ("boat", "lantern", "glowin")
        let heard = ws("oh yeah paper boat drift on the river under the lantern glowin slow woo");
        let hit = align_words(&lyric, &heard);
        let pair = |l: usize| hit[l].map(|h| heard[h].as_str());
        assert_eq!(pair(0), Some("paper"));
        assert_eq!(pair(1), Some("boat"));
        assert_eq!(pair(5), None, "silver was not heard");
        assert_eq!(pair(6), Some("river"));
        assert_eq!(pair(8), Some("lantern"));
        assert_eq!(pair(9), Some("glowin"));
        // monotonic
        let seen: Vec<usize> = hit.iter().flatten().copied().collect();
        assert!(seen.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn lines_get_times_and_gaps_are_interpolated() {
        let cues: Vec<Vec<String>> =
            ["paper boats drift on the river", "lanterns hum a borrowed tune", "nobody hears this one", "the harbor keeps our names"]
                .iter()
                .map(|l| ws(l))
                .collect();
        let segments = vec![
            seg(10.0, 13.0, "paper boats drift on the river"),
            seg(14.0, 17.0, "lanterns hum a borrowed tune"),
            seg(20.0, 22.0, "zzz mumble"),
            seg(25.0, 28.0, "the harbour keeps our names"),
        ];
        let lt = align_lines(&cues, &segments, 60.0).unwrap();
        assert_eq!(lt.matched, [true, true, false, true]);
        assert!((lt.times[0] - 10.0).abs() < 0.01);
        assert!((lt.times[1] - 14.0).abs() < 0.01);
        assert!(lt.times[2] > 14.0 && lt.times[2] < 25.0);
        assert!((lt.times[3] - 25.0).abs() < 0.01);
        assert_eq!(lt.matched_count(), 3);
    }

    #[test]
    fn repeated_chorus_maps_in_order() {
        let chorus = "we are the static on the line";
        let cues: Vec<Vec<String>> = [chorus, "verse about the train", chorus].iter().map(|l| ws(l)).collect();
        let segments = vec![seg(5.0, 8.0, chorus), seg(30.0, 33.0, "verse about a train"), seg(60.0, 63.0, "we're the static on the line")];
        let lt = align_lines(&cues, &segments, 90.0).unwrap();
        assert_eq!(lt.matched, [true, true, true]);
        assert!((lt.times[0] - 5.0).abs() < 0.01 && (lt.times[1] - 30.0).abs() < 0.01 && lt.times[2] >= 60.0 && lt.times[2] < 61.0);
    }

    #[test]
    fn nothing_heard_is_none() {
        let cues = vec![ws("quiet lines here")];
        assert!(align_lines(&cues, &[seg(0.0, 2.0, "completely different words")], 10.0).is_none());
        assert!(align_lines(&cues, &[], 10.0).is_none());
    }

    #[test]
    fn stamps_written_like_tap_sync() {
        let src = "[00:09.00]first line\n+continued\n\nsecond line";
        let out = write_stamps(src, &[0, 3], &[1.5, 4.25], |t| 2.0 + t);
        assert_eq!(out, "[00:03.50]first line\n+continued\n\n[00:06.25]second line");
    }

    #[test]
    fn resampling_keeps_tone_and_length() {
        let (from, to) = (44_100u32, 16_000u32);
        let x: Vec<f32> = (0..from).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / from as f32).sin()).collect();
        let y = resample(&x, from, to);
        assert_eq!(y.len(), to as usize);
        // same 440 Hz sine, sampled at 16 kHz (skip the edges)
        for (n, &v) in y.iter().enumerate().skip(100).take(15_000) {
            let want = (n as f32 * 2.0 * std::f32::consts::PI * 440.0 / to as f32).sin();
            assert!((v - want).abs() < 0.02, "{n}: {v} vs {want}");
        }
        // content above the new Nyquist (8 kHz) is filtered out
        let hi: Vec<f32> = (0..from).map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 12_000.0 / from as f32).sin()).collect();
        let z = resample(&hi, from, to);
        assert!(z.iter().skip(100).take(15_000).all(|v| v.abs() < 0.02));
        assert_eq!(resample(&x[..10], 16_000, 16_000), x[..10].to_vec());
    }

    #[test]
    fn mel_filters_match_librosa_shape() {
        let f = mel_filters(80);
        assert_eq!(f.len(), 80 * 201);
        // every filter has some weight, the first starts at DC, the bank peaks near 0.026 (Slaney norm)
        assert!((0..80).all(|i| f[i * 201..(i + 1) * 201].iter().any(|&v| v > 0.0)));
        assert_eq!(f[0], 0.0);
        assert!(f[1] > 0.0);
        let max = f.iter().copied().fold(0.0, f32::max);
        assert!((0.02..0.03).contains(&max), "{max}");
    }

    #[test]
    fn safetensors_check_catches_truncation() {
        let dir = std::env::temp_dir().join(format!("lyricom_st_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let header = br#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}"#;
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header);
        bytes.extend_from_slice(&[0u8; 8]);
        let ok = dir.join("ok.safetensors");
        std::fs::write(&ok, &bytes).unwrap();
        assert!(check_safetensors(&ok).is_ok());
        let cut = dir.join("cut.safetensors");
        std::fs::write(&cut, &bytes[..bytes.len() - 3]).unwrap();
        assert!(check_safetensors(&cut).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_sizes_and_paths() {
        assert_eq!(ModelSpec::by_name("tiny.en").unwrap().size_mb(), 153);
        let d = ModelSpec::by_name("base").unwrap().dir(Path::new("data"));
        assert_eq!(d, Path::new("data").join("models").join("whisper-base"));
        assert!(!ModelSpec::by_name("small").unwrap().installed(Path::new("no-such-dir")));
    }

    /// Where the desktop app keeps models (Windows: %APPDATA%\Lyricom).
    fn desktop_data_dir() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Lyricom"))
    }

    /// Runs tiny.en end to end on a synthetic speech-free signal (tones and noise), if the model
    /// was downloaded through the app. `cargo test --release -- --ignored tiny_en`
    #[test]
    #[ignore]
    fn tiny_en_runs_on_generated_audio() {
        let spec = ModelSpec::by_name("tiny.en").unwrap();
        let Some(data) = desktop_data_dir().filter(|d| spec.installed(d)) else {
            eprintln!("tiny.en is not downloaded; skipping");
            return;
        };
        let rate = 16_000usize;
        let secs = 45;
        let pcm: Vec<f32> = (0..rate * secs)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let tone = (t * 2.0 * std::f32::consts::PI * (220.0 + 110.0 * (t * 0.5).floor())).sin() * 0.3;
                let noise = ((i as f32 * 12.9898).sin() * 43758.547).fract() * 0.02;
                tone + noise
            })
            .collect();
        let started = Instant::now();
        let mut tr = Transcriber::load(&spec.dir(&data), true).unwrap();
        let cancel = AtomicBool::new(false);
        let (segments, _) = tr.transcribe(&pcm, None, &|_| {}, &cancel).unwrap();
        let s = started.elapsed().as_secs_f64();
        eprintln!("tiny.en: {secs} s of audio in {s:.1} s ({:.1} s per minute), {} segments", s * 60.0 / secs as f64, segments.len());
        assert!(segments.iter().all(|g| g.start <= g.end && g.end <= secs as f64 + 0.01));
    }

    /// End-to-end accuracy check on a local song, against reference LRC timings. Prints only
    /// counts and timing errors, never the lyric text. Set LYRICOM_AUTOSYNC_WAV (a WAV),
    /// LYRICOM_AUTOSYNC_LRC (reference .lrc) and optionally LYRICOM_AUTOSYNC_MODEL (default tiny.en).
    #[test]
    #[ignore]
    fn local_song_accuracy() {
        let (Some(wav), Some(lrc)) = (std::env::var_os("LYRICOM_AUTOSYNC_WAV"), std::env::var_os("LYRICOM_AUTOSYNC_LRC")) else {
            eprintln!("LYRICOM_AUTOSYNC_WAV / LYRICOM_AUTOSYNC_LRC not set; skipping");
            return;
        };
        let name = std::env::var("LYRICOM_AUTOSYNC_MODEL").unwrap_or_else(|_| "tiny.en".into());
        let spec = ModelSpec::by_name(&name).unwrap();
        let data = desktop_data_dir().filter(|d| spec.installed(d)).expect("model not downloaded");
        let reference = normalize_lrc(&std::fs::read_to_string(lrc).unwrap());
        let lines: Vec<&str> =
            reference.split('\n').filter(|l| crate::convert::parse_stamp(l).is_some() && !strip_stamp(l).trim().is_empty()).collect();
        let truth: Vec<f64> = lines.iter().map(|l| crate::convert::parse_stamp(l).unwrap().0).collect();
        let src: String = lines.iter().map(|l| strip_stamp(l).trim()).collect::<Vec<_>>().join("\n");
        let cues: Vec<usize> = (0..lines.len()).collect();
        let language = std::env::var("LYRICOM_AUTOSYNC_LANG").ok();
        let req = Request {
            wav: PathBuf::from(wav),
            in_s: 0.0,
            out_s: f64::MAX,
            model_dir: spec.dir(&data),
            english_only: spec.english_only,
            language,
            src,
            cues,
        };
        let cancel = AtomicBool::new(false);
        let out = run(&req, &|s| eprintln!("{}", s.label()), &cancel).unwrap();
        let errs: Vec<f64> = out.lines.times.iter().zip(&truth).map(|(a, b)| (a - b).abs()).collect();
        let within = |s: f64| errs.iter().filter(|&&e| e <= s).count();
        let mut sorted = errs.clone();
        sorted.sort_by(f64::total_cmp);
        eprintln!(
            "model {name}: {:.0} s audio in {:.1} s ({:.1} s/min), {} segments, matched {}/{} lines; |err| <=0.5 s: {}, <=1 s: {}, <=2 s: {}; median {:.2} s",
            out.audio_s,
            out.elapsed_s,
            out.elapsed_s * 60.0 / out.audio_s,
            out.segments,
            out.lines.matched_count(),
            errs.len(),
            within(0.5),
            within(1.0),
            within(2.0),
            sorted[sorted.len() / 2]
        );
    }
}
