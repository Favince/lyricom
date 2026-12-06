use crate::audio;
use crate::cover::{self, Size};
use crate::project::{self, Project, Resolved, SongClip};
use crate::render::{Font, FrameParams, Media, Scene, Stepper, Surface};
use crate::timeline::Timeline;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "android"))]
use std::collections::HashSet;
#[cfg(not(target_os = "android"))]
use std::ffi::OsString;
#[cfg(not(target_os = "android"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tiny_skia::Pixmap;

pub const FPS: f64 = 60.0;
/// Longest video we render: 30 minutes.
pub const MAX_FRAMES: usize = 30 * 60 * 60;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Format {
    Mp4,
    Mkv,
    WebM,
    Gif,
    PngSeq,
    /// ProRes 4444 in a .mov, with straight alpha.
    ProRes,
    /// The song alone, with the audio settings applied.
    Wav,
    Mp3,
    /// AAC in an MPEG-4 audio file.
    M4a,
    /// One PNG of the frame at `ExportSettings::frame_ms`.
    Frame,
}

impl Format {
    pub const ALL: [Format; 10] = [
        Format::Mp4,
        Format::Mkv,
        Format::WebM,
        Format::Gif,
        Format::PngSeq,
        Format::ProRes,
        Format::Wav,
        Format::Mp3,
        Format::M4a,
        Format::Frame,
    ];

    /// File extension; empty for a PNG sequence, which goes to a folder.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Mkv => "mkv",
            Format::WebM => "webm",
            Format::Gif => "gif",
            Format::PngSeq => "",
            Format::ProRes => "mov",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
            Format::M4a => "m4a",
            Format::Frame => "png",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4 (H.264)",
            Format::Mkv => "MKV (H.264)",
            Format::WebM => "WebM (VP9 + Opus)",
            Format::Gif => "GIF (540 px)",
            Format::PngSeq => "PNG sequence",
            Format::ProRes => "ProRes 4444 MOV (alpha)",
            Format::Wav => "WAV audio only",
            Format::Mp3 => "MP3 audio only",
            Format::M4a => "M4A audio only (AAC)",
            Format::Frame => "PNG still (frame at the playhead)",
        }
    }

    /// A video that can carry the song.
    pub fn has_audio(self) -> bool {
        matches!(self, Format::Mp4 | Format::Mkv | Format::WebM | Format::ProRes)
    }

    /// The song alone, no picture.
    pub fn is_audio(self) -> bool {
        matches!(self, Format::Wav | Format::Mp3 | Format::M4a)
    }

    pub fn is_sequence(self) -> bool {
        self == Format::PngSeq
    }

    /// Moving pictures: every format but audio-only and the single frame.
    pub fn is_video(self) -> bool {
        !self.is_audio() && self != Format::Frame
    }

    /// What the phone app can export (no ffmpeg there).
    pub fn on_android(self) -> bool {
        matches!(self, Format::Mp4 | Format::Gif | Format::PngSeq | Format::M4a | Format::Frame)
    }

    /// Parses a CLI / MCP name: mp4, mkv, webm, gif, png, prores, wav, mp3, m4a, frame (or an extension like mov).
    pub fn parse(s: &str) -> Option<Format> {
        Some(match s.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "mp4" => Format::Mp4,
            "mkv" => Format::Mkv,
            "webm" => Format::WebM,
            "gif" => Format::Gif,
            "png" | "pngseq" | "png-seq" | "png_seq" => Format::PngSeq,
            "prores" | "mov" => Format::ProRes,
            "wav" => Format::Wav,
            "mp3" => Format::Mp3,
            "m4a" | "aac" => Format::M4a,
            "frame" | "still" => Format::Frame,
            _ => return None,
        })
    }
}

fn command(exe: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// `file:` plus the absolute path, so ffmpeg reads it as a local file and never as a URL or other protocol.
#[cfg(not(target_os = "android"))]
fn file_arg(p: &Path) -> Result<OsString, String> {
    let abs = std::path::absolute(p).map_err(|e| format!("Bad path {}: {e}", p.display()))?;
    let mut s = OsString::from("file:");
    s.push(abs.as_os_str());
    Ok(s)
}

/// Adds an ffmpeg input restricted to the local file protocol. `song` must have passed `project::local_path`.
#[cfg(not(target_os = "android"))]
fn song_input(cmd: &mut Command, song: &Path) -> Result<(), String> {
    cmd.args(["-protocol_whitelist", "file", "-i"]).arg(file_arg(song)?);
    Ok(())
}

/// Finds ffmpeg on PATH or in the winget install folder.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let on_path = PathBuf::from("ffmpeg");
    if command(&on_path)
        .args(["-nostdin", "-version"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return Some(on_path);
    }
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WinGet");
    let link = local.join(r"Links\ffmpeg.exe");
    if link.exists() {
        return Some(link);
    }
    for pkg in std::fs::read_dir(local.join("Packages")).ok()?.flatten() {
        if !pkg.file_name().to_string_lossy().to_lowercase().contains("ffmpeg") {
            continue;
        }
        for sub in std::fs::read_dir(pkg.path()).ok()?.flatten() {
            let exe = sub.path().join(r"bin\ffmpeg.exe");
            if exe.exists() {
                return Some(exe);
            }
        }
    }
    None
}

/// The media backend to pass wherever an `ffmpeg` path is asked for (`analyze_song`, `extract_audio`,
/// `project_beats`, `Job::ffmpeg`). Desktop: ffmpeg from `find_ffmpeg`, `None` when it is missing.
/// Android: always available; it is an empty path that is ignored, because songs and videos go through the
/// NDK media APIs (MP4 and PNG sequence exports only).
pub fn media_backend() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    return Some(PathBuf::new());
    #[cfg(not(target_os = "android"))]
    find_ffmpeg()
}

/// Temp WAV for one song in this process, so different songs or app instances never clobber each other.
pub fn preview_wav_path(song: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    song.hash(&mut h);
    std::env::temp_dir().join(format!("lyricom_preview_{}_{:016x}.wav", std::process::id(), h.finish()))
}

/// Decodes the song to a WAV in the temp dir so the preview player can read any format ffmpeg can.
pub fn extract_audio(ffmpeg: &Path, song: &Path) -> Result<PathBuf, String> {
    let out = preview_wav_path(song);
    extract_to(ffmpeg, song, &out)?;
    Ok(out)
}

#[cfg(target_os = "android")]
fn extract_to(_ffmpeg: &Path, song: &Path, out: &Path) -> Result<(), String> {
    project::local_path(song)?;
    crate::media_android::decode_to_wav(song, out)
}

#[cfg(not(target_os = "android"))]
fn extract_to(ffmpeg: &Path, song: &Path, out: &Path) -> Result<(), String> {
    project::local_path(song)?;
    let mut cmd = command(ffmpeg);
    cmd.args(["-nostdin", "-y", "-v", "error"]);
    song_input(&mut cmd, song)?;
    let st = cmd
        .args(["-vn", "-ac", "2", "-ar", "44100", "-f", "wav"])
        .arg(file_arg(out)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    if !st.status.success() {
        return Err(format!("ffmpeg could not read the song: {}", String::from_utf8_lossy(&st.stderr).trim()));
    }
    Ok(())
}

/// Waveform resolution of `SongInfo::peaks`, in seconds.
pub const PEAK_S: f64 = 0.02;

pub struct SongInfo {
    /// Decoded song, for the preview player.
    pub wav: PathBuf,
    /// Loudest sample per 20 ms of song, 0..1.
    pub peaks: Vec<f32>,
    /// Onset (beat) times in song seconds.
    pub onsets_s: Vec<f64>,
    pub duration_s: f64,
}

/// Decodes the song for preview and finds its waveform peaks and beats.
pub fn analyze_song(ffmpeg: &Path, song: &Path) -> Result<SongInfo, String> {
    let wav = extract_audio(ffmpeg, song)?;
    let (mono, rate) = audio::decode_wav(&wav)?;
    Ok(SongInfo {
        peaks: audio::peaks(&mono, rate, PEAK_S),
        onsets_s: audio::onsets(&mono, rate),
        duration_s: mono.len() as f64 / rate as f64,
        wav,
    })
}

/// Beat times in timeline ms for headless renders. Empty when nothing in the project uses beats or there is no song.
/// Decodes to its own temp file so it never clobbers the GUI's preview WAV.
pub fn project_beats(ffmpeg: Option<&Path>, project: &Project, tl: &Timeline) -> Result<Vec<f64>, String> {
    #[cfg(target_os = "android")]
    let ffmpeg = Some(ffmpeg.unwrap_or(Path::new("")));
    let (Some(ff), Some(song)) = (ffmpeg, &project.song) else { return Ok(Vec::new()) };
    if !project.uses_beats() {
        return Ok(Vec::new());
    }
    let wav = std::env::temp_dir().join(format!("lyricom_beats_{}.wav", std::process::id()));
    extract_to(ff, song, &wav)?;
    let decoded = audio::decode_wav(&wav);
    let _ = std::fs::remove_file(&wav);
    let (mono, rate) = decoded?;
    Ok(project.audio_beats(tl, &audio::onsets(&mono, rate)))
}

/// NVIDIA hardware encoding frees the CPU for rendering.
#[cfg(not(target_os = "android"))]
fn has_nvenc(ffmpeg: &Path) -> bool {
    command(ffmpeg)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=black:s=256x256:r=60",
            "-frames:v",
            "1",
            "-c:v",
            "h264_nvenc",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Fails with a clear message when this ffmpeg build lacks one of `need`.
#[cfg(not(target_os = "android"))]
fn check_encoders(ffmpeg: &Path, need: &[&str]) -> Result<(), String> {
    if need.is_empty() {
        return Ok(());
    }
    let out = command(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    let list = String::from_utf8_lossy(&out.stdout);
    let have: HashSet<&str> = list.lines().filter_map(|l| l.split_whitespace().nth(1)).collect();
    let missing: Vec<&str> = need.iter().copied().filter(|n| !have.contains(n)).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("This ffmpeg build has no {} encoder. Install a full build, e.g. winget install Gyan.FFmpeg", missing.join(" / ")))
    }
}

pub struct Job {
    /// From `media_backend`; ignored on Android.
    pub ffmpeg: PathBuf,
    /// Output file, or a folder for a PNG sequence.
    pub out: PathBuf,
    /// Format and audio come from `project.export`.
    pub project: Project,
    pub font: Font,
    pub media: Arc<Media>,
    /// Beat times in timeline ms.
    pub beats: Vec<f64>,
}

pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
    pub result: Mutex<Option<Result<PathBuf, String>>>,
    /// The post-export check, set before `result`: what was verified, or the problems found.
    pub check: Mutex<Option<Result<String, String>>>,
    pub started: Instant,
}

