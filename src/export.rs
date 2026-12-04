use crate::audio;
use crate::cover::{self, Size};
use crate::project::{self, Project, Resolved, SongClip};
use crate::render::{Font, FrameParams, Media, Scene, Stepper, Surface};
use crate::timeline::Timeline;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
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
}

impl Format {
    pub const ALL: [Format; 6] = [Format::Mp4, Format::Mkv, Format::WebM, Format::Gif, Format::PngSeq, Format::ProRes];

    /// File extension; empty for a PNG sequence, which goes to a folder.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Mkv => "mkv",
            Format::WebM => "webm",
            Format::Gif => "gif",
            Format::PngSeq => "",
            Format::ProRes => "mov",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4 => "MP4 (H.264)",
            Format::Mkv => "MKV (H.264)",
            Format::WebM => "WebM (VP9 + Opus)",
            Format::Gif => "GIF (540 px, 30 fps)",
            Format::PngSeq => "PNG sequence",
            Format::ProRes => "ProRes 4444 MOV (alpha)",
        }
    }

    pub fn has_audio(self) -> bool {
        matches!(self, Format::Mp4 | Format::Mkv | Format::WebM | Format::ProRes)
    }

    pub fn is_sequence(self) -> bool {
        self == Format::PngSeq
    }

    /// Parses a CLI / MCP name: mp4, mkv, webm, gif, png, prores (or a file extension like mov).
    pub fn parse(s: &str) -> Option<Format> {
        Some(match s.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "mp4" => Format::Mp4,
            "mkv" => Format::Mkv,
            "webm" => Format::WebM,
            "gif" => Format::Gif,
            "png" | "pngseq" | "png-seq" | "png_seq" => Format::PngSeq,
            "prores" | "mov" => Format::ProRes,
            _ => return None,
        })
    }
}

fn command(exe: &Path) -> Command {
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
fn file_arg(p: &Path) -> Result<OsString, String> {
    let abs = std::path::absolute(p).map_err(|e| format!("Bad path {}: {e}", p.display()))?;
    let mut s = OsString::from("file:");
    s.push(abs.as_os_str());
    Ok(s)
}

/// Adds an ffmpeg input restricted to the local file protocol. `song` must have passed `project::local_path`.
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
    pub started: Instant,
}

pub fn start(job: Job) -> Arc<Progress> {
    let prog = Arc::new(Progress {
        done: AtomicUsize::new(0),
        total: AtomicUsize::new(0),
        cancel: AtomicBool::new(false),
        result: Mutex::new(None),
        started: Instant::now(),
    });
    let p = prog.clone();
    std::thread::spawn(move || {
        let r = run(job, &p);
        *p.result.lock().unwrap() = Some(r);
    });
    prog
}

/// Start and end of the exported video in timeline ms.
pub fn video_span(project: &Project, tl: &Timeline) -> (f64, f64) {
    let start = project.video_start(tl);
    let audio_end = project.song_clip.filter(|_| project.song.is_some()).map_or(0.0, SongClip::end_s);
    let media_end = project.photo_clips.values().map(|c| c.end_s).fold(audio_end, f64::max);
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
        Some(f) => Format::parse(f).ok_or_else(|| format!("Unknown format '{f}'; use mp4, mkv, webm, gif, png or prores"))?,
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
    }
}

