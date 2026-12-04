//! Everything the user sets up for one video, saved as a `.lyricom` JSON file.

use crate::convert;
use crate::cover::{Size, Spec};
use crate::export::Format;
use crate::render::{CamCfg, Look, Media};
use crate::timeline::{self, Timeline};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// File extension for saved projects.
pub const EXT: &str = "lyricom";
pub const VERSION: u32 = 1;

/// Allowed ms per char.
pub const SPEED_RANGE: (f64, f64) = (5.0, 5000.0);
/// Allowed ms after each untimed line.
pub const PAUSE_RANGE: (f64, f64) = (0.0, 60_000.0);
/// Latest song second the video may start at (24 h).
pub const MAX_OFFSET_S: f64 = 86_400.0;
/// Allowed per-line speed multiplier.
pub const LINE_SPEED_RANGE: (f32, f32) = (0.1, 10.0);
pub const MAX_PHOTOS: usize = 200;
/// Code line indexes (per-line overrides, cover line) must stay below this.
pub const MAX_LINES: usize = 100_000;

/// Accepts only absolute local paths, so a project can never point ffmpeg or the image decoder at a network share
/// or URL. Checks the text only; it never touches the filesystem (even `exists()` on a UNC path opens an SMB connection).
pub fn local_path(p: &Path) -> Result<(), String> {
    let s = p.to_string_lossy();
    let mut head = s.chars();
    let sep = |c: Option<char>| matches!(c, Some('\\' | '/'));
    if sep(head.next()) && sep(head.next()) {
        return Err(format!("{s} is a network or device path; use a file on this PC"));
    }
    if s.contains("://") {
        return Err(format!("{s} is a URL; use a file on this PC"));
    }
    if !p.is_absolute() {
        return Err(format!("{s} is not an absolute path"));
    }
    Ok(())
}

/// `v` clamped to `lo..=hi`; NaN becomes `default`.
fn clamp64(v: f64, (lo, hi): (f64, f64), default: f64) -> f64 {
    if v.is_nan() { default } else { v.clamp(lo, hi) }
}

fn clamp32(v: f32, (lo, hi): (f32, f32), default: f32) -> f32 {
    if v.is_nan() { default } else { v.clamp(lo, hi) }
}

fn in_range64(name: &str, v: f64, (lo, hi): (f64, f64)) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) { Ok(()) } else { Err(format!("{name} must be between {lo} and {hi} (got {v})")) }
}

fn in_range32(name: &str, v: f32, (lo, hi): (f32, f32)) -> Result<(), String> {
    in_range64(name, v as f64, (lo as f64, hi as f64))
}

/// Original sample lyrics shown in a new project.
pub const SAMPLE: &str = "I hope you find a quiet place to land
Your coffee cup is cold again
But I was waiting by the door
That's the only thing I know

I hope you find a quiet place to land";

/// Whole-frame post effects. Defaults match the plain look.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    /// Opacity of the soft glow under the current line.
    pub glow: f32,
    pub bloom: f32,
    pub grain: f32,
    /// Chromatic aberration, 0..1.
    pub chroma: f32,
    pub scanlines: f32,
    pub vignette: f32,
    pub light_leak: f32,
    /// 1 = unchanged.
    pub contrast: f32,
    /// 1 = unchanged, 0 = gray.
    pub saturation: f32,
    /// -1 cool .. 1 warm.
    pub warmth: f32,
    pub glitch: f32,
    /// How strongly beats push the camera and glow.
    pub beat_pulse: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Effects {
            glow: 0.75,
            bloom: 0.0,
            grain: 0.0,
            chroma: 0.0,
            scanlines: 0.0,
            vignette: 0.8,
            light_leak: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            warmth: 0.0,
            glitch: 0.0,
            beat_pulse: 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Preset {
    Clean,
    Cinematic,
    RetroCrt,
    Dreamy,
    Noir,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::Clean, Preset::Cinematic, Preset::RetroCrt, Preset::Dreamy, Preset::Noir];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Clean => "Clean",
            Preset::Cinematic => "Cinematic",
            Preset::RetroCrt => "Retro CRT",
            Preset::Dreamy => "Dreamy",
            Preset::Noir => "Noir",
        }
    }

    /// Parses a CLI / MCP name such as "retro-crt" or "Retro CRT".
    pub fn parse(s: &str) -> Option<Preset> {
        let key: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        Preset::ALL.into_iter().find(|p| p.label().replace(' ', "").to_ascii_lowercase() == key)
    }
}