/// What a finished render should look like, for `verify`.
struct Done {
    out: PathBuf,
    /// Seconds of video or audio.
    expected_s: f64,
    /// PNG files a sequence should have.
    frames: usize,
    /// A sound track should be there.
    audio: bool,
}

pub fn start(job: Job) -> Arc<Progress> {
    let prog = Arc::new(Progress {
        done: AtomicUsize::new(0),
        total: AtomicUsize::new(0),
        cancel: AtomicBool::new(false),
        result: Mutex::new(None),
        check: Mutex::new(None),
        started: Instant::now(),
    });
    let p = prog.clone();
    std::thread::spawn(move || {
        let (ffmpeg, fmt) = (job.ffmpeg.clone(), job.project.export.format);
        let r = run(job, &p).map(|d| {
            *p.check.lock().unwrap() = Some(verify(&ffmpeg, fmt, &d));
            d.out
        });
        *p.result.lock().unwrap() = Some(r);
    });
    prog
}

/// Start and end of the exported video in timeline ms.
pub fn video_span(project: &Project, tl: &Timeline) -> (f64, f64) {
    let start = project.video_start(tl);
    let audio_end = project.song_clip.filter(|_| project.song.is_some()).map_or(0.0, SongClip::end_s);
    let media_end = project
        .photo_clips
        .values()
        .map(|c| c.end_s)
        .chain(project.layers.iter().filter(|layer| layer.visible).map(|layer| layer.end_s))
        .fold(audio_end, f64::max);
    let end = project.look.end_t(tl);
    (start, if media_end > 0.0 { end.max(start + media_end * 1000.0) } else { end })
}

/// A still-frame time must be a finite number inside the video.
pub fn check_frame_time(project: &Project, t: f64) -> Result<(), String> {
    let (start, end) = video_span(project, &project.timeline());
    if t.is_finite() && (start..=end).contains(&t) {
        Ok(())
    } else {
        Err(format!("The frame time must be between {start:.0} and {end:.0} ms (got {t})"))
    }
}

/// Output path and format for a render: `format` (a CLI / MCP name) wins, else the extension of `out`,
/// else `default`. A file output without an extension gets the format's.
pub fn resolve_output(out: &Path, format: Option<&str>, default: Format) -> Result<(PathBuf, Format), String> {
    let ext = out.extension().map(|e| e.to_string_lossy().to_string());
    let fmt = match format {
        Some(f) => {
            Format::parse(f).ok_or_else(|| format!("Unknown format '{f}'; use mp4, mkv, webm, gif, png, prores, wav, mp3, m4a or frame"))?
        }
        None => ext.as_deref().and_then(Format::parse).unwrap_or(default),
    };
    let mut out = out.to_path_buf();
    if !fmt.is_sequence() && ext.is_none() {
        out.set_extension(fmt.ext());
    }
    Ok((out, fmt))
}

/// Refuses to replace an existing file unless `overwrite`.
pub fn check_new_file(path: &Path, overwrite: bool) -> Result<(), String> {
    if !overwrite && path.exists() {
        return Err(format!("{} already exists. Use overwrite / --force to replace it.", path.display()));
    }
    Ok(())
}

/// Refuses to replace an existing video, or to write a PNG sequence into a non-empty folder, unless `overwrite`.
pub fn check_out(out: &Path, fmt: Format, overwrite: bool) -> Result<(), String> {
    if !fmt.is_sequence() {
        return check_new_file(out, overwrite);
    }
    if overwrite {
        return Ok(());
    }
    match std::fs::read_dir(out).map(|mut d| d.next().is_some()) {
        Ok(true) => Err(format!("{} is not empty. Use overwrite / --force to write frames into it anyway.", out.display())),
        Ok(false) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot write frames to {}: {e}", out.display())),
    }
}

/// Where ffmpeg writes while encoding: `<name>.partial.<ext>` next to `out`, renamed over `out` only on success.
fn partial_path(out: &Path, fmt: Format) -> PathBuf {
    let stem = out.file_stem().map_or_else(|| "lyricom".into(), |s| s.to_string_lossy().to_string());
    let ext = out.extension().map_or_else(|| fmt.ext().to_string(), |e| e.to_string_lossy().to_string());
    out.with_file_name(format!("{stem}.partial.{ext}"))
}

fn scene<'a>(tl: &'a Timeline, r: &'a Resolved, project: &'a Project, beats: &'a [f64], media: &'a Media) -> Scene<'a> {
    Scene {
        tl,
        look: &r.look,
        fx: &r.fx,
        lines: &project.lines,
        beats,
        media,
        photo_clips: Some((&project.photo_clips, project.video_start(tl))),
        layers: &project.layers,
    }
}

/// One still frame at timeline time `t`, with the camera settled, keyframes applied and the fade. Premultiplied RGBA.
pub fn render_frame(project: &Project, font: &Font, media: &Media, beats: &[f64], t: f64, scale: f32, transparent: bool) -> Pixmap {
    let tl = project.timeline();
    let (start, end) = video_span(project, &tl);
    let mut font = font.clone();
    font.prepare(tl.text.iter().copied().chain(project.look.chars()).chain(project.layers.iter().flat_map(|layer| layer.chars())));
    let r = project.resolve(t);
    let sc = scene(&tl, &r, project, beats, media);
    let mut st = Stepper::default();
    st.settle(&font, &sc, t, r.cam);
    let p = st.step(&font, &sc, t, 0.0, true, r.cam, t).with_fade(r.look.fade_at(t, start, end));
    let mut s = if transparent { Surface::new_transparent(scale) } else { Surface::new(scale) };
    s.draw(&font, &sc, &p);
    s.frame
}

