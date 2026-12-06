//! Android media backend: decodes songs and encodes MP4 (H.264 + AAC) with the NDK media APIs
//! (AMediaExtractor, AMediaCodec, AMediaMuxer), so the phone app needs no ffmpeg.
//! `export` routes to this module on Android; everything here runs on the caller's thread except `spawn_mp4`.

use crate::audio::{self, Processor};
use crate::export::{AudioPlan, FPS, Probe};
use crate::project::AudioSettings;
use ndk::media::media_format::MediaFormat;
use ndk_sys as ffi;
use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::mpsc::{Receiver, SyncSender};
use std::thread::JoinHandle;

const WIDTH: usize = 1080;
const HEIGHT: usize = 1920;
const VIDEO_BITRATE: i32 = 12_000_000;
const AUDIO_BITRATE: i32 = 192_000;
const COLOR_I420: i32 = 19;
const COLOR_NV12: i32 = 21;
/// How long one codec call waits for a buffer.
const WAIT_US: i64 = 10_000;
/// Waits in a row without progress before a codec counts as stuck (10 s).
const STALL_WAITS: u32 = 1000;

const KEY_FRAME: u32 = ffi::AMEDIACODEC_BUFFER_FLAG_KEY_FRAME;
const CODEC_CONFIG: u32 = ffi::AMEDIACODEC_BUFFER_FLAG_CODEC_CONFIG;
const END_OF_STREAM: u32 = ffi::AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM;

fn check(status: ffi::media_status_t, what: &str) -> Result<(), String> {
    if status == ffi::media_status_t::AMEDIA_OK { Ok(()) } else { Err(format!("{what} failed (media status {})", status.0)) }
}

/// Takes ownership of a format returned by the NDK.
fn owned_format(ptr: *mut ffi::AMediaFormat) -> Option<MediaFormat> {
    // SAFETY: the NDK hands over ownership; MediaFormat deletes it on drop.
    NonNull::new(ptr).map(|p| unsafe { MediaFormat::from_ptr(p) })
}

/// An AMediaCodec used synchronously.
struct Codec(NonNull<ffi::AMediaCodec>);

enum Output {
    Buffer(usize, ffi::AMediaCodecBufferInfo),
    FormatChanged,
    None,
}

impl Codec {
    fn new(mime: &str, encoder: bool) -> Result<Codec, String> {
        let m = CString::new(mime).map_err(|e| e.to_string())?;
        // SAFETY: plain constructor calls with a valid C string.
        let ptr = unsafe {
            if encoder { ffi::AMediaCodec_createEncoderByType(m.as_ptr()) } else { ffi::AMediaCodec_createDecoderByType(m.as_ptr()) }
        };
        let kind = if encoder { "encoder" } else { "decoder" };
        NonNull::new(ptr).map(Codec).ok_or_else(|| format!("This device has no {kind} for {mime}."))
    }

    fn ptr(&self) -> *mut ffi::AMediaCodec {
        self.0.as_ptr()
    }