impl Effects {
    pub fn preset(p: Preset) -> Effects {
        let d = Effects::default();
        match p {
            Preset::Clean => d,
            Preset::Cinematic => Effects {
                glow: 0.8,
                bloom: 0.35,
                grain: 0.15,
                chroma: 0.1,
                vignette: 0.95,
                light_leak: 0.15,
                contrast: 1.12,
                saturation: 0.9,
                warmth: 0.3,
                ..d
            },
            Preset::RetroCrt => Effects {
                glow: 0.9,
                bloom: 0.25,
                grain: 0.25,
                chroma: 0.45,
                scanlines: 0.6,
                vignette: 1.0,
                contrast: 1.1,
                saturation: 1.1,
                warmth: 0.05,
                glitch: 0.15,
                ..d
            },
            Preset::Dreamy => Effects {
                glow: 1.0,
                bloom: 0.6,
                grain: 0.08,
                chroma: 0.15,
                vignette: 0.6,
                light_leak: 0.45,
                contrast: 0.9,
                saturation: 0.85,
                warmth: 0.25,
                ..d
            },
            Preset::Noir => {
                Effects { glow: 0.5, bloom: 0.15, grain: 0.35, vignette: 1.0, contrast: 1.3, saturation: 0.0, warmth: -0.1, ..d }
            }
        }
    }
}

/// Values that keyframes can animate.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Param {
    Depth,
    Motion,
    Glow,
    Bloom,
    Grain,
    Chroma,
    Scanlines,
    Vignette,
    LightLeak,
    Contrast,
    Saturation,
    Warmth,
    Glitch,
    PhotoStrength,
    BeatPulse,
}

impl Param {
    pub const ALL: [Param; 15] = [
        Param::Depth,
        Param::Motion,
        Param::Glow,
        Param::Bloom,
        Param::Grain,
        Param::Chroma,
        Param::Scanlines,
        Param::Vignette,
        Param::LightLeak,
        Param::Contrast,
        Param::Saturation,
        Param::Warmth,
        Param::Glitch,
        Param::PhotoStrength,
        Param::BeatPulse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Param::Depth => "3D depth",
            Param::Motion => "Movement",
            Param::Glow => "Glow",
            Param::Bloom => "Bloom",
            Param::Grain => "Grain",
            Param::Chroma => "Chromatic aberration",
            Param::Scanlines => "Scanlines",
            Param::Vignette => "Vignette",
            Param::LightLeak => "Light leak",
            Param::Contrast => "Contrast",
            Param::Saturation => "Saturation",
            Param::Warmth => "Warmth",
            Param::Glitch => "Glitch",
            Param::PhotoStrength => "Photo visibility",
            Param::BeatPulse => "Beat pulse",
        }
    }

    /// Allowed (min, max).
    pub fn range(self) -> (f32, f32) {
        match self {
            Param::Glow => (0.0, 1.5),
            Param::Contrast => (0.5, 1.5),
            Param::Saturation => (0.0, 2.0),
            Param::Warmth => (-1.0, 1.0),
            _ => (0.0, 1.0),
        }
    }

    pub fn get(self, cam: &CamCfg, look: &Look, fx: &Effects) -> f32 {
        match self {
            Param::Depth => cam.depth,
            Param::Motion => cam.motion,
            Param::PhotoStrength => look.photo_strength,
            _ => self.fx_field(&mut { *fx }).map_or(0.0, |v| *v),
        }
    }

    /// Sets the value, clamped to `range`.
    pub fn set(self, cam: &mut CamCfg, look: &mut Look, fx: &mut Effects, v: f32) {
        let (lo, hi) = self.range();
        let v = v.clamp(lo, hi);
        match self {
            Param::Depth => cam.depth = v,
            Param::Motion => cam.motion = v,
            Param::PhotoStrength => look.photo_strength = v,
            _ => {
                if let Some(f) = self.fx_field(fx) {
                    *f = v;
                }
            }
        }
    }

    /// The stored base value this parameter animates.
    fn field<'a>(self, cam: &'a mut CamCfg, look: &'a mut Look, fx: &'a mut Effects) -> &'a mut f32 {
        match self {
            Param::Depth => &mut cam.depth,
            Param::Motion => &mut cam.motion,
            Param::PhotoStrength => &mut look.photo_strength,
            _ => self.fx_field(fx).expect("effect param"),
        }
    }

    fn fx_field(self, fx: &mut Effects) -> Option<&mut f32> {
        Some(match self {
            Param::Glow => &mut fx.glow,
            Param::Bloom => &mut fx.bloom,
            Param::Grain => &mut fx.grain,
            Param::Chroma => &mut fx.chroma,
            Param::Scanlines => &mut fx.scanlines,
            Param::Vignette => &mut fx.vignette,
            Param::LightLeak => &mut fx.light_leak,
            Param::Contrast => &mut fx.contrast,
            Param::Saturation => &mut fx.saturation,
            Param::Warmth => &mut fx.warmth,
            Param::Glitch => &mut fx.glitch,
            Param::BeatPulse => &mut fx.beat_pulse,
            Param::Depth | Param::Motion | Param::PhotoStrength => return None,
        })
    }
}

/// How a key blends into the next one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Ease {
    #[default]
    Linear,
    /// Smooth start and stop.
    Ease,
    /// Keep this value until the next key.
    Hold,
}

impl Ease {
    pub const ALL: [Ease; 3] = [Ease::Linear, Ease::Ease, Ease::Hold];