/// Premultiplied RGBA to straight RGBA, for encoders that expect straight alpha.
fn unpremultiply(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        match a {
            0 => px[..3].fill(0),
            255 => {}
            _ => {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    out
}

/// Where and how the song plays in an export, in output seconds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AudioPlan {
    /// Song second the output's audio starts from.
    pub seek_s: f64,
    /// How much of the song plays; `None` plays on until the song or the output ends.
    pub len_s: Option<f64>,
    /// Silence before the song starts.
    pub delay_s: f64,
    /// Length of the output.
    pub total_s: f64,
    pub fade_in_s: f64,
    pub fade_out_s: f64,
    /// Pad with silence up to `total_s`, as a video does; off for the whole-song audio export.
    pub pad: bool,
}

/// The audio of an output `secs` long that follows the video: trimmed and placed by `song_clip`, else
/// from `offset_s`, padded with silence.
pub fn audio_plan(project: &Project, secs: f64) -> AudioPlan {
    let (fade_in_s, fade_out_s) = project.audio.fades(project.look.fade);
    let (seek_s, len_s, delay_s) = match project.song_clip {
        Some(c) => (c.in_s, Some(c.out_s - c.in_s), c.start_s),
        None => (project.offset_s, None, 0.0),
    };
    AudioPlan { seek_s, len_s, delay_s, total_s: secs, fade_in_s, fade_out_s, pad: true }
}

/// The whole trimmed song (`song_clip`, else `offset_s` to the end) for an audio-only export, without the
/// video's placement and padding. `duration_s` is the song's length. `None` when the trim is outside the song.
pub fn song_plan(project: &Project, duration_s: f64) -> Option<AudioPlan> {
    let c = project.audio_clip(duration_s)?;
    let (fade_in_s, fade_out_s) = project.audio.fades(project.look.fade);
    let len = c.out_s - c.in_s;
    Some(AudioPlan { seek_s: c.in_s, len_s: Some(len), delay_s: 0.0, total_s: len, fade_in_s, fade_out_s, pad: false })
}

/// The ffmpeg `-af` chain for `plan` with the audio settings: trim, EQ, loudness normalize, volume, delay and
/// padding, fades. The same steps, in the same order, as the phone's `audio::Processor` + `audio::fade_gain`.
pub fn audio_filter(plan: &AudioPlan, a: &project::AudioSettings) -> String {
    let mut f: Vec<String> = Vec::new();
    if let Some(d) = plan.len_s {
        f.push(format!("atrim=duration={d:.6}"));
        f.push("asetpts=PTS-STARTPTS".into());
    }
    for (k, (name, g)) in ["bass", "equalizer", "treble"].into_iter().zip(a.eq()).enumerate() {
        if g != 0.0 {
            let (hz, q) = audio::EQ_BANDS[k];
            f.push(format!("{name}=f={hz}:t=q:w={q}:g={g}"));
        }
    }
    if a.normalize {
        // loudnorm resamples to 192 kHz internally; bring it back to a normal rate
        f.push("loudnorm=I=-14:TP=-1:LRA=11".into());
        f.push("aresample=48000".into());
    }
    if a.volume != 100.0 {
        f.push(format!("volume={:.3}", a.volume / 100.0));
    }
    if plan.pad {
        if plan.len_s.is_some() {
            f.push(format!("adelay={}:all=1", (plan.delay_s * 1000.0).round() as u64));
        }
        f.push("apad".into());
    }
    if plan.fade_in_s > 0.0 {
        f.push(format!("afade=t=in:st=0:d={:.3}", plan.fade_in_s));
    }
    if plan.fade_out_s > 0.0 {
        f.push(format!("afade=t=out:st={:.3}:d={:.3}", (plan.total_s - plan.fade_out_s).max(0.0), plan.fade_out_s));
    }
    if f.is_empty() { "anull".into() } else { f.join(",") }
}

/// The ffmpeg command for `fmt`, reading raw RGBA frames from stdin. The output path is added by the caller.
#[cfg(not(target_os = "android"))]
fn encode_cmd(
    ffmpeg: &Path,
    fmt: Format,
    audio: Option<(&Path, &AudioPlan, &project::AudioSettings)>,
    gif_fps: u32,
) -> Result<Command, String> {
    match fmt {
        Format::WebM => check_encoders(ffmpeg, if audio.is_some() { &["libvpx-vp9", "libopus"] } else { &["libvpx-vp9"] })?,
        Format::ProRes => check_encoders(ffmpeg, &["prores_ks"])?,
        Format::PngSeq | Format::Frame => return Err("PNG frames are written without ffmpeg.".into()),
        f if f.is_audio() => return Err("Audio-only exports use audio_cmd.".into()),
        _ => {}
    }
    let mut cmd = command(ffmpeg);
    cmd.args(["-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "1080x1920", "-r", "60", "-i", "-"]);
    if let Some((song, plan, _)) = audio {
        cmd.args(["-ss", &format!("{:.3}", plan.seek_s)]);
        song_input(&mut cmd, song)?;
        cmd.args(["-map", "0:v:0", "-map", "1:a:0?"]);
    }
    match fmt {
        Format::Mp4 | Format::Mkv => {
            if has_nvenc(ffmpeg) {
                cmd.args(["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "vbr", "-cq", "19", "-b:v", "0"]);
            } else {
                cmd.args(["-c:v", "libx264", "-preset", "medium", "-crf", "18"]);
            }
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        Format::WebM => {
            cmd.args(["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "30", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4"]);
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        Format::Gif => {
            let graph = format!("[0:v]fps={gif_fps},scale=540:-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse");
            cmd.args(["-filter_complex", &graph, "-loop", "0"]);
        }
        Format::ProRes => {
            cmd.args(["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le", "-vendor", "apl0"]);
        }
        _ => unreachable!(),
    }
    if let Some((_, plan, settings)) = audio {
        if fmt == Format::WebM {
            cmd.args(["-c:a", "libopus", "-b:a", "160k"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }
        // padded with silence so a song that ends first never cuts the outro; -t ends the audio with the video
        cmd.args(["-af", &audio_filter(plan, settings), "-t", &format!("{:.3}", plan.total_s)]);
    }
    if matches!(fmt, Format::Mp4 | Format::ProRes) {
        cmd.args(["-movflags", "+faststart"]);
    }
    Ok(cmd)
}

/// The ffmpeg command for an audio-only export of `song`. The output path is added by the caller.
#[cfg(not(target_os = "android"))]
fn audio_cmd(ffmpeg: &Path, fmt: Format, song: &Path, plan: &AudioPlan, a: &project::AudioSettings) -> Result<Command, String> {
    if fmt == Format::Mp3 {
        check_encoders(ffmpeg, &["libmp3lame"])?;
    }
    let mut cmd = command(ffmpeg);
    cmd.args(["-nostdin", "-y", "-ss", &format!("{:.3}", plan.seek_s)]);
    song_input(&mut cmd, song)?;
    cmd.args(["-map", "0:a:0", "-vn", "-af", &audio_filter(plan, a), "-t", &format!("{:.3}", plan.total_s)]);
    match fmt {
        Format::Wav => cmd.args(["-c:a", "pcm_s16le"]),
        Format::Mp3 => cmd.args(["-c:a", "libmp3lame", "-b:a", "256k"]),
        Format::M4a => cmd.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]),
        _ => return Err(format!("{} is not an audio format.", fmt.label())),
    };
    Ok(cmd)
}

/// Length and track counts of a media file.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Probe {
    pub duration_s: f64,
    pub video: usize,
    pub audio: usize,
}

/// Parses `ffprobe -show_entries format=duration:stream=codec_type -of default=nw=1`.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn parse_ffprobe(text: &str) -> Option<Probe> {
    let mut p = Probe::default();
    let mut dur = None;
    for l in text.lines() {
        match l.trim().split_once('=') {
            Some(("codec_type", "video")) => p.video += 1,
            Some(("codec_type", "audio")) => p.audio += 1,
            Some(("duration", d)) => dur = d.trim().parse::<f64>().ok(),
            _ => {}
        }
    }
    p.duration_s = dur?;
    Some(p)
}

/// Parses the stream summary `ffmpeg -i <file>` prints ("Duration: 00:01:02.50", "Stream #0:0...: Video:").
#[cfg_attr(target_os = "android", allow(dead_code))]
fn parse_ffmpeg_info(text: &str) -> Option<Probe> {
    let mut p = Probe::default();
    let mut dur = None;
    for l in text.lines() {
        let l = l.trim();
        if let Some(rest) = l.strip_prefix("Duration: ") {
            let hms = rest.split(',').next()?;
            let mut s = 0.0;
            for part in hms.split(':') {
                s = s * 60.0 + part.trim().parse::<f64>().ok()?;
            }
            dur = Some(s);
        } else if l.starts_with("Stream #") {
            if l.contains(": Video:") {
                p.video += 1;
            } else if l.contains(": Audio:") {
                p.audio += 1;
            }
        }
    }
    p.duration_s = dur?;
    Some(p)
}

/// ffprobe next to `ffmpeg` (or on PATH), else `ffmpeg -i`.
#[cfg(not(target_os = "android"))]
fn probe_ffmpeg(ffmpeg: &Path, path: &Path) -> Result<Probe, String> {
    let name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    let ffprobe = match ffmpeg.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(name),
        None => PathBuf::from("ffprobe"),
    };
    let arg = file_arg(path)?;
    let out = command(&ffprobe)
        .args(["-v", "error", "-show_entries", "format=duration:stream=codec_type", "-of", "default=nw=1"])
        .arg(&arg)
        .stdin(Stdio::null())
        .output();
    if let Ok(o) = out
        && o.status.success()
        && let Some(p) = parse_ffprobe(&String::from_utf8_lossy(&o.stdout))
    {
        return Ok(p);
    }
    let o = command(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-i"])
        .arg(&arg)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    parse_ffmpeg_info(&String::from_utf8_lossy(&o.stderr)).ok_or_else(|| format!("Could not read {}.", path.display()))
}

/// Length and tracks of a song or an exported file: ffprobe on the desktop, AMediaExtractor on the phone.
pub fn probe(ffmpeg: &Path, path: &Path) -> Result<Probe, String> {
    #[cfg(target_os = "android")]
    {
        let _ = ffmpeg;
        crate::media_android::probe(path)
    }
    #[cfg(not(target_os = "android"))]
    probe_ffmpeg(ffmpeg, path)
}

/// Length of a GIF from its frame delays (the phone's extractor does not read GIFs).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn probe_gif(path: &Path) -> Result<Probe, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    let mut d = opts.read_info(std::io::BufReader::new(f)).map_err(|e| format!("The GIF is damaged: {e}"))?;
    let mut cs = 0u64;
    while let Some(fr) = d.next_frame_info().map_err(|e| format!("The GIF is damaged: {e}"))? {
        cs += fr.delay as u64;
    }
    Ok(Probe { duration_s: cs as f64 / 100.0, video: 1, audio: 0 })
}

/// Longest allowed gap between the expected and the measured length of an export.
pub const CHECK_TOLERANCE_S: f64 = 0.2;

/// Human file size: "512 KB", "84.2 MB", "1.3 GB".
pub fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// Checks a finished export: the file is there and not empty; videos and audio have the expected tracks and
/// length (within `CHECK_TOLERANCE_S`); a PNG sequence has all its frames. Ok holds a one-line summary.
fn verify(ffmpeg: &Path, fmt: Format, d: &Done) -> Result<String, String> {
    if fmt.is_sequence() {
        let n = std::fs::read_dir(&d.out)
            .map(|r| r.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("frame_")).count())
            .unwrap_or(0);
        return if n >= d.frames {
            Ok(format!("{n} frames checked."))
        } else {
            Err(format!("Only {n} of {} frames were written.", d.frames))
        };
    }
    let size = std::fs::metadata(&d.out).map_err(|e| format!("The exported file is missing: {e}"))?.len();
    if size == 0 {
        return Err("The exported file is empty (0 bytes).".into());
    }
    if fmt == Format::Frame {
        return Ok(format!("{} checked.", fmt_bytes(size)));
    }
    #[cfg(target_os = "android")]
    let p = if fmt == Format::Gif { probe_gif(&d.out) } else { probe(ffmpeg, &d.out) };
    #[cfg(not(target_os = "android"))]
    let p = probe(ffmpeg, &d.out);
    let p = p.map_err(|e| format!("The file could not be read back: {e}"))?;
    let mut problems = Vec::new();
    if fmt.is_video() && p.video == 0 {
        problems.push("it has no video track".to_string());
    }
    if d.audio && p.audio == 0 {
        problems.push("it has no sound track".to_string());
    }
    if (p.duration_s - d.expected_s).abs() > CHECK_TOLERANCE_S {
        problems.push(format!("it is {:.2} s long instead of {:.2} s", p.duration_s, d.expected_s));
    }
    if problems.is_empty() {
        let tracks = match (p.video, p.audio) {
            (0, _) => "audio".to_string(),
            (_, 0) => "video".to_string(),
            _ => "video + audio".to_string(),
        };
        Ok(format!("Checked: {:.2} s, {tracks}, {}.", p.duration_s, fmt_bytes(size)))
    } else {
        Err(format!("The export may be broken: {}.", problems.join("; ")))
    }
}

#[cfg(not(target_os = "android"))]
type Pipe = (std::process::Child, std::sync::mpsc::SyncSender<Vec<u8>>, std::thread::JoinHandle<std::io::Result<()>>);
#[cfg(target_os = "android")]
use crate::media_android::Pipe;

/// Start, end (timeline ms) and frame count of the video, or why it cannot be rendered.
fn frame_span(project: &Project, tl: &Timeline) -> Result<(f64, f64, usize), String> {
    let (start_t, end_t) = video_span(project, tl);
    if end_t <= start_t {
        return Err("All lyric timestamps are before \"Start song at\". Lower the start time.".into());
    }
    let frames = (end_t - start_t) / 1000.0 * FPS;
    if !frames.is_finite() || frames > MAX_FRAMES as f64 {
        return Err(format!(
            "The video would be {:.0} minutes long; the limit is {} minutes. Shorten the lyrics or raise the typing speed.",
            (end_t - start_t) / 60_000.0,
            MAX_FRAMES as f64 / FPS / 60.0
        ));
    }
    Ok((start_t, end_t, frames.ceil() as usize))
}

/// True when 60 fps frame `k` is one of the frames of a `fps` GIF.
fn gif_keep(k: usize, fps: u32) -> bool {
    let at = |k: usize| k as u64 * fps as u64 / FPS as u64;
    k == 0 || at(k) != at(k - 1)
}

/// The audio plan of an audio-only export: the video's length, or the whole trimmed song.
fn audio_only_plan(ffmpeg: &Path, project: &Project, song: &Path) -> Result<AudioPlan, String> {
    let plan = if project.export.audio_full_song {
        let d = probe(ffmpeg, song)?.duration_s;
        song_plan(project, d).ok_or("The audio trim is outside the song.")?
    } else {
        let (_, _, total) = frame_span(project, &project.timeline())?;
        audio_plan(project, total as f64 / FPS)
    };
    if !(plan.total_s > 0.0 && plan.total_s <= MAX_FRAMES as f64 / FPS) {
        return Err(format!("The audio would be {:.0} s long; it must be between 0 and 30 minutes.", plan.total_s));
    }
    Ok(plan)
}

/// Moves the finished `partial` over `out`; the partial file is removed on failure.
fn finish_partial(partial: &Path, out: &Path) -> Result<(), String> {
    std::fs::rename(partial, out).map_err(|e| {
        let _ = std::fs::remove_file(partial);
        format!("Could not move the export to {}: {e}", out.display())
    })
}

/// The song alone, with the audio settings: ffmpeg on the desktop, MediaCodec AAC on the phone.
fn run_audio(ffmpeg: &Path, out: &Path, project: &Project, prog: &Progress) -> Result<Done, String> {
    let fmt = project.export.format;
    let song = project.song.as_deref().ok_or("Add a song first: an audio export needs one.")?;
    project::local_path(song).map_err(|e| format!("Song: {e}"))?;
    prog.total.store(1, Ordering::Relaxed);
    let plan = audio_only_plan(ffmpeg, project, song)?;
    let partial = partial_path(out, fmt);
    #[cfg(target_os = "android")]
    {
        let src = crate::media_android::AudioSrc { song: song.to_path_buf(), plan, settings: project.audio.clone() };
        if let Err(e) = crate::media_android::write_m4a(&partial, &src) {
            let _ = std::fs::remove_file(&partial);
            return Err(e);
        }
        if prog.cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&partial);
            return Err("Export cancelled.".into());
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let log_path = std::env::temp_dir().join(format!("lyricom_ffmpeg_audio_{}.log", std::process::id()));
        let mut cmd = audio_cmd(ffmpeg, fmt, song, &plan, &project.audio)?;
        let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        cmd.arg(file_arg(&partial)?).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(log));
        let mut child = cmd.spawn().map_err(|e| format!("could not start ffmpeg: {e}"))?;
        let status = loop {
            if prog.cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&partial);
                let _ = std::fs::remove_file(&log_path);
                return Err("Export cancelled.".into());
            }
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(30)),
                Err(e) => return Err(e.to_string()),
            }
        };
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        let _ = std::fs::remove_file(&log_path);
        if !status.success() {
            let _ = std::fs::remove_file(&partial);
            let tail: Vec<&str> = log.lines().rev().take(6).collect();
            return Err(format!("ffmpeg failed ({status}):\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")));
        }
    }
    finish_partial(&partial, out)?;
    prog.done.store(1, Ordering::Relaxed);
    Ok(Done { out: out.to_path_buf(), expected_s: plan.total_s, frames: 0, audio: true })
}