    fn configure(&self, format: &MediaFormat, encoder: bool) -> Result<(), String> {
        let flags = if encoder { ffi::AMEDIACODEC_CONFIGURE_FLAG_ENCODE as u32 } else { 0 };
        // SAFETY: valid codec and format; no surface or crypto.
        let st = unsafe { ffi::AMediaCodec_configure(self.ptr(), format.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), flags) };
        check(st, "Configuring the codec")
    }

    fn start(&self) -> Result<(), String> {
        // SAFETY: valid, configured codec.
        check(unsafe { ffi::AMediaCodec_start(self.ptr()) }, "Starting the codec")
    }

    /// Waits up to `wait_us` for a free input buffer and lets `fill` write into it; `fill` returns
    /// (bytes, pts in us, flags). Returns false when no buffer came free in time.
    fn queue_with(&self, wait_us: i64, fill: impl FnOnce(&mut [u8]) -> (usize, u64, u32)) -> Result<bool, String> {
        // SAFETY: valid codec.
        let i = unsafe { ffi::AMediaCodec_dequeueInputBuffer(self.ptr(), wait_us) };
        if i == ffi::AMEDIACODEC_INFO_TRY_AGAIN_LATER as isize {
            return Ok(false);
        }
        if i < 0 {
            return Err(format!("The codec failed ({i})."));
        }
        let mut size = 0;
        // SAFETY: `i` is a dequeued input buffer of this codec.
        let ptr = unsafe { ffi::AMediaCodec_getInputBuffer(self.ptr(), i as usize, &mut size) };
        if ptr.is_null() {
            return Err("The codec gave no input buffer.".into());
        }
        // SAFETY: the codec owns `size` writable bytes at `ptr` until the buffer is queued below.
        let buf = unsafe { std::slice::from_raw_parts_mut(ptr, size) };
        let (n, pts, flags) = fill(buf);
        // SAFETY: queues the buffer dequeued above.
        check(unsafe { ffi::AMediaCodec_queueInputBuffer(self.ptr(), i as usize, 0, n.min(size), pts, flags) }, "Queueing codec input")?;
        Ok(true)
    }

    fn output(&self, wait_us: i64) -> Result<Output, String> {
        let mut info = ffi::AMediaCodecBufferInfo { offset: 0, size: 0, presentationTimeUs: 0, flags: 0 };
        // SAFETY: valid codec and info struct.
        let i = unsafe { ffi::AMediaCodec_dequeueOutputBuffer(self.ptr(), &mut info, wait_us) };
        Ok(match i {
            _ if i == ffi::AMEDIACODEC_INFO_TRY_AGAIN_LATER as isize || i == ffi::AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED as isize => {
                Output::None
            }
            _ if i == ffi::AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize => Output::FormatChanged,
            _ if i < 0 => return Err(format!("The codec failed ({i}).")),
            _ => Output::Buffer(i as usize, info),
        })
    }

    /// The valid bytes of output buffer `i`.
    fn output_data(&self, i: usize, info: &ffi::AMediaCodecBufferInfo) -> &[u8] {
        let mut size = 0;
        // SAFETY: `i` is a dequeued output buffer; it stays valid until `release`.
        let ptr = unsafe { ffi::AMediaCodec_getOutputBuffer(self.ptr(), i, &mut size) };
        if ptr.is_null() {
            return &[];
        }
        // SAFETY: the codec owns `size` readable bytes at `ptr`.
        let all = unsafe { std::slice::from_raw_parts(ptr, size) };
        let a = (info.offset.max(0) as usize).min(size);
        &all[a..(a + info.size.max(0) as usize).min(size)]
    }

    fn release(&self, i: usize) -> Result<(), String> {
        // SAFETY: returns a dequeued output buffer.
        check(unsafe { ffi::AMediaCodec_releaseOutputBuffer(self.ptr(), i, false) }, "Releasing codec output")
    }

    fn output_format(&self) -> Option<MediaFormat> {
        // SAFETY: valid codec; the caller owns the returned format.
        owned_format(unsafe { ffi::AMediaCodec_getOutputFormat(self.ptr()) })
    }

    /// The encoder's input format (stride, slice height). AMediaCodec_getInputFormat is API 28+, so it is looked up
    /// at run time: linking it would stop the app from loading on Android 8.
    fn input_format(&self) -> Option<MediaFormat> {
        unsafe extern "C" {
            fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        type GetInputFormat = unsafe extern "C" fn(*mut ffi::AMediaCodec) -> *mut ffi::AMediaFormat;
        // SAFETY: libmediandk is already loaded (we link it); the symbol has the documented signature.
        unsafe {
            let lib = dlopen(c"libmediandk.so".as_ptr(), 1);
            if lib.is_null() {
                return None;
            }
            let f = dlsym(lib, c"AMediaCodec_getInputFormat".as_ptr());
            if f.is_null() {
                return None;
            }
            let f: GetInputFormat = std::mem::transmute(f);
            owned_format(f(self.ptr()))
        }
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: the codec is ours; stop fails harmlessly when it never started.
        unsafe {
            ffi::AMediaCodec_stop(self.ptr());
            ffi::AMediaCodec_delete(self.ptr());
        }
    }
}

enum Event<'a> {
    Format(MediaFormat),
    Sample(&'a [u8], i64, u32),
}

/// Hands every ready output of `codec` to `on`, waiting up to `wait_us` for the first. Codec-config buffers are
/// skipped (their data is in the format). Returns how many events were delivered and whether the stream ended.
fn drain(codec: &Codec, wait_us: i64, mut on: impl FnMut(Event) -> Result<(), String>) -> Result<(usize, bool), String> {
    let mut wait = wait_us;
    let mut n = 0;
    loop {
        match codec.output(wait)? {
            Output::None => return Ok((n, false)),
            Output::FormatChanged => on(Event::Format(codec.output_format().ok_or("The codec gave no output format.")?))?,
            Output::Buffer(i, info) => {
                if info.flags & CODEC_CONFIG == 0 && info.size > 0 {
                    on(Event::Sample(codec.output_data(i, &info), info.presentationTimeUs, info.flags))?;
                }
                codec.release(i)?;
                if info.flags & END_OF_STREAM != 0 {
                    return Ok((n + 1, true));
                }
            }
        }
        n += 1;
        wait = 0;
    }
}

struct Extractor(NonNull<ffi::AMediaExtractor>);

impl Drop for Extractor {
    fn drop(&mut self) {
        // SAFETY: the extractor is ours.
        unsafe { ffi::AMediaExtractor_delete(self.0.as_ptr()) };
    }
}

/// The first audio track of a song file, selected for reading.
struct Song {
    ex: Extractor,
    _file: File,
    format: MediaFormat,
    mime: String,
    rate: u32,
    channels: u16,
}