    pub fn label(self) -> &'static str {
        match self {
            Ease::Linear => "Linear",
            Ease::Ease => "Ease",
            Ease::Hold => "Hold",
        }
    }

    fn apply(self, u: f32) -> f32 {
        match self {
            Ease::Linear => u,
            Ease::Ease => u * u * (3.0 - 2.0 * u),
            Ease::Hold => 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Key {
    /// Timeline ms.
    pub t: f64,
    pub v: f32,
    /// Ease used from this key to the next.
    #[serde(default)]
    pub ease: Ease,
}

/// Keys for one parameter, kept sorted by time.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Track {
    pub param: Param,
    #[serde(default)]
    pub keys: Vec<Key>,
}

impl Track {
    pub fn new(param: Param) -> Track {
        Track { param, keys: Vec::new() }
    }

    /// Value at `t`; holds the first value before the first key and the last after the last.
    pub fn eval(&self, t: f64) -> Option<f32> {
        let first = self.keys.first()?;
        let i = self.keys.partition_point(|k| k.t <= t);
        if i == 0 {
            return Some(first.v);
        }
        let a = self.keys[i - 1];
        let Some(b) = self.keys.get(i) else { return Some(a.v) };
        let span = b.t - a.t;
        if span <= 0.0 {
            return Some(b.v);
        }
        let u = ((t - a.t) / span) as f32;
        Some(a.v + (b.v - a.v) * a.ease.apply(u))
    }

    /// Adds a key, or updates the value of one within 1 ms of `t`. Returns its index.
    pub fn set_key(&mut self, t: f64, v: f32) -> usize {
        if let Some(i) = self.keys.iter().position(|k| (k.t - t).abs() < 1.0) {
            self.keys[i].v = v;
            return i;
        }
        let i = self.keys.partition_point(|k| k.t <= t);
        self.keys.insert(i, Key { t, v, ease: Ease::default() });
        i
    }

    pub fn remove_key(&mut self, i: usize) -> Option<Key> {
        (i < self.keys.len()).then(|| self.keys.remove(i))
    }

    /// Moves key `i` to time `t`. Returns its new index.
    pub fn move_key(&mut self, i: usize, t: f64) -> Option<usize> {
        let mut k = self.remove_key(i)?;
        k.t = t;
        let j = self.keys.partition_point(|q| q.t <= t);
        self.keys.insert(j, k);
        Some(j)
    }
}

/// Accent at the moment a line starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Hit {
    #[default]
    None,
    Shake,
    Flash,
    ZoomPunch,
    Glitch,
}

impl Hit {
    pub const ALL: [Hit; 5] = [Hit::None, Hit::Shake, Hit::Flash, Hit::ZoomPunch, Hit::Glitch];

    pub fn label(self) -> &'static str {
        match self {
            Hit::None => "None",
            Hit::Shake => "Shake",
            Hit::Flash => "Flash",
            Hit::ZoomPunch => "Zoom punch",
            Hit::Glitch => "Glitch",
        }
    }
}

/// Camera framing while a line is typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum CamMove {
    #[default]
    Auto,
    CloseUp,
    Wide,
    TiltLeft,
    TiltRight,
    Orbit,
}

impl CamMove {
    pub const ALL: [CamMove; 6] = [CamMove::Auto, CamMove::CloseUp, CamMove::Wide, CamMove::TiltLeft, CamMove::TiltRight, CamMove::Orbit];

    pub fn label(self) -> &'static str {
        match self {
            CamMove::Auto => "Auto",
            CamMove::CloseUp => "Close-up",
            CamMove::Wide => "Wide",
            CamMove::TiltLeft => "Tilt left",
            CamMove::TiltRight => "Tilt right",
            CamMove::Orbit => "Orbit",
        }
    }
}

/// Overrides for one code line.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LineFx {
    pub hit: Hit,
    /// Emphasis color for the line's text.
    pub color: Option<[u8; 3]>,
    /// Multiplies the time per char; 2.0 types the line twice as slowly.
    pub speed: f32,
    pub camera: CamMove,
}

impl Default for LineFx {
    fn default() -> Self {
        LineFx { hit: Hit::None, color: None, speed: 1.0, camera: CamMove::Auto }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CoverSettings {
    pub hook: String,
    /// 1-based code line to feature; 0 picks one automatically.
    pub line: usize,
    /// Which of `cover::Size::ALL` to save.
    pub sizes: [bool; 3],
    pub caption: String,
}

impl Default for CoverSettings {
    fn default() -> Self {
        CoverSettings { hook: String::new(), line: 0, sizes: [true; Size::ALL.len()], caption: String::new() }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub format: Format,
    pub with_audio: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings { format: Format::Mp4, with_audio: true }
    }
}

/// Audio trim in source seconds and placement relative to the start of the video.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct SongClip {
    pub start_s: f64,
    pub in_s: f64,
    pub out_s: f64,
}

impl SongClip {
    pub fn end_s(self) -> f64 {
        self.start_s + self.out_s - self.in_s
    }
}

/// Photo visibility interval in seconds from the start of the video.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct PhotoClip {
    pub start_s: f64,
    pub end_s: f64,
}