/// One full-size PNG of the frame at `export.frame_ms` (clamped into the video).
fn run_frame(job: &Job, prog: &Progress) -> Result<Done, String> {
    let p = &job.project;
    let (start, end) = video_span(p, &p.timeline());
    let t = if p.export.frame_ms.is_finite() { p.export.frame_ms.clamp(start, end.max(start)) } else { start };
    prog.total.store(1, Ordering::Relaxed);
    let partial = partial_path(&job.out, Format::Frame);
    let pix = render_frame(p, &job.font, &job.media, &job.beats, t, 1.0, false);
    pix.save_png(&partial).map_err(|e| format!("Could not save {}: {e}", partial.display()))?;
    finish_partial(&partial, &job.out)?;
    prog.done.store(1, Ordering::Relaxed);
    Ok(Done { out: job.out.clone(), expected_s: 0.0, frames: 1, audio: false })
}

fn run(job: Job, prog: &Progress) -> Result<Done, String> {
    let fmt = job.project.export.format;
    #[cfg(target_os = "android")]
    if !fmt.on_android() {
        return Err(format!("{} export is not available on Android; use MP4, GIF, M4A, a PNG frame or a PNG sequence.", fmt.label()));
    }
    if fmt.is_audio() {
        return run_audio(&job.ffmpeg, &job.out, &job.project, prog);
    }
    if fmt == Format::Frame {
        return run_frame(&job, prog);
    }
    let Job { ffmpeg, out, project, mut font, media, beats } = job;
    let tl = project.timeline();
    let (start_t, end_t, total) = frame_span(&project, &tl)?;
    let secs = total as f64 / FPS;
    prog.total.store(total, Ordering::Relaxed);
    font.prepare(tl.text.iter().copied().chain(project.look.chars()).chain(project.layers.iter().flat_map(|layer| layer.chars())));
    // the phone encodes GIFs itself: drawn at half size (540 x 960), only the frames the GIF keeps
    let native_gif = cfg!(target_os = "android") && fmt == Format::Gif;
    let gif_fps = project.export.gif_fps;

    // leave one core for the app window so it stays responsive while exporting
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).max(1);
    // one frame per thread, so a batch finishes in one round
    let batch = threads.clamp(2, 16);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?;

    #[cfg(not(target_os = "android"))]
    let log_path = std::env::temp_dir().join(format!("lyricom_ffmpeg_{}.log", std::process::id()));
    let partial = partial_path(&out, fmt);
    let mut pipe: Option<Pipe> = None;
    let song = project.song.as_deref().filter(|_| project.export.with_audio && fmt.has_audio());
    if fmt.is_sequence() {
        std::fs::create_dir_all(&out).map_err(|e| format!("Could not create {}: {e}", out.display()))?;
    } else {
        if let Some(s) = song {
            project::local_path(s).map_err(|e| format!("Song: {e}"))?;
        }
        let plan = audio_plan(&project, secs);
        #[cfg(target_os = "android")]
        {
            let _ = &ffmpeg;
            if native_gif {
                pipe = Some(spawn_gif(partial.clone(), 540, 960, gif_fps, batch));
            } else {
                let audio = song.map(|s| crate::media_android::AudioSrc { song: s.to_path_buf(), plan, settings: project.audio.clone() });
                // frames are 8 MB each, so a phone keeps only one batch in flight
                pipe = Some(crate::media_android::spawn_mp4(partial.clone(), audio, batch));
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let audio = song.map(|s| (s, &plan, &project.audio));
            let mut cmd = encode_cmd(&ffmpeg, fmt, audio, gif_fps)?;
            let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
            cmd.arg(file_arg(&partial)?).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::from(log));
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = std::fs::remove_file(&log_path);
                    return Err(format!("could not start ffmpeg: {e}"));
                }
            };
            let mut stdin = child.stdin.take().unwrap();
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(batch * 2);
            let writer = std::thread::spawn(move || -> std::io::Result<()> {
                for buf in rx {
                    stdin.write_all(&buf)?;
                }
                Ok(())
            });
            pipe = Some((child, tx, writer));
        }
    }
    let done = Done { out: out.clone(), expected_s: secs, frames: total, audio: song.is_some() };

    let alpha = fmt == Format::ProRes;
    let scale = if native_gif { 0.5 } else { 1.0 };
    let mut surfaces: Vec<Surface> =
        (0..batch).map(|_| if alpha { Surface::new_transparent(scale) } else { Surface::new(scale) }).collect();
    let mut stepper = Stepper::default();
    let dt = (1.0 / FPS) as f32;
    let mut frame = 0;
    let mut fail: Option<String> = None;
    while frame < total {
        if prog.cancel.load(Ordering::Relaxed) {
            break;
        }
        let n = batch.min(total - frame);
        let times: Vec<f64> = (0..n).map(|i| start_t + (frame + i) as f64 * 1000.0 / FPS).collect();
        let res: Vec<Resolved> = times.iter().map(|&t| project.resolve(t)).collect();
        let params: Vec<FrameParams> = times
            .iter()
            .zip(&res)
            .map(|(&t, r)| {
                let sc = scene(&tl, r, &project, &beats, &media);
                stepper.step(&font, &sc, t, dt, true, r.cam, t).with_fade(r.look.fade_at(t, start_t, end_t))
            })
            .collect();
        let keep: Vec<usize> = (0..n).filter(|&i| !native_gif || gif_keep(frame + i, gif_fps)).collect();
        let (font, tl, project, beats, media, out) = (&font, &tl, &project, &beats, &media, &out);
        let bufs: Vec<Result<Vec<u8>, String>> = pool.install(|| {
            surfaces[..keep.len()]
                .par_iter_mut()
                .zip(keep.par_iter())
                .map(|(s, &i)| {
                    s.draw(font, &scene(tl, &res[i], project, beats, media), &params[i]);
                    if fmt.is_sequence() {
                        let path = out.join(format!("frame_{:05}.png", frame + i + 1));
                        s.frame.save_png(&path).map(|_| Vec::new()).map_err(|e| format!("Could not save {}: {e}", path.display()))
                    } else if alpha {
                        Ok(unpremultiply(s.frame.data()))
                    } else {
                        Ok(s.frame.data().to_vec())
                    }
                })
                .collect()
        });
        for b in bufs {
            match (b, &pipe) {
                (Err(e), _) => fail = Some(e),
                (Ok(buf), Some((_, tx, _))) => {
                    if tx.send(buf).is_err() {
                        fail = Some(String::new());
                    }
                }
                (Ok(_), None) => {}
            }
            if fail.is_some() {
                break;
            }
        }
        if fail.is_some() {
            break;
        }
        frame += n;
        prog.done.store(frame, Ordering::Relaxed);
    }

    let cancelled = prog.cancel.load(Ordering::Relaxed);
    #[cfg(target_os = "android")]
    if let Some((_, tx, writer)) = pipe {
        drop(tx);
        let encoded = writer.join().unwrap_or_else(|_| Err("The video encoder crashed.".into()));
        // only the partial file is ever deleted; an existing `out` stays untouched unless the encode succeeds
        if cancelled || fail.is_some() || encoded.is_err() {
            let _ = std::fs::remove_file(&partial);
            if cancelled {
                return Err("Export cancelled.".into());
            }
            return Err(encoded.err().or(fail).unwrap_or_default());
        }
        finish_partial(&partial, &out)?;
        return Ok(done);
    }
    #[cfg(not(target_os = "android"))]
    if let Some((mut child, tx, writer)) = pipe {
        drop(tx);
        let write_ok = matches!(writer.join(), Ok(Ok(())));
        let status = child.wait();
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        let _ = std::fs::remove_file(&log_path);
        // only the partial file is ever deleted; an existing `out` stays untouched unless the encode succeeds
        let ok = !cancelled && fail.is_none() && write_ok && status.as_ref().is_ok_and(|s| s.success());
        if !ok {
            let _ = std::fs::remove_file(&partial);
            if cancelled {
                return Err("Export cancelled.".into());
            }
            let status = status.map_err(|e| e.to_string())?;
            let tail: Vec<&str> = log.lines().rev().take(6).collect();
            return Err(format!("ffmpeg failed ({status}):\n{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")));
        }
        finish_partial(&partial, &out)?;
        return Ok(done);
    }
    if cancelled {
        return Err("Export cancelled.".into());
    }
    if let Some(e) = fail {
        return Err(e);
    }
    Ok(done)
}