/// One still frame at timeline time `t`, with the camera settled, keyframes applied and the fade. Premultiplied RGBA.
pub fn render_frame(project: &Project, font: &Font, media: &Media, beats: &[f64], t: f64, scale: f32, transparent: bool) -> Pixmap {
    let tl = project.timeline();
    let (start, end) = video_span(project, &tl);
    let mut font = font.clone();
    font.prepare(tl.text.iter().copied().chain(project.look.chars()));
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

/// The ffmpeg command for `fmt`, reading raw RGBA frames from stdin. The output path is added by the caller.
fn encode_cmd(ffmpeg: &Path, fmt: Format, audio: Option<(&Path, f64, Option<SongClip>)>, fade: bool, secs: f64) -> Result<Command, String> {
    match fmt {
        Format::WebM => check_encoders(ffmpeg, if audio.is_some() { &["libvpx-vp9", "libopus"] } else { &["libvpx-vp9"] })?,
        Format::ProRes => check_encoders(ffmpeg, &["prores_ks"])?,
        Format::PngSeq => return Err("PNG sequences are written without ffmpeg.".into()),
        _ => {}
    }
    let mut cmd = command(ffmpeg);
    cmd.args(["-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "1080x1920", "-r", "60", "-i", "-"]);
    if let Some((song, offset_s, clip)) = audio {
        let seek = clip.map_or(offset_s, |c| c.in_s);
        cmd.args(["-ss", &format!("{seek:.3}")]);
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
            cmd.args([
                "-filter_complex",
                "[0:v]fps=30,scale=540:-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse",
                "-loop",
                "0",
            ]);
        }
        Format::ProRes => {
            cmd.args(["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le", "-vendor", "apl0"]);
        }
        Format::PngSeq => unreachable!(),
    }
    if let Some((_, _, clip)) = audio {
        if fmt == Format::WebM {
            cmd.args(["-c:a", "libopus", "-b:a", "160k"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }
        // pad with silence so a song that ends first never cuts the outro; -t ends the audio with the video
        let mut af = clip.map_or_else(
            || "apad".into(),
            |c| {
                let duration = c.out_s - c.in_s;
                let delay = (c.start_s * 1000.0).round() as u64;
                format!("atrim=duration={duration:.6},asetpts=PTS-STARTPTS,adelay={delay}:all=1,apad")
            },
        );
        if fade {
            let out_at = (secs - 1.2).max(0.0);
            af.push_str(&format!(",afade=t=in:st=0:d=0.8,afade=t=out:st={out_at:.3}:d=1.2"));
        }
        cmd.args(["-af", &af, "-t", &format!("{secs:.3}")]);
    }
    if matches!(fmt, Format::Mp4 | Format::ProRes) {
        cmd.args(["-movflags", "+faststart"]);
    }
    Ok(cmd)
}

type Pipe = (std::process::Child, std::sync::mpsc::SyncSender<Vec<u8>>, std::thread::JoinHandle<std::io::Result<()>>);

fn run(job: Job, prog: &Progress) -> Result<PathBuf, String> {
    let Job { ffmpeg, out, project, mut font, media, beats } = job;
    let fmt = project.export.format;
    let tl = project.timeline();
    let (start_t, end_t) = video_span(&project, &tl);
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
    let total = frames.ceil() as usize;
    let secs = total as f64 / FPS;
    prog.total.store(total, Ordering::Relaxed);
    font.prepare(tl.text.iter().copied().chain(project.look.chars()));

    // leave one core for the app window so it stays responsive while exporting
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).max(1);
    // one frame per thread, so a batch finishes in one round
    let batch = threads.clamp(2, 16);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(|e| e.to_string())?;

    let log_path = std::env::temp_dir().join(format!("lyricom_ffmpeg_{}.log", std::process::id()));
    let partial = partial_path(&out, fmt);
    let mut pipe: Option<Pipe> = None;
    if fmt.is_sequence() {
        std::fs::create_dir_all(&out).map_err(|e| format!("Could not create {}: {e}", out.display()))?;
    } else {
        let song = project.song.as_deref().filter(|_| project.export.with_audio && fmt.has_audio());
        if let Some(s) = song {
            project::local_path(s).map_err(|e| format!("Song: {e}"))?;
        }
        let audio = song.map(|s| (s, project.offset_s, project.song_clip));
        let mut cmd = encode_cmd(&ffmpeg, fmt, audio, project.look.fade, secs)?;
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

    let alpha = fmt == Format::ProRes;
    let mut surfaces: Vec<Surface> = (0..batch).map(|_| if alpha { Surface::new_transparent(1.0) } else { Surface::new(1.0) }).collect();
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
        let (font, tl, project, beats, media, out) = (&font, &tl, &project, &beats, &media, &out);
        let bufs: Vec<Result<Vec<u8>, String>> = pool.install(|| {
            surfaces[..n]
                .par_iter_mut()
                .zip(params.par_iter().zip(res.par_iter()))
                .enumerate()
                .map(|(i, (s, (p, r)))| {
                    s.draw(font, &scene(tl, r, project, beats, media), p);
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
        if let Err(e) = std::fs::rename(&partial, &out) {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("Could not move the video to {}: {e}", out.display()));
        }
    } else if cancelled {
        return Err("Export cancelled.".into());
    } else if let Some(e) = fail {
        return Err(e);
    }
    Ok(out)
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
        let cmd = encode_cmd(Path::new("lyricom-no-such-ffmpeg"), Format::Mp4, Some((&song, 0.0, Some(clip))), false, 10.0).unwrap();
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
        let cmd = encode_cmd(Path::new("lyricom-no-such-ffmpeg"), Format::Mp4, Some((&song, 1.0, None)), true, 12.5).unwrap();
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
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &lines, beats: &[], media: &media, photo_clips: None };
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
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}