/// Legacy sequence timing in timeline milliseconds.
pub(crate) fn photo_slot(tl: &Timeline, i: usize, count: usize) -> (f64, f64) {
    let first = tl.times.first().copied().unwrap_or(0.0);
    let slot = (tl.fin_t - first).max(1000.0) / count.max(1) as f64;
    let start = first + i as f64 * slot;
    (start, start + slot)
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    /// Video style; "code" is the only one so far.
    pub style: String,
    pub song: Option<PathBuf>,
    /// Song second the video starts at.
    pub offset_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub song_clip: Option<SongClip>,
    /// Code text, optionally with [mm:ss.xx] stamps.
    pub src: String,
    /// ms per char.
    pub speed: f64,
    /// ms after each untimed line.
    pub pause: f64,
    pub cam: CamCfg,
    pub look: Look,
    pub fx: Effects,
    pub keys: Vec<Track>,
    /// Per-line overrides by code line index.
    pub lines: BTreeMap<usize, LineFx>,
    pub photos: Vec<PathBuf>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub photo_clips: BTreeMap<usize, PhotoClip>,
    pub photo_gray: bool,
    pub cover: CoverSettings,
    pub export: ExportSettings,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            version: VERSION,
            style: "code".into(),
            song: None,
            offset_s: 0.0,
            song_clip: None,
            src: convert::lyrics_to_code(SAMPLE),
            speed: 75.0,
            pause: 700.0,
            cam: CamCfg::default(),
            look: Look::default(),
            fx: Effects::default(),
            keys: Vec::new(),
            lines: BTreeMap::new(),
            photos: Vec::new(),
            photo_clips: BTreeMap::new(),
            photo_gray: false,
            cover: CoverSettings::default(),
            export: ExportSettings::default(),
        }
    }
}

/// Maps onset times in song seconds to timeline ms, dropping any before the video starts.
/// Timed lyrics run on song time; untimed ones start at `offset_s` into the song.
pub fn beats_to_timeline(onsets_s: &[f64], timed: bool, offset_s: f64) -> Vec<f64> {
    let shift = if timed { 0.0 } else { offset_s };
    onsets_s.iter().map(|&s| (s - shift) * 1000.0).filter(|&t| t >= 0.0).collect()
}

/// Parameter values at one moment, after keyframes.
#[derive(Clone, PartialEq, Debug)]
pub struct Resolved {
    pub cam: CamCfg,
    pub look: Look,
    pub fx: Effects,
}

impl Project {
    pub fn video_start(&self, tl: &Timeline) -> f64 {
        if tl.timed { self.offset_s * 1000.0 } else { 0.0 }
    }

    pub fn audio_clip(&self, duration_s: f64) -> Option<SongClip> {
        let mut clip = self.song_clip.unwrap_or(SongClip { start_s: 0.0, in_s: self.offset_s, out_s: duration_s });
        clip.out_s = clip.out_s.min(duration_s);
        (clip.out_s > clip.in_s).then_some(clip)
    }

    pub fn audio_beats(&self, tl: &Timeline, onsets_s: &[f64]) -> Vec<f64> {
        let Some(c) = self.song_clip else { return beats_to_timeline(onsets_s, tl.timed, self.offset_s) };
        let start = self.video_start(tl);
        onsets_s.iter().filter(|&&s| (c.in_s..c.out_s).contains(&s)).map(|&s| start + (c.start_s + s - c.in_s) * 1000.0).collect()
    }

    pub fn photo_clip(&self, tl: &Timeline, i: usize) -> PhotoClip {
        let origin = self.video_start(tl);
        self.photo_clips.get(&i).copied().unwrap_or_else(|| {
            let (a, b) = photo_slot(tl, i, self.photos.len());
            PhotoClip { start_s: (a - origin) / 1000.0, end_s: (b - origin) / 1000.0 }
        })
    }

    /// A new project from optional lyrics, song, names and preset. Without a title, "Artist - Title" is read
    /// from the song's file name.
    pub fn create(
        lyrics: Option<&str>,
        song: Option<PathBuf>,
        title: Option<String>,
        artist: Option<String>,
        preset: Option<Preset>,
    ) -> Project {
        let mut p = Project::default();
        if let Some(l) = lyrics {
            p.src = convert::lyrics_to_code(l);
        }
        if let (None, Some(song)) = (&title, &song) {
            let stem = song.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            match stem.split_once(" - ") {
                Some((a, t)) => {
                    p.look.artist = a.trim().into();
                    p.look.title = t.trim().into();
                }
                None => p.look.title = stem,
            }
        }
        if let Some(t) = title {
            p.look.title = t;
        }
        if let Some(a) = artist {
            p.look.artist = a;
        }
        if let Some(pr) = preset {
            p.fx = Effects::preset(pr);
        }
        p.song = song;
        p
    }

    /// Decodes the memory photos. Returns the media and any per-photo errors.
    pub fn media(&self) -> (Media, Vec<String>) {
        Media::load(&self.photos, self.photo_gray)
    }