// ---- GIF without ffmpeg (the phone) ----

/// NeuQuant sampling factor: learns from every 20th pixel, fast enough per frame on a phone.
const GIF_SAMPLE: i32 = 20;

/// A 256-colour palette (RGB) and the palette index of every pixel of an opaque RGBA frame.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn quantize(rgba: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let nq = color_quant::NeuQuant::new(GIF_SAMPLE, 256, rgba);
    // pixels map through a 15-bit colour cache, so each distinct colour is searched once
    let mut cache = vec![u8::MAX as u16 + 1; 1 << 15];
    let indices = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let key = (p[0] as usize >> 3) << 10 | (p[1] as usize >> 3) << 5 | p[2] as usize >> 3;
            if cache[key] > 255 {
                cache[key] = nq.index_of(&[p[0], p[1], p[2], 255]) as u16;
            }
            cache[key] as u8
        })
        .collect();
    (nq.color_map_rgb(), indices)
}

/// Writes looping GIF frames (opaque RGBA, `w` x `h`) at `fps`, each with its own palette. Frame delays are in
/// 1/100 s, rounded so the total length stays exact.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn write_gif(out: &Path, w: u16, h: u16, fps: u32, frames: impl IntoIterator<Item = Vec<u8>>) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("Could not write the GIF {}: {e}", out.display());
    let file = std::fs::File::create(out).map_err(|e| err(&e))?;
    let mut enc = gif::Encoder::new(std::io::BufWriter::new(file), w, h, &[]).map_err(|e| err(&e))?;
    enc.set_repeat(gif::Repeat::Infinite).map_err(|e| err(&e))?;
    let fps = fps.max(1) as u64;
    let at = |i: u64| (i * 100 + fps / 2) / fps;
    for (i, rgba) in frames.into_iter().enumerate() {
        if rgba.len() != w as usize * h as usize * 4 {
            return Err(format!("A GIF frame has the wrong size ({} bytes).", rgba.len()));
        }
        let (palette, indices) = quantize(&rgba);
        let i = i as u64;
        let frame = gif::Frame {
            width: w,
            height: h,
            delay: (at(i + 1) - at(i)) as u16,
            palette: Some(palette),
            buffer: std::borrow::Cow::Owned(indices),
            ..gif::Frame::default()
        };
        enc.write_frame(&frame).map_err(|e| err(&e))?;
    }
    enc.into_inner().and_then(|mut w| std::io::Write::flush(&mut w)).map_err(|e| err(&e))
}

/// Starts a GIF writer thread: send it frames, then drop the sender; the thread finishes the file.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn spawn_gif(
    out: PathBuf,
    w: u16,
    h: u16,
    fps: u32,
    cap: usize,
) -> ((), std::sync::mpsc::SyncSender<Vec<u8>>, std::thread::JoinHandle<Result<(), String>>) {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(cap);
    ((), tx, std::thread::spawn(move || write_gif(&out, w, h, fps, rx)))
}

// ---- estimate and storage ----

/// What an export will take, from rendering a few real frames.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Estimate {
    /// Expected wall time in seconds.
    pub secs: f64,
    /// Expected output size.
    pub bytes: u64,
    /// Measured render speed (frames per second); 0 when nothing is drawn.
    pub fps: f64,
    /// Seconds of video or audio.
    pub duration_s: f64,
}

/// Frames drawn to measure the render speed.
pub const ESTIMATE_FRAMES: usize = 30;

/// Extra time the encoder adds on top of rendering, as a share of the render time.
fn encode_overhead(fmt: Format) -> f64 {
    match fmt {
        Format::Mp4 | Format::Mkv => 0.1,
        Format::WebM => 0.5,
        Format::ProRes => 0.2,
        // the phone quantizes and LZW-encodes every frame itself
        Format::Gif if cfg!(target_os = "android") => 1.0,
        Format::Gif => 0.3,
        // PNG compression costs about as much as drawing
        Format::PngSeq => 1.0,
        _ => 0.0,
    }
}

/// Seconds to export: `frames` at the measured `fps`, plus the encoder's overhead and 2 s to start and finish.
pub fn eta_secs(fmt: Format, frames: usize, fps: f64) -> f64 {
    let render = if fps > 0.0 { frames as f64 / fps } else { 0.0 };
    render * (1.0 + encode_overhead(fmt)) + 2.0
}

/// Rough output size: bitrate x duration (a PNG still is about 3 MB).
pub fn est_bytes(fmt: Format, duration_s: f64, with_audio: bool, gif_fps: u32) -> u64 {
    let video_bps = match fmt {
        Format::Mp4 | Format::Mkv => 12e6,
        Format::WebM => 6e6,
        Format::ProRes => 700e6,
        Format::Gif => 10e6 * gif_fps as f64 / 30.0,
        Format::PngSeq => 1.2e6 * 8.0 * FPS,
        Format::Frame => return 3_000_000,
        _ => 0.0,
    };
    let audio_bps = match fmt {
        Format::Wav => 1_536_000.0,
        Format::Mp3 => 256_000.0,
        Format::M4a => 192_000.0,
        Format::WebM if with_audio => 160_000.0,
        Format::Mp4 | Format::Mkv | Format::ProRes if with_audio => 192_000.0,
        _ => 0.0,
    };
    ((video_bps + audio_bps) * duration_s.max(0.0) / 8.0) as u64
}

/// True when `free` bytes hold an export of about `bytes`, with a 10 % + 20 MB margin.
pub fn fits(bytes: u64, free: u64) -> bool {
    free >= bytes + bytes / 10 + 20_000_000
}

/// Estimates the export of `project` in its format. Video formats render `ESTIMATE_FRAMES` real frames at
/// full size (from the middle of the video, on the export's thread count) to measure the speed.
pub fn estimate(ffmpeg: &Path, project: &Project, font: &Font, media: &Media, beats: &[f64]) -> Result<Estimate, String> {
    let fmt = project.export.format;
    let tl = project.timeline();
    let with_audio = project.export.with_audio && project.song.is_some();
    let gif_fps = project.export.gif_fps;
    if fmt == Format::Frame {
        return Ok(Estimate { secs: 1.0, bytes: est_bytes(fmt, 0.0, false, gif_fps), fps: 0.0, duration_s: 0.0 });
    }
    if fmt.is_audio() {
        let song = project.song.as_deref().ok_or("Add a song first: an audio export needs one.")?;
        let d = audio_only_plan(ffmpeg, project, song)?.total_s;
        // seconds of song processed per second: ffmpeg is fast; the phone's codecs (an emulator's especially)
        // are not, and normalize decodes the song twice there
        let speed = if cfg!(target_os = "android") { 3.0 } else { 40.0 };
        let passes = if cfg!(target_os = "android") && project.audio.normalize { 2.0 } else { 1.0 };
        let secs = 2.0 + d * passes / speed;
        return Ok(Estimate { secs, bytes: est_bytes(fmt, d, true, gif_fps), fps: 0.0, duration_s: d });
    }
    let (start_t, end_t, total) = frame_span(project, &tl)?;
    let duration_s = total as f64 / FPS;
    let native_gif = cfg!(target_os = "android") && fmt == Format::Gif;
    let mut font = font.clone();
    font.prepare(tl.text.iter().copied().chain(project.look.chars()).chain(project.layers.iter().flat_map(|layer| layer.chars())));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).max(1);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?;
    let scale = if native_gif { 0.5 } else { 1.0 };
    let alpha = fmt == Format::ProRes;
    // consecutive frames from the middle of the video, the camera settled there first
    let from = start_t + (end_t - start_t) * 0.4;
    let n = ESTIMATE_FRAMES.min(total);
    let mut st = Stepper::default();
    let r0 = project.resolve(from);
    st.settle(&font, &scene(&tl, &r0, project, beats, media), from, r0.cam);
    let times: Vec<f64> = (0..n).map(|i| (from + i as f64 * 1000.0 / FPS).min(end_t)).collect();
    let res: Vec<Resolved> = times.iter().map(|&t| project.resolve(t)).collect();
    let params: Vec<FrameParams> = times
        .iter()
        .zip(&res)
        .map(|(&t, r)| st.step(&font, &scene(&tl, r, project, beats, media), t, (1.0 / FPS) as f32, true, r.cam, t))
        .collect();
    let t0 = Instant::now();
    pool.install(|| {
        params.par_iter().zip(res.par_iter()).for_each_init(
            || if alpha { Surface::new_transparent(scale) } else { Surface::new(scale) },
            |s, (p, r)| s.draw(&font, &scene(&tl, r, project, beats, media), p),
        )
    });
    let fps = n as f64 / t0.elapsed().as_secs_f64().max(1e-3);
    let drawn = if native_gif { (0..total).filter(|&k| gif_keep(k, gif_fps)).count() } else { total };
    Ok(Estimate { secs: eta_secs(fmt, drawn, fps), bytes: est_bytes(fmt, duration_s, with_audio, gif_fps), fps, duration_s })
}