impl Song {
    /// `None` when the file has no audio track (e.g. a silent video).
    fn open(path: &Path) -> Result<Option<Song>, String> {
        let file = File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
        let len = file.metadata().map_err(|e| format!("Could not read {}: {e}", path.display()))?.len();
        // SAFETY: plain constructor.
        let ex = Extractor(NonNull::new(unsafe { ffi::AMediaExtractor_new() }).ok_or("Could not create a media extractor.")?);
        // SAFETY: the fd stays open as long as `Song` keeps the file.
        let st = unsafe { ffi::AMediaExtractor_setDataSourceFd(ex.0.as_ptr(), file.as_raw_fd(), 0, len as i64) };
        check(st, "Reading the song").map_err(|_| format!("Could not read {}: unsupported or damaged file.", path.display()))?;
        // SAFETY: valid extractor.
        let tracks = unsafe { ffi::AMediaExtractor_getTrackCount(ex.0.as_ptr()) };
        for i in 0..tracks {
            // SAFETY: `i` is a valid track index; we own the returned format.
            let Some(mut format) = owned_format(unsafe { ffi::AMediaExtractor_getTrackFormat(ex.0.as_ptr(), i) }) else { continue };
            let mime = format.str("mime").unwrap_or_default().to_string();
            if !mime.starts_with("audio/") {
                continue;
            }
            // SAFETY: valid track index.
            check(unsafe { ffi::AMediaExtractor_selectTrack(ex.0.as_ptr(), i) }, "Selecting the audio track")?;
            let rate = format.i32("sample-rate").unwrap_or(44_100).max(1) as u32;
            let channels = format.i32("channel-count").unwrap_or(2).clamp(1, 2) as u16;
            return Ok(Some(Song { ex, _file: file, format, mime, rate, channels }));
        }
        Ok(None)
    }

    /// Decodes from `from_s` song seconds to the end. `sink` gets 16-bit interleaved PCM (mono or stereo; extra
    /// channels are dropped) with its sample rate and channel count, and returns true to stop early.
    fn decode(&mut self, from_s: f64, mut sink: impl FnMut(&[i16], u32, u16) -> Result<bool, String>) -> Result<(), String> {
        let ex = self.ex.0.as_ptr();
        let from_us = (from_s.max(0.0) * 1e6) as i64;
        if from_us > 0 {
            // SAFETY: valid extractor.
            let st = unsafe { ffi::AMediaExtractor_seekTo(ex, from_us, ffi::SeekMode::AMEDIAEXTRACTOR_SEEK_PREVIOUS_SYNC) };
            check(st, "Seeking in the song")?;
        }
        let codec = Codec::new(&self.mime, false)?;
        codec.configure(&self.format, false)?;
        codec.start()?;
        let (mut rate, mut channels, mut float) = (self.rate, self.channels as usize, false);
        let (mut input_done, mut skipping, mut stop) = (false, from_us > 0, false);
        let mut pcm: Vec<i16> = Vec::new();
        let mut idle = 0;
        loop {
            // Every codec call is a round trip to the codec's thread, so fill all free input buffers first and
            // collect the output in one go once the input is full or done.
            let mut fed = false;
            if !input_done {
                fed = codec.queue_with(0, |buf| {
                    // SAFETY: valid extractor; `buf` is writable for its length.
                    let n = unsafe { ffi::AMediaExtractor_readSampleData(ex, buf.as_mut_ptr(), buf.len()) };
                    if n < 0 {
                        input_done = true;
                        return (0, 0, END_OF_STREAM);
                    }
                    // SAFETY: valid extractor.
                    let pts = unsafe { ffi::AMediaExtractor_getSampleTime(ex) };
                    unsafe { ffi::AMediaExtractor_advance(ex) };
                    (n as usize, pts.max(0) as u64, 0)
                })?;
            }
            if fed {
                continue;
            }
            let (n, eos) = drain(&codec, WAIT_US, |ev| {
                match ev {
                    Event::Format(f) => {
                        rate = f.i32("sample-rate").map_or(rate, |r| r.max(1) as u32);
                        channels = f.i32("channel-count").map_or(channels, |c| c.max(1) as usize);
                        // 4 = ENCODING_PCM_FLOAT; decoders default to 16-bit
                        float = f.i32("pcm-encoding") == Some(4);
                    }
                    Event::Sample(data, pts, _) if !stop => {
                        to_i16(data, float, channels, &mut pcm);
                        let out_ch = channels.min(2);
                        let mut start = 0;
                        if skipping {
                            let frames = pcm.len() / out_ch;
                            let skip = ((from_us - pts).max(0) as f64 * rate as f64 / 1e6).round() as usize;
                            start = skip.min(frames) * out_ch;
                            skipping = skip >= frames;
                        }
                        if start < pcm.len() {
                            stop = sink(&pcm[start..], rate, out_ch as u16)?;
                        }
                    }
                    Event::Sample(..) => {}
                }
                Ok(())
            })?;
            if eos || stop {
                return Ok(());
            }
            idle = if n == 0 { idle + 1 } else { 0 };
            if idle > STALL_WAITS {
                return Err("The audio decoder stopped responding.".into());
            }
        }
    }
}