    /// True when beat times change the picture (beat pulse set or keyed above zero).
    pub fn uses_beats(&self) -> bool {
        self.fx.beat_pulse > 0.0 || self.keys.iter().any(|tr| tr.param == Param::BeatPulse && tr.keys.iter().any(|k| k.v > 0.0))
    }

    /// Cover settings combined with the title, artist, handle and file name from the look.
    pub fn cover_spec(&self) -> Spec {
        Spec {
            title: self.look.title.clone(),
            artist: self.look.artist.clone(),
            hook: self.cover.hook.clone(),
            line: self.cover.line,
            handle: self.look.watermark.clone(),
            file_name: self.look.file_name.clone(),
        }
    }

    pub fn timeline(&self) -> Timeline {
        // sized by the real line count, never by a (possibly huge) override key
        let n = convert::normalize_lrc(&self.src).split('\n').count();
        let mut speeds = vec![1.0; n];
        for (&i, l) in self.lines.range(..n) {
            speeds[i] = l.speed as f64;
        }
        timeline::build(&self.src, self.speed, self.pause, self.look.suggest, self.look.lead_ms(), &speeds)
    }

    /// Base values with every keyframe track applied at timeline time `t`.
    pub fn resolve(&self, t: f64) -> Resolved {
        let mut r = Resolved { cam: self.cam, look: self.look.clone(), fx: self.fx };
        for tr in &self.keys {
            if let Some(v) = tr.eval(t) {
                tr.param.set(&mut r.cam, &mut r.look, &mut r.fx, v);
            }
        }
        r
    }

    /// Checks every number is finite and in range, keys are sorted, lists are bounded and
    /// song / photo paths are absolute local paths. `sanitize` fixes everything but the paths.
    pub fn validate(&self) -> Result<(), String> {
        in_range64("speed", self.speed, SPEED_RANGE)?;
        in_range64("pause", self.pause, PAUSE_RANGE)?;
        in_range64("offset_s", self.offset_s, (0.0, MAX_OFFSET_S))?;
        if let Some(c) = self.song_clip {
            in_range64("song_clip.start_s", c.start_s, (0.0, MAX_OFFSET_S))?;
            in_range64("song_clip.in_s", c.in_s, (0.0, MAX_OFFSET_S))?;
            in_range64("song_clip.out_s", c.out_s, (0.0, MAX_OFFSET_S))?;
            if c.out_s <= c.in_s {
                return Err("The audio out point must be after the in point.".into());
            }
        }
        for (&i, c) in &self.photo_clips {
            in_range64("photo_clip.start_s", c.start_s, (0.0, MAX_OFFSET_S))?;
            in_range64("photo_clip.end_s", c.end_s, (0.0, MAX_OFFSET_S))?;
            if i >= self.photos.len() || c.end_s <= c.start_s {
                return Err(format!("Invalid timing for photo {}.", i + 1));
            }
        }
        let (mut cam, mut look, mut fx) = (self.cam, self.look.clone(), self.fx);
        for p in Param::ALL {
            in_range32(p.label(), *p.field(&mut cam, &mut look, &mut fx), p.range())?;
        }
        for tr in &self.keys {
            for k in &tr.keys {
                if !(k.t.is_finite() && k.t >= 0.0) {
                    return Err(format!("{} keyframe time must be a finite number >= 0 (got {})", tr.param.label(), k.t));
                }
                in_range32(&format!("{} keyframe value", tr.param.label()), k.v, tr.param.range())?;
            }
            if !tr.keys.is_sorted_by(|a, b| a.t <= b.t) {
                return Err(format!("{} keyframes must be sorted by time", tr.param.label()));
            }
        }
        if let Some((&i, _)) = self.lines.range(MAX_LINES..).next() {
            return Err(format!("line override {i} is out of range (max {})", MAX_LINES - 1));
        }
        for (i, l) in &self.lines {
            in_range32(&format!("lines.{i}.speed"), l.speed, LINE_SPEED_RANGE)?;
        }
        if self.cover.line > MAX_LINES {
            return Err(format!("cover.line must be at most {MAX_LINES}"));
        }
        if self.photos.len() > MAX_PHOTOS {
            return Err(format!("at most {MAX_PHOTOS} photos are allowed (got {})", self.photos.len()));
        }
        if let Some(s) = &self.song {
            local_path(s).map_err(|e| format!("song: {e}"))?;
        }
        for p in &self.photos {
            local_path(p).map_err(|e| format!("photo: {e}"))?;
        }
        Ok(())
    }