/// Free bytes for the user on the drive holding `dir` (or its nearest existing parent); `None` when unknown.
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut d = dir;
    while !d.exists() {
        d = d.parent()?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = d.as_os_str().encode_wide().chain([0]).collect();
        let mut avail = 0u64;
        // SAFETY: a NUL-terminated wide path and a valid out pointer; the other outputs are optional.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(target_os = "android")]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(d.as_os_str().as_bytes()).ok()?;
        // SAFETY: statvfs fills the zeroed struct for a NUL-terminated path.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0;
        ok.then(|| st.f_bavail as u64 * st.f_frsize as u64)
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
        let _ = d;
        None
    }
}

/// File-name friendly version of a title.
pub fn slug(title: &str) -> String {
    let s: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "lyricom".into() } else { s }
}

/// The files `save_covers` writes: one PNG per size, then the caption if the project has one.
pub fn cover_paths(project: &Project, dir: &Path, sizes: &[Size]) -> Vec<PathBuf> {
    let name = slug(&project.look.title);
    let mut paths: Vec<PathBuf> = sizes.iter().map(|s| dir.join(format!("{name}-cover-{}.png", s.slug()))).collect();
    if !project.cover.caption.trim().is_empty() {
        paths.push(dir.join(format!("{name}-caption.txt")));
    }
    paths
}