/// Decoder output (16-bit or float, any channel count) to 16-bit PCM with at most two channels.
fn to_i16(data: &[u8], float: bool, channels: usize, out: &mut Vec<i16>) {
    out.clear();
    let keep = channels.min(2);
    if float {
        for frame in data.chunks_exact(4 * channels) {
            for c in frame.as_chunks::<4>().0.iter().take(keep) {
                out.push((f32::from_le_bytes(*c).clamp(-1.0, 1.0) * 32767.0).round() as i16);
            }
        }
    } else {
        for frame in data.chunks_exact(2 * channels) {
            for c in frame.as_chunks::<2>().0.iter().take(keep) {
                out.push(i16::from_le_bytes(*c));
            }
        }
    }
}

fn wav_header(rate: u32, channels: u16, data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let block = channels * 2;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data_bytes.saturating_add(36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * block as u32).to_le_bytes());
    h[32..34].copy_from_slice(&block.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// Decodes any song (mp3, m4a, aac, ogg, wav, the audio of an mp4, ...) to a 16-bit WAV at its own sample rate.
pub(crate) fn decode_to_wav(song: &Path, out: &Path) -> Result<(), String> {
    let mut s = Song::open(song)?.ok_or_else(|| format!("{} has no audio track.", song.display()))?;
    let write_err = |e: std::io::Error| format!("Could not write {}: {e}", out.display());
    let mut w = BufWriter::new(File::create(out).map_err(write_err)?);
    w.write_all(&[0; 44]).map_err(write_err)?;
    let (mut rate, mut channels, mut bytes) = (s.rate, s.channels, 0u64);
    let mut buf = Vec::new();
    s.decode(0.0, |pcm, r, c| {
        (rate, channels) = (r, c);
        buf.clear();
        buf.extend(pcm.iter().flat_map(|v| v.to_le_bytes()));
        w.write_all(&buf).map_err(write_err)?;
        bytes += buf.len() as u64;
        Ok(false)
    })?;
    w.seek(SeekFrom::Start(0)).map_err(write_err)?;
    w.write_all(&wav_header(rate, channels, bytes.min(u32::MAX as u64 - 36) as u32)).map_err(write_err)?;
    w.flush().map_err(write_err)
}

struct Packet {
    data: Vec<u8>,
    pts: i64,
    flags: u32,
}

/// AAC-LC encoder fed with 16-bit PCM. Applies the export fades and keeps the packets in memory for the muxer.
struct Aac {
    codec: Codec,
    rate: u32,
    ch: usize,
    /// Frames the audio must last (the video's length).
    total: u64,
    /// Frames accepted so far.
    pushed: u64,
    /// Frames queued into the codec.
    fed: u64,
    /// Fade-in and fade-out seconds on the output timeline.
    fades: (f64, f64),
    pending: Vec<i16>,
    eos_sent: bool,
    format: Option<MediaFormat>,
    packets: Vec<Packet>,
}

impl Aac {
    fn new(rate: u32, ch: u16, total: u64, fades: (f64, f64)) -> Result<Aac, String> {
        let codec = Codec::new("audio/mp4a-latm", true)?;
        let mut f = MediaFormat::new();
        f.set_str("mime", "audio/mp4a-latm");
        f.set_i32("sample-rate", rate as i32);
        f.set_i32("channel-count", ch as i32);
        f.set_i32("bitrate", AUDIO_BITRATE);
        f.set_i32("aac-profile", 2); // AACObjectLC
        f.set_i32("max-input-size", 16_384);
        codec.configure(&f, true).map_err(|e| format!("The AAC encoder does not accept {rate} Hz with {ch} channel(s): {e}"))?;
        codec.start()?;
        Ok(Aac {
            codec,
            rate,
            ch: ch as usize,
            total,
            pushed: 0,
            fed: 0,
            fades,
            pending: Vec::new(),
            eos_sent: false,
            format: None,
            packets: Vec::new(),
        })
    }

    /// Same curve as ffmpeg's `afade` on desktop.
    fn gain(&self, frame: u64) -> f32 {
        let (t, secs) = (frame as f64 / self.rate as f64, self.total as f64 / self.rate as f64);
        audio::fade_gain(t, secs, self.fades.0, self.fades.1)
    }

    /// Adds interleaved samples, cut at the video's length. Returns true once the audio is full.
    fn push(&mut self, pcm: &[i16]) -> Result<bool, String> {
        let room = (self.total - self.pushed) as usize * self.ch;
        let pcm = &pcm[..pcm.len().min(room) / self.ch * self.ch];
        for (k, frame) in pcm.chunks_exact(self.ch).enumerate() {
            let g = if self.fades != (0.0, 0.0) { self.gain(self.pushed + k as u64) } else { 1.0 };
            self.pending.extend(frame.iter().map(|&s| if g < 1.0 { (s as f32 * g) as i16 } else { s }));
        }
        self.pushed += (pcm.len() / self.ch) as u64;
        self.feed(false)?;
        Ok(self.pushed >= self.total)
    }

    fn silence(&mut self, frames: u64) -> Result<bool, String> {
        let zeros = vec![0i16; 4096 * self.ch];
        let mut left = frames;
        while left > 0 && self.pushed < self.total {
            let n = left.min(4096) as usize;
            self.push(&zeros[..n * self.ch])?;
            left -= n as u64;
        }
        Ok(self.pushed >= self.total)
    }

    fn drain(&mut self, wait_us: i64) -> Result<(usize, bool), String> {
        let (packets, format) = (&mut self.packets, &mut self.format);
        drain(&self.codec, wait_us, |ev| {
            match ev {
                Event::Format(f) => *format = Some(f),
                Event::Sample(data, pts, flags) => packets.push(Packet { data: data.to_vec(), pts, flags: flags & KEY_FRAME }),
            }
            Ok(())
        })
    }

    /// Queues full input buffers (4096 frames, the `max-input-size`); with `eos`, everything left and then the
    /// end-of-stream flag. Output is collected only when the input is full, as every codec call is a round trip.
    fn feed(&mut self, eos: bool) -> Result<(), String> {
        let chunk = 4096 * self.ch;
        let mut misses = 0;
        while self.pending.len() >= chunk || (eos && !self.eos_sent) {
            let (rate, ch) = (self.rate as u64, self.ch);
            let (pending, fed) = (&mut self.pending, &mut self.fed);
            let mut last = false;
            let queued = self.codec.queue_with(0, |buf| {
                let n = (buf.len() / 2 / ch * ch).min(pending.len());
                for (d, s) in buf.as_chunks_mut::<2>().0.iter_mut().zip(pending.drain(..n)) {
                    *d = s.to_le_bytes();
                }
                let pts = *fed * 1_000_000 / rate;
                *fed += (n / ch) as u64;
                last = eos && pending.is_empty();
                (n * 2, pts, if last { END_OF_STREAM } else { 0 })
            })?;
            self.eos_sent |= last;
            if queued {
                misses = 0;
                continue;
            }
            misses = if self.drain(WAIT_US)?.0 == 0 { misses + 1 } else { 0 };
            if misses > STALL_WAITS {
                return Err("The AAC encoder stopped responding.".into());
            }
        }
        Ok(())
    }

    /// Pads with silence to the video's length and returns the track format and packets.
    fn finish(mut self) -> Result<(MediaFormat, Vec<Packet>), String> {
        self.silence(self.total - self.pushed)?;
        self.feed(true)?;
        let mut idle = 0;
        loop {
            let (n, eos) = self.drain(WAIT_US)?;
            if eos {
                break;
            }
            idle = if n == 0 { idle + 1 } else { 0 };
            if idle > STALL_WAITS {
                return Err("The AAC encoder stopped responding.".into());
            }
        }
        Ok((self.format.ok_or("The AAC encoder gave no format.")?, self.packets))
    }
}

/// The export's audio: the song placed by `plan`, processed with `settings`.
pub(crate) struct AudioSrc {
    pub song: PathBuf,
    pub plan: AudioPlan,
    pub settings: AudioSettings,
}

/// Decodes the planned part of the song, handing 16-bit PCM to `sink` (which returns true when full).
fn decode_plan(song: &mut Song, plan: &AudioPlan, mut sink: impl FnMut(&[i16], u32, u16) -> Result<bool, String>) -> Result<(), String> {
    // never more than the output can hold, so a normalize pre-pass reads only the exported part
    let len_s = plan.len_s.unwrap_or(f64::INFINITY).min((plan.total_s - plan.delay_s).max(0.0));
    let mut taken = 0u64;
    song.decode(plan.seek_s, |pcm, rate, ch| {
        let max = (len_s * rate as f64).round() as u64;
        let left = max.saturating_sub(taken).min(usize::MAX as u64 / 4) as usize * ch as usize;
        let pcm = &pcm[..pcm.len().min(left)];
        taken += (pcm.len() / ch as usize) as u64;
        Ok(sink(pcm, rate, ch)? || taken >= max)
    })
}

/// Encodes the audio for `a.plan.total_s` seconds of output: EQ, normalize and volume on the song's PCM, then the
/// fades and padding on the output timeline. `None` when the song has no audio track.
fn encode_audio(a: &AudioSrc) -> Result<Option<(MediaFormat, Vec<Packet>)>, String> {
    let Some(mut song) = Song::open(&a.song)? else { return Ok(None) };
    let (plan, s) = (&a.plan, &a.settings);
    let eq = s.eq();
    let mut gain = s.volume / 100.0;
    let mut buf: Vec<f32> = Vec::new();
    if s.normalize {
        // a first pass finds the loudest sample after the EQ
        let mut peak = 0.0f32;
        let mut pre: Option<Processor> = None;
        decode_plan(&mut song, plan, |pcm, rate, ch| {
            let p = pre.get_or_insert_with(|| Processor::new(eq, 1.0, rate, ch as usize));
            buf.clear();
            buf.extend(pcm.iter().map(|&v| v as f32 / 32768.0));
            peak = peak.max(p.run(&mut buf));
            Ok(false)
        })?;
        gain *= audio::normalize_gain(peak);
        song = Song::open(&a.song)?.ok_or("The song lost its audio track.")?;
    }
    let neutral = eq == [0.0; 3] && gain == 1.0;
    let fades = (plan.fade_in_s, plan.fade_out_s);
    let mut aac: Option<Aac> = None;
    let mut proc: Option<Processor> = None;
    let mut out: Vec<i16> = Vec::new();
    decode_plan(&mut song, plan, |pcm, rate, ch| {
        if aac.is_none() {
            let mut e = Aac::new(rate, ch, (plan.total_s * rate as f64).round() as u64, fades)?;
            e.silence((plan.delay_s * rate as f64).round() as u64)?;
            aac = Some(e);
        }
        let enc = aac.as_mut().unwrap();
        if neutral {
            return enc.push(pcm);
        }
        let p = proc.get_or_insert_with(|| Processor::new(eq, gain, rate, ch as usize));
        buf.clear();
        buf.extend(pcm.iter().map(|&v| v as f32 / 32768.0));
        p.run(&mut buf);
        out.clear();
        out.extend(buf.iter().map(|&v| (v * 32767.0).round() as i16));
        enc.push(&out)
    })?;
    let enc = match aac {
        Some(e) => e,
        None => Aac::new(song.rate, song.channels, (plan.total_s * song.rate as f64).round() as u64, fades)?,
    };
    enc.finish().map(Some)
}

/// Writes the song alone as an M4A (AAC in MPEG-4), processed and placed by `a`.
pub(crate) fn write_m4a(out: &Path, a: &AudioSrc) -> Result<(), String> {
    let (format, packets) = encode_audio(a)?.ok_or_else(|| format!("{} has no audio track.", a.song.display()))?;
    let file = File::create(out).map_err(|e| format!("Could not create {}: {e}", out.display()))?;
    let mux = Muxer::new(file, None)?;
    let track = mux.add_track(&format)?;
    // SAFETY: valid muxer with its track added.
    check(unsafe { ffi::AMediaMuxer_start(mux.ptr.as_ptr()) }, "Starting the M4A muxer")?;
    for p in &packets {
        mux.write(track, &p.data, p.pts, p.flags)?;
    }
    // SAFETY: valid started muxer; it is deleted on drop.
    check(unsafe { ffi::AMediaMuxer_stop(mux.ptr.as_ptr()) }, "Finishing the M4A")
}

/// Track counts and length of a media file, read back with AMediaExtractor.
pub(crate) fn probe(path: &Path) -> Result<Probe, String> {
    let file = File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let len = file.metadata().map_err(|e| format!("Could not read {}: {e}", path.display()))?.len();
    // SAFETY: plain constructor.
    let ex = Extractor(NonNull::new(unsafe { ffi::AMediaExtractor_new() }).ok_or("Could not create a media extractor.")?);
    // SAFETY: the fd stays open while `file` lives, past every extractor call below.
    let st = unsafe { ffi::AMediaExtractor_setDataSourceFd(ex.0.as_ptr(), file.as_raw_fd(), 0, len as i64) };
    check(st, "Reading the file").map_err(|_| format!("Could not read {}: unsupported or damaged file.", path.display()))?;
    let mut p = Probe::default();
    // SAFETY: valid extractor.
    for i in 0..unsafe { ffi::AMediaExtractor_getTrackCount(ex.0.as_ptr()) } {
        // SAFETY: `i` is a valid track index; we own the returned format.
        let Some(mut f) = owned_format(unsafe { ffi::AMediaExtractor_getTrackFormat(ex.0.as_ptr(), i) }) else { continue };
        let us = f.i64("durationUs").unwrap_or(0);
        p.duration_s = p.duration_s.max(us as f64 / 1e6);
        match f.str("mime").unwrap_or_default() {
            m if m.starts_with("video/") => p.video += 1,
            m if m.starts_with("audio/") => p.audio += 1,
            _ => {}
        }
    }
    Ok(p)
}

/// Encoder input layout: luma stride and rows (slice height), and NV12 (semi-planar) or I420 (planar).
#[derive(Clone, Copy, Debug)]
struct Layout {
    stride: usize,
    rows: usize,
    nv12: bool,
}

impl Layout {
    fn size(self) -> usize {
        let luma = self.stride * self.rows;
        if self.nv12 { luma + self.stride * HEIGHT / 2 } else { luma + self.stride / 2 * (self.rows / 2 + HEIGHT / 2) }
    }
}

/// An H.264 encoder for 1080x1920 at 60 fps, fed with YUV 4:2:0 byte buffers.
fn video_encoder() -> Result<(Codec, Layout), String> {
    let mut last = String::new();
    for color in [COLOR_NV12, COLOR_I420] {
        let codec = Codec::new("video/avc", true)?;
        let mut f = MediaFormat::new();
        f.set_str("mime", "video/avc");
        f.set_i32("width", WIDTH as i32);
        f.set_i32("height", HEIGHT as i32);
        f.set_i32("color-format", color);
        f.set_i32("bitrate", VIDEO_BITRATE);
        f.set_i32("frame-rate", FPS as i32);
        f.set_i32("i-frame-interval", 1);
        // BT.709, limited range, SDR: what rgba_to_yuv writes
        f.set_i32("color-standard", 1);
        f.set_i32("color-range", 2);
        f.set_i32("color-transfer", 3);
        if let Err(e) = codec.configure(&f, true) {
            last = e;
            continue;
        }
        let input = codec.input_format();
        let get = |k: &str| input.as_ref().and_then(|f| f.i32(k)).filter(|&v| v > 0);
        let nv12 = match get("color-format") {
            Some(COLOR_NV12) => true,
            Some(COLOR_I420) => false,
            _ => color == COLOR_NV12,
        };
        let stride = get("stride").map_or(WIDTH, |v| (v as usize).max(WIDTH));
        let rows = get("slice-height").map_or(HEIGHT, |v| (v as usize).max(HEIGHT));
        codec.start()?;
        return Ok((codec, Layout { stride, rows, nv12 }));
    }
    Err(format!("The H.264 encoder does not accept 1080x1920 at 60 fps: {last}"))
}

/// Opaque premultiplied RGBA (1080x1920) to NV12 or I420 in `layout`, BT.709 limited range, 16.16 fixed point.
fn rgba_to_yuv(rgba: &[u8], layout: Layout, out: &mut [u8]) {
    let (w, s) = (WIDTH, layout.stride);
    let (luma, chroma) = out.split_at_mut(s * layout.rows);
    for (row, px) in rgba.chunks_exact(w * 4).take(HEIGHT).enumerate() {
        for (d, p) in luma[row * s..row * s + w].iter_mut().zip(px.as_chunks::<4>().0) {
            let y = 11_966 * p[0] as u32 + 40_254 * p[1] as u32 + 4_064 * p[2] as u32;
            *d = ((y + (16 << 16) + (1 << 15)) >> 16) as u8;
        }
    }
    let half = s / 2;
    let v_plane = half * (layout.rows / 2);
    for cy in 0..HEIGHT / 2 {
        let top = rgba[2 * cy * w * 4..][..w * 4].as_chunks::<8>().0;
        let bottom = rgba[(2 * cy + 1) * w * 4..][..w * 4].as_chunks::<8>().0;
        for (cx, (a, b)) in top.iter().zip(bottom).enumerate() {
            // sums of the 2x2 block, so the result is shifted by two more bits
            let r = (a[0] as i32 + a[4] as i32 + b[0] as i32 + b[4] as i32) as i64;
            let g = (a[1] as i32 + a[5] as i32 + b[1] as i32 + b[5] as i32) as i64;
            let bl = (a[2] as i32 + a[6] as i32 + b[2] as i32 + b[6] as i32) as i64;
            let round = (128 << 18) + (1 << 17);
            let u = ((-6_597 * r - 22_187 * g + 28_784 * bl + round) >> 18).clamp(0, 255) as u8;
            let v = ((28_784 * r - 26_147 * g - 2_637 * bl + round) >> 18).clamp(0, 255) as u8;
            if layout.nv12 {
                let i = cy * s + 2 * cx;
                chroma[i] = u;
                chroma[i + 1] = v;
            } else {
                chroma[cy * half + cx] = u;
                chroma[v_plane + cy * half + cx] = v;
            }
        }
    }
}

/// AMediaMuxer writing an MP4. Audio packets are encoded up front and interleaved with the video by time.
struct Muxer {
    ptr: NonNull<ffi::AMediaMuxer>,
    _file: File,
    audio: Option<(MediaFormat, VecDeque<Packet>)>,
    tracks: Option<(usize, Option<usize>)>,
}

impl Muxer {
    fn new(file: File, audio: Option<(MediaFormat, Vec<Packet>)>) -> Result<Muxer, String> {
        // SAFETY: the fd stays open as long as the muxer keeps the file.
        let ptr = unsafe { ffi::AMediaMuxer_new(file.as_raw_fd(), ffi::OutputFormat::AMEDIAMUXER_OUTPUT_FORMAT_MPEG_4) };
        let ptr = NonNull::new(ptr).ok_or("Could not create the MP4 muxer.")?;
        Ok(Muxer { ptr, _file: file, audio: audio.map(|(f, p)| (f, p.into())), tracks: None })
    }

    fn add_track(&self, f: &MediaFormat) -> Result<usize, String> {
        // SAFETY: valid muxer and format.
        let t = unsafe { ffi::AMediaMuxer_addTrack(self.ptr.as_ptr(), f.as_ptr()) };
        usize::try_from(t).map_err(|_| format!("The MP4 muxer refused a track ({t})."))
    }

    /// Adds the tracks and starts, once the video encoder knows its format.
    fn start(&mut self, video: &MediaFormat) -> Result<(), String> {
        if self.tracks.is_some() {
            return Ok(());
        }
        let v = self.add_track(video)?;
        let a = self.audio.as_ref().map(|(f, _)| self.add_track(f)).transpose()?;
        // SAFETY: valid muxer with its tracks added.
        check(unsafe { ffi::AMediaMuxer_start(self.ptr.as_ptr()) }, "Starting the MP4 muxer")?;
        self.tracks = Some((v, a));
        Ok(())
    }

    fn write(&self, track: usize, data: &[u8], pts: i64, flags: u32) -> Result<(), String> {
        let info = ffi::AMediaCodecBufferInfo { offset: 0, size: data.len() as i32, presentationTimeUs: pts, flags };
        // SAFETY: valid started muxer; `data` and `info` live through the call.
        check(unsafe { ffi::AMediaMuxer_writeSampleData(self.ptr.as_ptr(), track, data.as_ptr(), &info) }, "Writing the MP4")
    }

    /// Writes queued audio up to `until_us` (everything with `None`).
    fn write_audio(&mut self, until_us: Option<i64>) -> Result<(), String> {
        let Some((_, Some(track))) = self.tracks else { return Ok(()) };
        loop {
            let Some((_, queue)) = &mut self.audio else { return Ok(()) };
            if queue.front().is_none_or(|p| until_us.is_some_and(|t| p.pts > t)) {
                return Ok(());
            }
            let p = queue.pop_front().unwrap();
            self.write(track, &p.data, p.pts, p.flags)?;
        }
    }

    fn on_video(&mut self, ev: Event) -> Result<(), String> {
        match ev {
            Event::Format(f) => self.start(&f),
            Event::Sample(data, pts, flags) => {
                let Some((track, _)) = self.tracks else { return Err("The video encoder sent frames before its format.".into()) };
                self.write(track, data, pts, flags & KEY_FRAME)?;
                self.write_audio(Some(pts))
            }
        }
    }

    fn finish(mut self) -> Result<(), String> {
        if self.tracks.is_none() {
            return Err("The video encoder produced no frames.".into());
        }
        self.write_audio(None)?;
        // SAFETY: valid started muxer; it is deleted on drop.
        check(unsafe { ffi::AMediaMuxer_stop(self.ptr.as_ptr()) }, "Finishing the MP4")
    }
}

impl Drop for Muxer {
    fn drop(&mut self) {
        // SAFETY: the muxer is ours.
        unsafe { ffi::AMediaMuxer_delete(self.ptr.as_ptr()) };
    }
}

/// Same shape as the desktop ffmpeg pipe: the frame sender and the writer thread.
pub(crate) type Pipe = ((), SyncSender<Vec<u8>>, JoinHandle<Result<(), String>>);

/// Starts the MP4 writer: send it opaque RGBA frames (1080x1920), then drop the sender; the thread
/// finishes the file at `out` and returns. A full channel holds `cap` frames.
pub(crate) fn spawn_mp4(out: PathBuf, audio: Option<AudioSrc>, cap: usize) -> Pipe {
    let (tx, rx) = std::sync::mpsc::sync_channel(cap);
    let writer = std::thread::spawn(move || write_mp4(&out, audio, rx));
    ((), tx, writer)
}

fn write_mp4(out: &Path, audio: Option<AudioSrc>, rx: Receiver<Vec<u8>>) -> Result<(), String> {
    let audio = match audio {
        Some(a) => encode_audio(&a)?,
        None => None,
    };
    let (codec, layout) = video_encoder()?;
    let file = File::create(out).map_err(|e| format!("Could not create {}: {e}", out.display()))?;
    let mut mux = Muxer::new(file, audio)?;
    let mut yuv = vec![0u8; layout.size()];
    let mut n = 0u64;
    let pts = |n: u64| (n as f64 * 1e6 / FPS).round() as u64;
    for rgba in rx {
        rgba_to_yuv(&rgba, layout, &mut yuv);
        queue_frame(&codec, &mut mux, &yuv, pts(n), 0)?;
        n += 1;
    }
    queue_frame(&codec, &mut mux, &[], pts(n), END_OF_STREAM)?;
    let mut idle = 0;
    loop {
        let (k, eos) = drain(&codec, WAIT_US, |ev| mux.on_video(ev))?;
        if eos {
            break;
        }
        idle = if k == 0 { idle + 1 } else { 0 };
        if idle > STALL_WAITS {
            return Err("The H.264 encoder stopped responding.".into());
        }
    }
    drop(codec);
    mux.finish()
}

/// Queues one frame (or the end of the stream), writing finished output while the encoder is busy.
fn queue_frame(codec: &Codec, mux: &mut Muxer, data: &[u8], pts: u64, flags: u32) -> Result<(), String> {
    let mut misses = 0;
    loop {
        drain(codec, 0, |ev| mux.on_video(ev))?;
        let mut small = None;
        let queued = codec.queue_with(WAIT_US, |buf| {
            if buf.len() < data.len() {
                small = Some(buf.len());
                return (0, pts, flags);
            }
            buf[..data.len()].copy_from_slice(data);
            (data.len(), pts, flags)
        })?;
        if let Some(len) = small {
            return Err(format!("The H.264 encoder's input buffer is too small ({len} < {} bytes).", data.len()));
        }
        if queued {
            return Ok(());
        }
        misses += 1;
        if misses > STALL_WAITS {
            return Err("The H.264 encoder stopped responding.".into());
        }
    }
}