    /// Clamps every number into its allowed range (NaN becomes the default), drops bad keyframes and
    /// out-of-range line overrides, sorts keys and trims the photo list. Paths are left alone.
    pub fn sanitize(&mut self) {
        let d = Project::default();
        self.speed = clamp64(self.speed, SPEED_RANGE, d.speed);
        self.pause = clamp64(self.pause, PAUSE_RANGE, d.pause);
        self.offset_s = clamp64(self.offset_s, (0.0, MAX_OFFSET_S), 0.0);
        let second = |s| clamp64(s, (0.0, MAX_OFFSET_S), 0.0);
        if let Some(c) = &mut self.song_clip {
            *c = SongClip { start_s: second(c.start_s), in_s: second(c.in_s), out_s: second(c.out_s) };
            if c.out_s <= c.in_s {
                self.song_clip = None;
            }
        }
        let (mut dc, mut dl, mut dfx) = (d.cam, d.look, d.fx);
        for p in Param::ALL {
            let def = *p.field(&mut dc, &mut dl, &mut dfx);
            let v = p.field(&mut self.cam, &mut self.look, &mut self.fx);
            *v = clamp32(*v, p.range(), def);
        }
        for tr in &mut self.keys {
            tr.keys.retain(|k| k.t.is_finite());
            for k in &mut tr.keys {
                k.t = k.t.max(0.0);
                k.v = clamp32(k.v, tr.param.range(), tr.param.range().0);
            }
            tr.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        let _ = self.lines.split_off(&MAX_LINES);
        for l in self.lines.values_mut() {
            l.speed = clamp32(l.speed, LINE_SPEED_RANGE, 1.0);
        }
        self.cover.line = self.cover.line.min(MAX_LINES);
        self.photos.truncate(MAX_PHOTOS);
        self.photo_clips.retain(|&i, c| {
            *c = PhotoClip { start_s: second(c.start_s), end_s: second(c.end_s) };
            i < self.photos.len() && c.end_s > c.start_s
        });
    }

    /// Writes to a `.tmp` sibling, then renames it over `path`, so a failed save never leaves a half-written project.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("Could not save the project: {e}"))?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let res = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, path));
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Could not save {}: {e}", path.display()));
        }
        Ok(())
    }

    /// Saves to a file that must not exist yet (created atomically, so nothing in between can be clobbered).
    pub fn save_new(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("Could not save the project: {e}"))?;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                format!("{} already exists", path.display())
            } else {
                format!("Could not save {}: {e}", path.display())
            }
        })?;
        if let Err(e) = f.write_all(json.as_bytes()).and_then(|_| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(path);
            return Err(format!("Could not save {}: {e}", path.display()));
        }
        Ok(())
    }

    /// Parses project JSON: it must be an object with a numeric "version" (so random JSON files are rejected).
    /// Out-of-range numbers are clamped by `sanitize`.
    pub fn from_json(s: &str) -> Result<Project, String> {
        let v: serde_json::Value = serde_json::from_str(s).map_err(|e| e.to_string())?;
        if !v.get("version").is_some_and(serde_json::Value::is_u64) {
            return Err("it has no \"version\" field".into());
        }
        let mut p: Project = serde_json::from_value(v).map_err(|e| e.to_string())?;
        p.sanitize();
        Ok(p)
    }

    pub fn load(path: &Path) -> Result<Project, String> {
        let s = std::fs::read_to_string(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
        Project::from_json(&s).map_err(|e| format!("{} is not a valid Lyricom project: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f64, f32, Ease)]) -> Track {
        Track { param: Param::Glow, keys: keys.iter().map(|&(t, v, ease)| Key { t, v, ease }).collect() }
    }

    #[test]
    fn json_roundtrip() {
        let mut p = Project { song: Some(PathBuf::from(r"C:\music\song.mp3")), fx: Effects::preset(Preset::Dreamy), ..Project::default() };
        p.keys.push(track(&[(1000.0, 0.2, Ease::Ease), (3000.0, 1.1, Ease::Hold)]));
        p.lines.insert(3, LineFx { hit: Hit::Flash, color: Some([255, 80, 80]), speed: 1.5, camera: CamMove::Orbit });
        p.cover.sizes = [true, false, true];
        p.export.format = Format::Mkv;
        let json = serde_json::to_string_pretty(&p).unwrap();
        assert_eq!(serde_json::from_str::<Project>(&json).unwrap(), p);

        let path = std::env::temp_dir().join(format!("lyricom_roundtrip.{EXT}"));
        p.save(&path).unwrap();
        assert_eq!(Project::load(&path).unwrap(), p);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn empty_json_gives_defaults() {
        assert_eq!(serde_json::from_str::<Project>("{}").unwrap(), Project::default());
        let partial: Project = serde_json::from_str(r#"{"cam": {"motion": 0.2}, "fx": {"grain": 0.5}}"#).unwrap();
        assert_eq!(partial.cam, CamCfg { motion: 0.2, ..CamCfg::default() });
        assert_eq!(partial.fx, Effects { grain: 0.5, ..Effects::default() });
    }

    #[test]
    fn track_eval() {
        assert_eq!(Track::new(Param::Glow).eval(0.0), None);

        let lin = track(&[(0.0, 0.0, Ease::Linear), (1000.0, 1.0, Ease::Linear)]);
        assert_eq!(lin.eval(-50.0), Some(0.0));
        assert_eq!(lin.eval(500.0), Some(0.5));
        assert_eq!(lin.eval(5000.0), Some(1.0));

        let ease = track(&[(0.0, 0.0, Ease::Ease), (1000.0, 1.0, Ease::Linear)]);
        assert!((ease.eval(500.0).unwrap() - 0.5).abs() < 1e-6);
        assert!((ease.eval(250.0).unwrap() - lin.eval(250.0).unwrap()).abs() > 0.05);

        let hold = track(&[(0.0, 0.3, Ease::Hold), (1000.0, 1.0, Ease::Linear)]);
        assert_eq!(hold.eval(999.0), Some(0.3));
        assert_eq!(hold.eval(1000.0), Some(1.0));
    }

    #[test]
    fn key_editing() {
        let mut tr = Track::new(Param::Glow);
        tr.set_key(2000.0, 0.5);
        tr.set_key(1000.0, 0.1);
        assert_eq!(tr.set_key(2000.4, 0.9), 1);
        assert_eq!(tr.keys.iter().map(|k| (k.t, k.v)).collect::<Vec<_>>(), vec![(1000.0, 0.1), (2000.0, 0.9)]);
        assert_eq!(tr.move_key(0, 3000.0), Some(1));
        assert_eq!(tr.keys[1].t, 3000.0);
        assert!(tr.remove_key(5).is_none());
        assert_eq!(tr.remove_key(0).map(|k| k.t), Some(2000.0));
    }

    #[test]
    fn resolve_applies_tracks() {
        let mut p = Project::default();
        p.keys.push(track(&[(0.0, 0.0, Ease::Linear), (1000.0, 1.0, Ease::Linear)]));
        p.keys.push(Track { param: Param::Depth, keys: vec![Key { t: 0.0, v: 0.25, ease: Ease::Hold }] });
        let r = p.resolve(500.0);
        assert_eq!(r.fx.glow, 0.5);
        assert_eq!(r.cam.depth, 0.25);
        assert_eq!(r.fx.vignette, p.fx.vignette);
        assert_eq!(Param::Glow.get(&r.cam, &r.look, &r.fx), 0.5);
    }

    #[test]
    fn beats_map_to_timeline() {
        let on = [0.5, 2.0, 3.25];
        assert_eq!(beats_to_timeline(&on, true, 1.0), vec![500.0, 2000.0, 3250.0]);
        assert_eq!(beats_to_timeline(&on, false, 1.0), vec![1000.0, 2250.0]);
        assert!(beats_to_timeline(&on, false, 10.0).is_empty());
    }

    #[test]
    fn create_reads_song_name_and_preset() {
        let p = Project::create(None, Some(PathBuf::from(r"C:\m\Some Band - Night Song.mp3")), None, None, Some(Preset::Noir));
        assert_eq!((p.look.artist.as_str(), p.look.title.as_str()), ("Some Band", "Night Song"));
        assert_eq!(p.fx, Effects::preset(Preset::Noir));
        let q = Project::create(Some("hello there"), None, Some("T".into()), Some("A".into()), None);
        assert_eq!((q.look.artist.as_str(), q.look.title.as_str()), ("A", "T"));
        assert!(q.src.contains("hello") || q.src.contains("there"), "{}", q.src);
        assert_eq!(Preset::parse("retro-crt"), Some(Preset::RetroCrt));
        assert_eq!(Preset::parse("Cinematic"), Some(Preset::Cinematic));
        assert_eq!(Preset::parse("loud"), None);
    }

    #[test]
    fn uses_beats_only_when_pulsing() {
        let mut p = Project::default();
        assert!(!p.uses_beats());
        p.keys.push(Track { param: Param::BeatPulse, keys: vec![Key { t: 0.0, v: 0.5, ease: Ease::Linear }] });
        assert!(p.uses_beats());
    }

    #[test]
    fn huge_line_keys_do_not_size_the_timeline() {
        let mut p = Project::default();
        p.lines.insert(usize::MAX, LineFx { speed: 2.0, ..LineFx::default() });
        p.lines.insert(1 << 40, LineFx::default());
        p.lines.insert(1, LineFx { speed: 2.0, ..LineFx::default() });
        assert_eq!(p.timeline().lines.len(), Project::default().timeline().lines.len());
        p.sanitize();
        assert_eq!(p.lines.keys().copied().collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn load_requires_a_version() {
        assert!(Project::from_json("{}").unwrap_err().contains("version"));
        assert!(Project::from_json(r#"{"name": "x", "scripts": {}}"#).is_err());
        assert!(Project::from_json(r#"{"version": "1"}"#).is_err());
        assert!(Project::from_json("[1, 2]").is_err());
        assert_eq!(Project::from_json(r#"{"version": 1}"#).unwrap(), Project::default());
        let p = Project::from_json(r#"{"version": 1, "speed": 1e9, "lines": {"18446744073709551615": {}}}"#).unwrap();
        assert_eq!(p.speed, SPEED_RANGE.1);
        assert!(p.lines.is_empty());
    }

    #[test]
    fn sanitize_clamps_everything() {
        let mut p = Project {
            speed: f64::NAN,
            pause: -5.0,
            offset_s: f64::INFINITY,
            photos: vec![PathBuf::from(r"C:\a.jpg"); MAX_PHOTOS + 5],
            ..Project::default()
        };
        p.fx.glow = f32::NAN;
        p.fx.contrast = 99.0;
        p.cam.depth = -1.0;
        p.look.photo_strength = f32::INFINITY;
        p.cover.line = usize::MAX;
        p.lines.insert(0, LineFx { speed: 0.0, ..LineFx::default() });
        p.lines.insert(2, LineFx { speed: f32::NAN, ..LineFx::default() });
        p.keys.push(Track {
            param: Param::Glow,
            keys: vec![
                Key { t: 3000.0, v: 9.0, ease: Ease::Linear },
                Key { t: f64::NAN, v: 0.5, ease: Ease::Linear },
                Key { t: -10.0, v: f32::NAN, ease: Ease::Linear },
            ],
        });
        assert!(p.validate().is_err());
        p.sanitize();
        p.validate().unwrap();
        assert_eq!((p.speed, p.pause, p.offset_s), (75.0, 0.0, MAX_OFFSET_S));
        assert_eq!((p.fx.glow, p.fx.contrast, p.cam.depth, p.look.photo_strength), (Effects::default().glow, 1.5, 0.0, 1.0));
        assert_eq!((p.lines[&0].speed, p.lines[&2].speed), (LINE_SPEED_RANGE.0, 1.0));
        assert_eq!((p.cover.line, p.photos.len()), (MAX_LINES, MAX_PHOTOS));
        assert_eq!(p.keys[0].keys.iter().map(|k| (k.t, k.v)).collect::<Vec<_>>(), vec![(0.0, 0.0), (3000.0, 1.5)]);
    }

    #[test]
    fn validate_reports_problems() {
        Project::default().validate().unwrap();
        let bad = |f: &dyn Fn(&mut Project)| {
            let mut p = Project::default();
            f(&mut p);
            p.validate().unwrap_err()
        };
        assert!(bad(&|p| p.speed = 1.0).contains("speed"));
        assert!(bad(&|p| p.pause = 60_001.0).contains("pause"));
        assert!(bad(&|p| p.offset_s = -1.0).contains("offset_s"));
        assert!(bad(&|p| p.fx.warmth = f32::NAN).contains("Warmth"));
        assert!(
            bad(&|p| {
                p.lines.insert(MAX_LINES, LineFx::default());
            })
            .contains("line override")
        );
        assert!(
            bad(&|p| {
                p.lines.insert(0, LineFx { speed: 11.0, ..LineFx::default() });
            })
            .contains("lines.0.speed")
        );
        assert!(bad(&|p| p.keys.push(track(&[(-1.0, 0.5, Ease::Linear)]))).contains("keyframe time"));
        assert!(bad(&|p| p.keys.push(track(&[(2.0, 0.5, Ease::Linear), (1.0, 0.5, Ease::Linear)]))).contains("sorted"));
        assert!(bad(&|p| p.cover.line = MAX_LINES + 1).contains("cover.line"));
        assert!(bad(&|p| p.photos = vec![PathBuf::from(r"C:\a.jpg"); MAX_PHOTOS + 1]).contains("photos"));
        assert!(bad(&|p| p.song = Some(PathBuf::from(r"\\evil\share\a.mp3"))).contains("song"));
        assert!(bad(&|p| p.photos = vec![PathBuf::from("rel.jpg")]).contains("photo"));
    }

    #[test]
    fn local_paths_only() {
        let abs = if cfg!(windows) { r"C:\music\a.mp3" } else { "/music/a.mp3" };
        local_path(Path::new(abs)).unwrap();
        for p in
            [r"\\server\share\a.mp3", "//server/share/a.mp3", r"\/server\a.mp3", r"\\?\C:\a.mp3", "http://x/a.mp3", "a.mp3", r"..\a.mp3"]
        {
            assert!(local_path(Path::new(p)).is_err(), "{p}");
        }
    }

    #[test]
    fn save_is_atomic_and_save_new_refuses_existing() {
        let path = std::env::temp_dir().join(format!("lyricom_save_{}.{EXT}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let p = Project::default();
        p.save_new(&path).unwrap();
        assert!(p.save_new(&path).unwrap_err().contains("already exists"));
        p.save(&path).unwrap();
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        assert!(!PathBuf::from(tmp).exists());
        assert_eq!(Project::load(&path).unwrap(), p);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn line_speed_slows_a_line() {
        let mut p = Project { src: "abcdefghij\nklmnopqrst\nuvwxyz".into(), ..Project::default() };
        let line_time = |tl: &Timeline| {
            let a = tl.lines[1].start;
            tl.times[a + tl.lines[1].len - 1] - tl.times[a]
        };
        let normal = line_time(&p.timeline());
        p.lines.insert(1, LineFx { speed: 2.0, ..LineFx::default() });
        let slow = line_time(&p.timeline());
        assert!(slow > normal * 1.5, "{slow} vs {normal}");
    }
}