/// Saves full-size covers (and the caption, if any) into `dir`. Returns the written files.
pub fn save_covers(project: &Project, font: &Font, dir: &Path, sizes: &[Size]) -> Result<Vec<PathBuf>, String> {
    if sizes.is_empty() {
        return Err("Pick at least one cover size.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let spec = project.cover_spec();
    let tl = project.timeline();
    let mut font = font.clone();
    font.prepare(tl.text.iter().copied().chain(spec.chars()));
    let paths = cover_paths(project, dir, sizes);
    for (&size, path) in sizes.iter().zip(&paths) {
        cover::render(&font, &tl, &spec, size, 1.0).save_png(path).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    }
    if let Some(path) = paths.get(sizes.len()) {
        std::fs::write(path, project.cover.caption.trim()).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Effects;
    use crate::render::{CamCfg, Look};
    use std::collections::BTreeMap;

    #[test]
    fn format_names() {
        for f in Format::ALL {
            let json = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<Format>(&json).unwrap(), f);
        }
        // projects saved before the new formats still load
        assert_eq!(serde_json::from_str::<Format>("\"Mp4\"").unwrap(), Format::Mp4);
        assert_eq!(serde_json::from_str::<Format>("\"Mkv\"").unwrap(), Format::Mkv);
        assert_eq!(Format::parse("png"), Some(Format::PngSeq));
        assert_eq!(Format::parse(".MOV"), Some(Format::ProRes));
        assert_eq!(Format::parse("avi"), None);
        assert!(Format::PngSeq.is_sequence() && !Format::Gif.has_audio() && Format::WebM.has_audio());
    }

    #[test]
    fn unpremultiply_restores_color() {
        let px = [64, 32, 0, 128, 10, 20, 30, 255, 5, 5, 5, 0];
        assert_eq!(unpremultiply(&px), vec![128, 64, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn span_follows_timing() {
        let p = Project { src: "[00:05.00]hello\n[00:07.00]world".into(), offset_s: 4.0, ..Project::default() };
        let tl = p.timeline();
        let (a, b) = video_span(&p, &tl);
        assert_eq!(a, 4000.0);
        assert_eq!(b, p.look.end_t(&tl));
        let q = Project { offset_s: 4.0, ..Project::default() };
        assert_eq!(video_span(&q, &q.timeline()).0, 0.0);
    }

    #[test]
    fn placed_media_extends_export_and_maps_beats_from_the_trim() {
        let mut p = Project {
            song: Some(std::env::temp_dir().join("song.wav")),
            src: "[00:03.00]hi".into(),
            offset_s: 2.0,
            song_clip: Some(SongClip { start_s: 2.0, in_s: 5.0, out_s: 8.0 }),
            photos: vec![std::env::temp_dir().join("photo.png")],
            ..Project::default()
        };
        p.photo_clips.insert(0, project::PhotoClip { start_s: 18.0, end_s: 20.0 });
        let tl = p.timeline();
        assert_eq!(video_span(&p, &tl), (2000.0, 22_000.0));
        assert_eq!(p.audio_beats(&tl, &[4.0, 5.0, 6.0, 8.0]), [4000.0, 5000.0]);
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(Project::from_json(&json).unwrap(), p);
    }

    #[test]
    fn export_seeks_trims_and_delays_the_audio() {
        let song = std::env::temp_dir().join("song.wav");
        let clip = SongClip { start_s: 1.5, in_s: 7.0, out_s: 12.0 };
        let p = Project { song_clip: Some(clip), ..Project::default() };
        let plan = audio_plan(&Project { look: Look { fade: false, ..Look::default() }, ..p.clone() }, 10.0);
        let cmd = encode_cmd(Path::new("lyricom-no-such-ffmpeg"), Format::Mp4, Some((&song, &plan, &p.audio)), 30).unwrap();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert!(args.windows(2).any(|v| v == ["-ss", "7.000"]));
        assert!(args.windows(2).any(|v| v == ["-af", "atrim=duration=5.000000,asetpts=PTS-STARTPTS,adelay=1500:all=1,apad"]));
    }

    #[test]
    fn manual_photo_only_renders_inside_its_clip() {
        let mut p = Project { src: "[00:01.00]hello".into(), ..Project::default() };
        p.photos = ["missing.png", "visible.png"].map(|name| std::env::temp_dir().join(name)).into();
        p.photo_clips.insert(1, project::PhotoClip { start_s: 2.0, end_s: 3.0 });
        let mut photo = Pixmap::new(8, 8).unwrap();
        photo.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let media = Media { photos: vec![photo], photo_indices: vec![1] };
        let empty = Media::default();
        let font = Font::load().unwrap();
        let render = |t, m| render_frame(&p, &font, m, &[], t, 0.25, false);
        assert_ne!(render(2500.0, &media).data(), render(2500.0, &empty).data());
        for t in [1900.0, 3100.0] {
            assert_eq!(render(t, &media).data(), render(t, &empty).data());
        }
    }

    #[test]
    fn layers_round_trip_and_render_in_stack_order_at_their_video_time() {
        use crate::overlay::{Content, Layer, Motion};
        use crate::project::Ease;
        let mut p = Project { offset_s: 2.0, src: "[00:02.00]hello".into(), ..Project::default() };
        p.look.fade = false;
        p.layers = vec![
            Layer { content: Content::Rectangle, start_s: 0.5, end_s: 9.0, color: [255, 0, 0], ..Layer::default() },
            Layer {
                content: Content::Ellipse,
                start_s: 1.0,
                end_s: 8.0,
                color: [0, 255, 0],
                enter: Motion::Fade,
                ease: Ease::Bezier,
                ..Layer::default()
            },
        ];
        let p = Project::from_json(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p.layers[1].ease, Ease::Bezier);
        assert_eq!(video_span(&p, &p.timeline()), (2000.0, 11000.0));
        let font = Font::load().unwrap();
        let media = Media::default();
        let pixel = |at| {
            let pix = render_frame(&p, &font, &media, &[], at, 0.25, true);
            let color = pix.pixel(pix.width() / 2, pix.height() / 4).unwrap();
            [color.red(), color.green(), color.blue(), color.alpha()]
        };
        assert_eq!(pixel(3000.0), [255, 0, 0, 255]); // the upper layer starts transparent
        assert_eq!(pixel(3500.0), [0, 255, 0, 255]);
        assert_eq!(pixel(10000.0), [255, 0, 0, 255]); // the upper layer has ended
    }

    #[test]
    fn output_resolution() {
        let r = |out: &str, f: Option<&str>| resolve_output(Path::new(out), f, Format::Mkv);
        assert_eq!(r("a.webm", None).unwrap(), (PathBuf::from("a.webm"), Format::WebM));
        assert_eq!(r("a", None).unwrap(), (PathBuf::from("a.mkv"), Format::Mkv));
        assert_eq!(r("a", Some("prores")).unwrap(), (PathBuf::from("a.mov"), Format::ProRes));
        assert_eq!(r("a.mp4", Some("gif")).unwrap(), (PathBuf::from("a.mp4"), Format::Gif));
        assert_eq!(r("frames", Some("png")).unwrap(), (PathBuf::from("frames"), Format::PngSeq));
        assert_eq!(r("a.unknown", None).unwrap().1, Format::Mkv);
        assert!(r("a", Some("avi")).is_err());
        assert_eq!(partial_path(Path::new(r"C:\v\out.mp4"), Format::Mp4), PathBuf::from(r"C:\v\out.partial.mp4"));
        assert_eq!(partial_path(Path::new("out"), Format::Gif), PathBuf::from("out.partial.gif"));
    }

    #[test]
    fn existing_outputs_need_overwrite() {
        let dir = std::env::temp_dir().join(format!("lyricom_out_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.mp4");
        check_out(&file, Format::Mp4, false).unwrap();
        std::fs::write(&file, b"x").unwrap();
        assert!(check_out(&file, Format::Mp4, false).unwrap_err().contains("already exists"));
        check_out(&file, Format::Mp4, true).unwrap();
        assert!(check_new_file(&file, false).is_err());
        // a folder for frames: fine when missing or empty, refused when it has files
        check_out(&dir.join("frames"), Format::PngSeq, false).unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        check_out(&dir.join("empty"), Format::PngSeq, false).unwrap();
        assert!(check_out(&dir, Format::PngSeq, false).unwrap_err().contains("not empty"));
        check_out(&dir, Format::PngSeq, true).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn frame_time_must_be_inside_the_video() {
        let p = Project::default();
        let (_, end) = video_span(&p, &p.timeline());
        check_frame_time(&p, 0.0).unwrap();
        check_frame_time(&p, end).unwrap();
        for t in [-1.0, end + 1.0, 1e18, f64::NAN, f64::INFINITY] {
            assert!(check_frame_time(&p, t).is_err(), "{t}");
        }
    }

    #[test]
    fn preview_wav_is_per_song() {
        let (a, b) = (preview_wav_path(Path::new(r"C:\m\a.mp3")), preview_wav_path(Path::new(r"C:\m\b.mp3")));
        assert_ne!(a, b);
        assert_eq!(a, preview_wav_path(Path::new(r"C:\m\a.mp3")));
        assert!(a.to_string_lossy().contains(&std::process::id().to_string()));
    }

    #[test]
    fn remote_songs_never_reach_ffmpeg() {
        let ff = Path::new("lyricom-no-such-ffmpeg");
        for song in [r"\\server\share\a.mp3", "http://x/a.mp3", "a.mp3"] {
            let e = extract_audio(ff, Path::new(song)).unwrap_err();
            assert!(!e.contains("could not run ffmpeg"), "{song}: {e}");
        }
    }

    #[test]
    fn encode_pads_audio_and_reads_local_files_only() {
        let song = std::env::temp_dir().join("song.mp3");
        let p = Project { offset_s: 1.0, look: Look { fade: true, ..Look::default() }, ..Project::default() };
        let plan = audio_plan(&p, 12.5);
        let cmd = encode_cmd(Path::new("lyricom-no-such-ffmpeg"), Format::Mp4, Some((&song, &plan, &p.audio)), 30).unwrap();
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().to_string()).collect();
        let has = |a: &str| args.iter().any(|x| x == a);
        assert!(has("-nostdin") && !has("-shortest"));
        let af = &args[args.iter().position(|a| a == "-af").unwrap() + 1];
        assert!(af.starts_with("apad,afade=t=in"), "{af}");
        assert_eq!(args[args.iter().position(|a| a == "-t").unwrap() + 1], "12.500");
        let i = args.iter().position(|a| a.starts_with("file:")).unwrap();
        assert_eq!(&args[i - 3..i], ["-protocol_whitelist", "file", "-i"]);
        assert_eq!(args[i], format!("file:{}", song.display()));
    }

    #[test]
    fn refuses_videos_over_the_limit() {
        let p = Project { src: "[00:00.50]a\n[45:00.00]b".into(), ..Project::default() };
        let prog = start(Job {
            ffmpeg: PathBuf::from("lyricom-no-such-ffmpeg"),
            out: std::env::temp_dir().join("lyricom_too_long.mp4"),
            project: p,
            font: Font::load().unwrap(),
            media: Arc::new(Media::default()),
            beats: Vec::new(),
        });
        let r = loop {
            if let Some(r) = prog.result.lock().unwrap().take() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(r.unwrap_err().contains("limit is 30 minutes"));
    }

    #[test]
    fn audio_filter_chain_follows_the_settings() {
        let mut a = project::AudioSettings::default();
        let plan = AudioPlan { seek_s: 3.0, len_s: Some(5.0), delay_s: 1.5, total_s: 10.0, fade_in_s: 0.5, fade_out_s: 2.0, pad: true };
        assert_eq!(
            audio_filter(&plan, &a),
            "atrim=duration=5.000000,asetpts=PTS-STARTPTS,adelay=1500:all=1,apad,afade=t=in:st=0:d=0.500,afade=t=out:st=8.000:d=2.000"
        );
        a.volume = 150.0;
        a.eq_low_db = 4.0;
        a.eq_high_db = -3.5;
        a.normalize = true;
        let f = audio_filter(&AudioPlan { len_s: None, fade_in_s: 0.0, fade_out_s: 0.0, ..plan }, &a);
        assert_eq!(
            f,
            "bass=f=100:t=q:w=0.707:g=4,treble=f=8000:t=q:w=0.707:g=-3.5,loudnorm=I=-14:TP=-1:LRA=11,aresample=48000,volume=1.500,apad"
        );
        // the whole-song export neither delays nor pads
        let song = AudioPlan { pad: false, fade_in_s: 0.0, fade_out_s: 0.0, ..plan };
        assert_eq!(audio_filter(&song, &project::AudioSettings::default()), "atrim=duration=5.000000,asetpts=PTS-STARTPTS");
        assert_eq!(audio_filter(&AudioPlan { len_s: None, ..song }, &project::AudioSettings::default()), "anull");
    }

    #[test]
    fn plans_use_the_trim_and_fade_settings() {
        let mut p = Project { offset_s: 4.0, ..Project::default() };
        p.look.fade = true;
        let v = audio_plan(&p, 20.0);
        assert_eq!((v.seek_s, v.len_s, v.delay_s, v.total_s, v.fade_in_s, v.fade_out_s, v.pad), (4.0, None, 0.0, 20.0, 0.8, 1.2, true));
        p.audio.fade_in_s = Some(3.0);
        p.audio.fade_out_s = Some(0.0);
        p.song_clip = Some(SongClip { start_s: 1.0, in_s: 10.0, out_s: 70.0 });
        let v = audio_plan(&p, 20.0);
        assert_eq!((v.seek_s, v.len_s, v.delay_s, v.fade_in_s, v.fade_out_s), (10.0, Some(60.0), 1.0, 3.0, 0.0));
        let s = song_plan(&p, 65.0).unwrap();
        assert_eq!((s.seek_s, s.len_s, s.delay_s, s.total_s, s.pad), (10.0, Some(55.0), 0.0, 55.0, false));
        p.song_clip = None;
        assert_eq!(song_plan(&p, 64.0).unwrap().total_s, 60.0);
        assert!(song_plan(&p, 3.0).is_none());
    }

    #[test]
    fn audio_cmd_picks_the_codec() {
        let song = std::env::temp_dir().join("song.mp3");
        let plan = AudioPlan { seek_s: 2.0, len_s: None, delay_s: 0.0, total_s: 12.0, fade_in_s: 0.0, fade_out_s: 0.0, pad: true };
        let a = project::AudioSettings::default();
        for (fmt, codec) in [(Format::Wav, "pcm_s16le"), (Format::M4a, "aac")] {
            let cmd = audio_cmd(Path::new("lyricom-no-such-ffmpeg"), fmt, &song, &plan, &a).unwrap();
            let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().to_string()).collect();
            let after = |k: &str| args[args.iter().position(|a| a == k).unwrap() + 1].clone();
            assert_eq!(
                (after("-ss"), after("-c:a"), after("-t"), after("-af")),
                ("2.000".into(), codec.into(), "12.000".into(), "apad".into())
            );
            assert!(args.iter().any(|a| a == "-vn"));
        }
        assert!(audio_cmd(Path::new("x"), Format::Mp4, &song, &plan, &a).is_err());
    }

    #[test]
    fn new_formats_parse_and_classify() {
        assert_eq!(Format::parse("mp3"), Some(Format::Mp3));
        assert_eq!(Format::parse("AAC"), Some(Format::M4a));
        assert_eq!(Format::parse("frame"), Some(Format::Frame));
        assert!(Format::Wav.is_audio() && !Format::Wav.has_audio() && !Format::Wav.is_video());
        assert!(!Format::Frame.is_video() && Format::Gif.is_video());
        assert!(Format::M4a.on_android() && !Format::Mp3.on_android() && !Format::WebM.on_android());
        assert_eq!(resolve_output(Path::new("a"), Some("m4a"), Format::Mp4).unwrap().0, PathBuf::from("a.m4a"));
        for f in Format::ALL {
            assert_eq!(serde_json::from_str::<Format>(&serde_json::to_string(&f).unwrap()).unwrap(), f);
        }
    }

    #[test]
    fn estimate_math() {
        assert_eq!(eta_secs(Format::Mp4, 600, 60.0), 13.0);
        assert_eq!(eta_secs(Format::PngSeq, 600, 60.0), 22.0);
        assert_eq!(eta_secs(Format::Mp4, 600, 0.0), 2.0);
        // 12 Mbit/s video + 192 kbit/s audio for 10 s
        assert_eq!(est_bytes(Format::Mp4, 10.0, true, 30), 15_240_000);
        assert_eq!(est_bytes(Format::Mp4, 10.0, false, 30), 15_000_000);
        assert_eq!(est_bytes(Format::M4a, 10.0, true, 30), 240_000);
        assert_eq!(est_bytes(Format::Gif, 10.0, false, 15), 6_250_000);
        assert_eq!(est_bytes(Format::Frame, 99.0, true, 30), 3_000_000);
        assert!(fits(100_000_000, 130_000_000) && !fits(100_000_000, 129_999_999));
        assert_eq!(fmt_bytes(84_200_000), "84.2 MB");
        assert_eq!(fmt_bytes(1_300_000_000), "1.3 GB");
        assert_eq!(fmt_bytes(12), "1 KB");
    }

    #[test]
    fn estimate_measures_the_renderer() {
        let p = Project::default();
        let e = estimate(Path::new("x"), &p, &Font::load().unwrap(), &Media::default(), &[]).unwrap();
        let (_, _, total) = frame_span(&p, &p.timeline()).unwrap();
        assert!(e.fps > 0.0 && e.secs > 2.0, "{e:?}");
        assert!((e.secs - eta_secs(Format::Mp4, total, e.fps)).abs() < 1e-9);
        assert_eq!(e.duration_s, total as f64 / FPS);
        let still = Project { export: project::ExportSettings { format: Format::Frame, ..Default::default() }, ..Project::default() };
        assert_eq!(estimate(Path::new("x"), &still, &Font::load().unwrap(), &Media::default(), &[]).unwrap().bytes, 3_000_000);
    }

    #[test]
    fn free_space_is_known_for_temp() {
        let free = free_space(&std::env::temp_dir().join("no").join("such").join("dir"));
        if cfg!(windows) {
            assert!(free.is_some_and(|b| b > 0));
        }
    }

    #[test]
    fn probe_output_parsing() {
        let p = parse_ffprobe("codec_type=video\ncodec_type=audio\nduration=12.512000\n").unwrap();
        assert_eq!(p, Probe { duration_s: 12.512, video: 1, audio: 1 });
        assert!(parse_ffprobe("codec_type=audio\n").is_none());
        let info = "Input #0, mov,mp4,m4a, from 'x.mp4':\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Video: h264\n  Stream #0:1[0x2](und): Audio: aac (LC)\n";
        assert_eq!(parse_ffmpeg_info(info).unwrap(), Probe { duration_s: 62.5, video: 1, audio: 1 });
    }

    #[test]
    fn gif_frames_and_writer() {
        let kept = |fps| (0..600).filter(|&k| gif_keep(k, fps)).count();
        assert_eq!((kept(30), kept(15), kept(20), kept(25)), (300, 150, 200, 250));
        let (w, h) = (54u16, 96u16);
        let frames: Vec<Vec<u8>> = (0..12u8)
            .map(|i| (0..w as usize * h as usize).flat_map(|k| [(k % 251) as u8, i * 20, (k / 54) as u8, 255]).collect())
            .collect();
        let out = std::env::temp_dir().join(format!("lyricom_gif_{}.gif", std::process::id()));
        write_gif(&out, w, h, 30, frames).unwrap();
        let p = probe_gif(&out).unwrap();
        // 12 frames at 30 fps = 0.4 s, delays 3,4,3,3,4,3...
        assert!((p.duration_s - 0.4).abs() < 0.011, "{p:?}");
        assert!(write_gif(&out, w, h, 30, vec![vec![0u8; 8]]).is_err());
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn verify_reports_missing_and_empty_files() {
        let dir = std::env::temp_dir().join(format!("lyricom_verify_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = |out: PathBuf| Done { out, expected_s: 1.0, frames: 2, audio: false };
        assert!(verify(Path::new("x"), Format::Frame, &d(dir.join("none.png"))).unwrap_err().contains("missing"));
        std::fs::write(dir.join("empty.png"), b"").unwrap();
        assert!(verify(Path::new("x"), Format::Frame, &d(dir.join("empty.png"))).unwrap_err().contains("empty"));
        std::fs::write(dir.join("frame_00001.png"), b"x").unwrap();
        assert!(verify(Path::new("x"), Format::PngSeq, &d(dir.clone())).unwrap_err().contains("1 of 2"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn wait(prog: &Progress) -> Result<PathBuf, String> {
        loop {
            if let Some(r) = prog.result.lock().unwrap().take() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Audio-only WAV / MP3 / M4A and a still frame through the real export, checked with ffprobe.
    /// Run with: LYRICOM_TEST_SONG=... cargo test --release audio_and_frame_exports -- --ignored --nocapture
    #[test]
    #[ignore]
    fn audio_and_frame_exports() {
        let song = PathBuf::from(std::env::var("LYRICOM_TEST_SONG").expect("LYRICOM_TEST_SONG"));
        let ff = find_ffmpeg().expect("ffmpeg");
        let src =
            crate::convert::lyrics_to_code("[00:11.00]I hope you find a quiet place to land\n[00:14.00]Your coffee cup is cold again");
        let mut base = Project { song: Some(song.clone()), offset_s: 10.0, src, ..Project::default() };
        base.audio.volume = 80.0;
        base.audio.eq_low_db = 3.0;
        base.audio.normalize = true;
        base.audio.fade_out_s = Some(2.0);
        let (_, _, total) = frame_span(&base, &base.timeline()).unwrap();
        let video_s = total as f64 / FPS;
        let full = probe(&ff, &song).unwrap().duration_s - 10.0;
        for (fmt, whole, expect) in
            [(Format::Wav, false, video_s), (Format::Mp3, false, video_s), (Format::M4a, true, full), (Format::Frame, false, 0.0)]
        {
            let mut p = base.clone();
            p.export.format = fmt;
            p.export.audio_full_song = whole;
            p.export.frame_ms = 12_500.0;
            let out = std::env::temp_dir().join(format!("lyricom_test_{}.{}", if whole { "full" } else { "span" }, fmt.ext()));
            let prog = start(Job {
                ffmpeg: ff.clone(),
                out: out.clone(),
                project: p,
                font: Font::load().unwrap(),
                media: Arc::new(Media::default()),
                beats: Vec::new(),
            });
            assert_eq!(wait(&prog).unwrap(), out);
            let check = prog.check.lock().unwrap().clone().unwrap();
            println!("{} -> {check:?}", out.display());
            check.unwrap();
            if fmt == Format::Frame {
                let img = image::open(&out).unwrap();
                assert_eq!((img.width(), img.height()), (1080, 1920));
            } else {
                let pr = probe(&ff, &out).unwrap();
                println!("ffprobe: duration={:.3} audio={} video={} (expected {expect:.3})", pr.duration_s, pr.audio, pr.video);
                assert!((pr.duration_s - expect).abs() < CHECK_TOLERANCE_S && pr.audio == 1 && pr.video == 0);
            }
        }
    }

    #[test]
    fn slug_is_file_safe() {
        assert_eq!(slug("Neck Deep: December!"), "neck-deep-december");
        assert_eq!(slug("  "), "lyricom");
    }

    /// Writes PNG frames at moments with the popup, a hover card, and the finale.
    /// Run with: cargo test --release snapshot_frames -- --ignored
    #[test]
    #[ignore]
    fn snapshot_frames() {
        let src = crate::convert::lyrics_to_code(
            "I hope you find a quiet place to land\nYour coffee cup is cold again\nBut I was waiting by the door\nThat's the only thing I know",
        );
        let look = Look { title: "December".into(), artist: "Neck Deep".into(), watermark: "@ginrei".into(), ..Look::default() };
        let tl = crate::timeline::build(&src, 75.0, 700.0, true, look.lead_ms(), &[]);
        let mut font = Font::load().unwrap();
        font.prepare(tl.text.iter().copied().chain(look.chars()));
        // a stand-in "photo": a warm gradient
        let mut photo = tiny_skia::Pixmap::new(800, 600).unwrap();
        for (i, px) in photo.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((i % 800) as u32, (i / 800) as u32);
            px.copy_from_slice(&[(120 + x / 8) as u8, (80 + y / 6) as u8, 90, 255]);
        }
        let media = Media { photos: vec![photo], ..Media::default() };
        let cam = CamCfg { motion: 0.7, depth: 0.7, framed: true };
        let popup = tl.suggests.iter().find(|s| s.end - s.a >= 6).map(|s| tl.times[s.a + 1] + 5.0).unwrap();
        let tip = tl.diags[0].t + 600.0;
        let end = look.end_t(&tl);
        let moments = [("intro", 1500.0), ("popup", popup), ("tip", tip), ("finale", tl.end_t - 900.0), ("outro", end - 1500.0)];
        let dir = std::env::temp_dir();
        let (fx, lines) = (Effects::default(), BTreeMap::new());
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &lines, beats: &[], media: &media, photo_clips: None, layers: &[] };
        for (name, at) in moments {
            let mut st = Stepper::default();
            let mut p = None;
            let mut t = 0.0;
            while t <= at {
                p = Some(st.step(&font, &scene, t, (1.0 / FPS) as f32, true, cam, t).with_fade(look.fade_at(t, 0.0, end)));
                t += 1000.0 / FPS;
            }
            let mut s = Surface::new(1.0);
            s.draw(&font, &scene, &p.unwrap());
            let out = dir.join(format!("lyricom_{name}.png"));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
    }

    /// The app's paused start frame at preview scale. Run with: cargo test --release preview_start -- --ignored
    #[test]
    #[ignore]
    fn preview_start() {
        let p = Project::default();
        let font = Font::load().unwrap();
        let out = std::env::temp_dir().join("lyricom_preview0.png");
        render_frame(&p, &font, &Media::default(), &[], 0.0, 0.5, false).save_png(&out).unwrap();
        println!("{}", out.display());
    }

    /// Full render through ffmpeg. Run with: cargo test --release export_end_to_end -- --ignored
    /// Set LYRICOM_TEST_PRESET to a preset label (e.g. "Cinematic") to export with its effects.
    #[test]
    #[ignore]
    fn export_end_to_end() {
        let song = std::env::var("LYRICOM_TEST_SONG").ok().map(PathBuf::from);
        let src = crate::convert::lyrics_to_code(
            "[00:11.00]I hope you find a quiet place to land\n[00:14.00]Your coffee cup is cold again\n[00:17.00]But I was waiting by the door",
        );
        let out = std::env::temp_dir().join("lyricom_test.mp4");
        let preset = std::env::var("LYRICOM_TEST_PRESET").ok();
        let fx = crate::project::Preset::ALL
            .into_iter()
            .find(|p| Some(p.label()) == preset.as_deref())
            .map_or_else(Effects::default, Effects::preset);
        let mut project = Project { song, offset_s: 10.0, src, fx, ..Project::default() };
        project.look.title = "December".into();
        project.look.artist = "Neck Deep".into();
        let prog = start(Job {
            ffmpeg: find_ffmpeg().expect("ffmpeg"),
            out: out.clone(),
            project,
            font: Font::load().unwrap(),
            media: Arc::new(Media::default()),
            beats: Vec::new(),
        });
        loop {
            if let Some(r) = prog.result.lock().unwrap().take() {
                let secs = prog.started.elapsed().as_secs_f64();
                let frames = prog.done.load(Ordering::Relaxed);
                println!("frames={frames} secs={secs:.1} fps={:.1}", frames as f64 / secs);
                assert_eq!(r.unwrap(), out);
                let check = prog.check.lock().unwrap().clone().unwrap();
                println!("post-check: {check:?}");
                check.unwrap();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}
