use crate::convert::INDENT;
use crate::overlay::{Content, Layer};
use crate::project::{CamMove, Effects, Hit, LineFx, LineTransition, TextAnim, Transition};
use crate::timeline::{Diag, Kind, Rgb, Timeline, color};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path as FsPath, PathBuf};
use tiny_skia::{
    Color, FillRule, GradientStop, Paint, Path, PathBuilder, PathSegment, Pattern, Pixmap, PixmapPaint, Point, RadialGradient, Rect,
    SpreadMode, Stroke, Transform,
};

pub const W: f32 = 1080.0;
pub const H: f32 = 1920.0;
pub(crate) const FS: f32 = 80.0;
const LH: f32 = FS * 2.1;

// editor frame, in output pixels
const TAB_H: f32 = 88.0;
const CRUMB_H: f32 = 46.0;
const STATUS_H: f32 = 58.0;
const MINIMAP_W: f32 = 104.0;
const TIP_MS: f64 = 2000.0;

/// Distance from the eye to the screen plane, in output pixels. Smaller = stronger perspective.
const FOCAL: f32 = 1500.0;

/// Intro card length added before typing starts (untimed lyrics) and outro card length after the end.
pub const INTRO_MS: f64 = 2600.0;
pub const OUTRO_MS: f64 = 2800.0;
const FADE_IN_MS: f64 = 800.0;
const FADE_OUT_MS: f64 = 1200.0;
/// How long a line-start hit lasts.
const HIT_MS: f64 = 350.0;
/// Decay time of the beat pulse.
const BEAT_MS: f64 = 140.0;
/// Decay time of the pulse effect.
const PULSE_MS: f64 = 180.0;
/// Text animators: pop length, wave period and how long a char keeps bobbing, scramble and fade-up lengths.
const POP_MS: f64 = 260.0;
const WAVE_PERIOD_MS: f64 = 650.0;
const WAVE_MS: f64 = 1800.0;
const SCRAMBLE_MS: f64 = 160.0;
const FADE_UP_MS: f64 = 300.0;
/// Glyphs a scrambling char flickers through.
const SCRAMBLE: &[u8] = b"!<>-_/[]{}=+*^?#$%&@0123456789ABCDEFXZ";
/// `Stepper::settle` runs the camera this long before a seek, in at most this many 60 fps steps.
const SETTLE_MS: f64 = 2500.0;
const SETTLE_STEPS: usize = 150;
/// Photos larger than this (either side) or needing more memory than `MAX_PHOTO_BYTES` are refused.
const MAX_PHOTO_SIDE: u32 = 16_384;
const MAX_PHOTO_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) const ERR: Rgb = (0xf1, 0x4c, 0x4c);
pub(crate) const UI_FG: Rgb = (0xcc, 0xcc, 0xcc);
pub(crate) const UI_DIM: Rgb = (0x8b, 0x8b, 0x8b);
const UI_BAR: Rgb = (0x15, 0x17, 0x19);
pub(crate) const UI_EDGE: Rgb = (0x2b, 0x2e, 0x31);
pub(crate) const UI_ACCENT: Rgb = (0x22, 0xd3, 0xee);
const UI_LINK: Rgb = (0x4d, 0xaa, 0xfc);
pub(crate) const EDITOR_BG: Rgb = (0x0b, 0x0d, 0x0f);

/// What the video shows besides the code itself.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub watermark: String,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub frame: bool,
    pub suggest: bool,
    pub errors: bool,
    pub fade: bool,
    pub intro: bool,
    pub outro: bool,
    /// 0..1, how strongly the memory photos show through.
    pub photo_strength: f32,
    /// How the earlier lines make way for each new line; a line's `LineFx::transition` overrides it.
    pub transition: Transition,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            transition: Transition::default(),
            watermark: String::new(),
            file_name: "lyrics.js".into(),
            title: String::new(),
            artist: String::new(),
            frame: true,
            suggest: true,
            errors: true,
            fade: true,
            intro: true,
            outro: true,
            photo_strength: 0.35,
        }
    }
}

impl Look {
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.watermark.chars().chain(self.file_name.chars()).chain(self.title.chars()).chain(self.artist.chars())
    }

    /// Typing starts this much later for untimed lyrics so the intro card has room.
    pub fn lead_ms(&self) -> f64 {
        if self.intro { INTRO_MS } else { 0.0 }
    }

    /// Last moment of the video for this timeline.
    pub fn end_t(&self, tl: &Timeline) -> f64 {
        tl.end_t + if self.outro { OUTRO_MS } else { 0.0 }
    }

    /// Brightness 0..1 for the start/finish fade.
    pub fn fade_at(&self, t: f64, start: f64, end: f64) -> f32 {
        if !self.fade {
            return 1.0;
        }
        ((t - start) / FADE_IN_MS).min((end - t) / FADE_OUT_MS).clamp(0.0, 1.0) as f32
    }
}

/// Camera settings from the style panel.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CamCfg {
    /// 0..1 push-in, follow and tilt.
    pub motion: f32,
    /// 0..1 3D swing (perspective yaw / pitch).
    pub depth: f32,
    /// Leave room for the minimap.
    pub framed: bool,
}

impl Default for CamCfg {
    fn default() -> Self {
        CamCfg { motion: 0.7, depth: 0.6, framed: true }
    }
}

/// Memory photos, already decoded and sized.
#[derive(Default)]
pub struct Media {
    pub photos: Vec<Pixmap>,
    pub photo_indices: Vec<usize>,
}

impl Media {
    /// Loads photos, honouring phone rotation, scaled to at most 1000 px. Returns the media and any errors.
    pub fn load(paths: &[PathBuf], gray: bool) -> (Media, Vec<String>) {
        let mut photos = Vec::new();
        let mut photo_indices = Vec::new();
        let mut errors = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            match crate::project::local_path(p).and_then(|_| load_photo(p, gray)) {
                Ok(px) => {
                    photos.push(px);
                    photo_indices.push(i);
                }
                Err(e) => errors
                    .push(format!("{}: {e}", p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().to_string()))),
            }
        }
        (Media { photos, photo_indices }, errors)
    }
}

/// Everything one frame is drawn from. `look` and `fx` already have keyframes applied for this frame.
pub struct Scene<'a> {
    pub tl: &'a Timeline,
    pub look: &'a Look,
    pub fx: &'a Effects,
    /// Per-line overrides by code line index.
    pub lines: &'a BTreeMap<usize, LineFx>,
    /// Beat times in timeline ms, sorted.
    pub beats: &'a [f64],
    pub media: &'a Media,
    pub photo_clips: Option<(&'a BTreeMap<usize, crate::project::PhotoClip>, f64)>,
    pub layers: &'a [Layer],
}

impl Scene<'_> {
    fn line_color(&self, i: usize) -> Option<Rgb> {
        self.lines.get(&i)?.color.map(|c| (c[0], c[1], c[2]))
    }

    /// Time since the latest start of a line with `hit`, while that hit is still running.
    fn hit_age(&self, t: f64, hit: Hit) -> Option<f64> {
        self.lines
            .iter()
            .filter(|(_, l)| l.hit == hit)
            .filter_map(|(&i, _)| {
                let ln = self.tl.lines.get(i).filter(|l| l.len > 0)?;
                let age = t - self.tl.times[ln.start];
                (0.0..HIT_MS).contains(&age).then_some(age)
            })
            .min_by(f64::total_cmp)
    }

    /// Beat pulse, 0..beat_pulse, jumping up on each beat and dying away.
    fn pulse(&self, t: f64) -> f32 {
        if self.fx.beat_pulse <= 0.001 {
            return 0.0;
        }
        let i = self.beats.partition_point(|&b| b <= t);
        if i == 0 {
            return 0.0;
        }
        self.fx.beat_pulse * (-(t - self.beats[i - 1]) / BEAT_MS).exp() as f32
    }

    /// The pulse effect, 0..pulse: up on each detected beat (or on the BPM grid when not locked to beats or
    /// there are none), dying away before the next.
    fn rhythm(&self, t: f64) -> f32 {
        let fx = self.fx;
        if fx.pulse <= 0.001 {
            return 0.0;
        }
        let age = if fx.pulse_beats && !self.beats.is_empty() {
            let i = self.beats.partition_point(|&b| b <= t);
            if i == 0 {
                return 0.0;
            }
            t - self.beats[i - 1]
        } else {
            t.max(0.0).rem_euclid(60_000.0 / fx.pulse_bpm.max(1.0) as f64)
        };
        fx.pulse * (-age / PULSE_MS).exp() as f32
    }

    fn anim_of(&self, line: usize) -> TextAnim {
        self.lines.get(&line).and_then(|l| l.anim).unwrap_or(self.fx.text_anim)
    }

    /// The transition into `cur_line` and how far it has run (0..1) at `t`, while it runs. It starts when the
    /// line becomes the current one; the first line has nothing to move away from.
    fn transition(&self, t: f64, cur_line: usize) -> Option<(LineTransition, f32)> {
        let tr = self.lines.get(&cur_line).and_then(|l| l.transition).unwrap_or(self.look.transition);
        if tr.kind == LineTransition::None || cur_line == 0 {
            return None;
        }
        let first = self.tl.line_of.partition_point(|&l| l < cur_line);
        let since = *self.tl.times.get(first.checked_sub(1)?)?;
        let u = (t - since) / (f64::from(tr.secs.max(0.01)) * 1000.0);
        (0.0..1.0).contains(&u).then_some((tr.kind, u as f32))
    }
}

/// Smooth noise in -1..1 along `x`, from `hash01` at whole numbers.
fn smooth_noise(x: f64, salt: u32) -> f32 {
    let i = x.floor();
    let f = (x - i) as f32;
    let i = i as i64 as usize;
    let (a, b) = (hash01(i, salt), hash01(i.wrapping_add(1), salt));
    (a + (b - a) * f * f * (3.0 - 2.0 * f)) * 2.0 - 1.0
}

/// Handheld camera offset at `t`: x and y in output pixels at scale 1, and roll in radians.
/// Depends on `t` alone, so a frame looks the same however playback reached it.
fn shake_at(fx: &Effects, t: f64) -> (f32, f32, f32) {
    let u = t / 1000.0 * (0.5 + 7.5 * fx.shake_speed as f64);
    let n = |salt| smooth_noise(u, salt) + 0.5 * smooth_noise(u * 2.3, salt + 7);
    (n(61) * 30.0 * fx.shake, n(62) * 30.0 * fx.shake, n(63) * 0.02 * fx.shake)
}

/// How a char typed `age` ms ago looks under `anim`: (vertical offset, scale, opacity, glyph).
/// `k` (its index in the text) and `t` seed the scramble.
fn animate(anim: TextAnim, k: usize, c: char, age: f64, t: f64) -> (f32, f32, f32, char) {
    let u = |ms: f64| (age / ms).clamp(0.0, 1.0) as f32;
    match anim {
        TextAnim::Typewriter => (0.0, 1.0, 1.0, c),
        TextAnim::Pop => {
            // ease-out-back: from nothing up to about 1.2x, settling at full size
            const C: f32 = 2.6;
            let x = u(POP_MS) - 1.0;
            (0.0, 1.0 + (C + 1.0) * x * x * x + C * x * x, u(90.0), c)
        }
        TextAnim::Wave => {
            let env = u(150.0) * (1.0 - ((age - WAVE_MS / 2.0) / (WAVE_MS / 2.0)).clamp(0.0, 1.0) as f32);
            let phase = (age / WAVE_PERIOD_MS * std::f64::consts::TAU) as f32;
            (-FS * 0.22 * phase.sin() * env, 1.0, 1.0, c)
        }
        TextAnim::Scramble if age < SCRAMBLE_MS => {
            let slot = (t / 40.0) as usize;
            let g = SCRAMBLE[(hash01(k.wrapping_mul(131) ^ slot, 91) * (SCRAMBLE.len() - 1) as f32) as usize];
            (0.0, 1.0, 0.8, g as char)
        }
        TextAnim::Scramble => (0.0, 1.0, 1.0, c),
        TextAnim::FadeUp => {
            let e = 1.0 - (1.0 - u(FADE_UP_MS)).powi(3);
            (FS * 0.5 * (1.0 - e), 1.0, e, c)
        }
    }
}

/// How long `anim` keeps changing a char after it is typed.
fn anim_ms(anim: TextAnim) -> f64 {
    match anim {
        TextAnim::Typewriter => 0.0,
        TextAnim::Pop => POP_MS,
        TextAnim::Wave => WAVE_MS,
        TextAnim::Scramble => SCRAMBLE_MS,
        TextAnim::FadeUp => FADE_UP_MS,
    }
}

/// 1 at the start of a hit, easing out to 0.
fn decay(age: f64) -> f32 {
    let u = (1.0 - age / HIT_MS).clamp(0.0, 1.0) as f32;
    u * u
}

/// Quick rise over the first 60 ms of a hit, then eases back.
fn punch(age: f64) -> f32 {
    const RISE: f64 = 60.0;
    if age < RISE {
        let u = (age / RISE) as f32;
        u * u * (3.0 - 2.0 * u)
    } else {
        let u = (1.0 - (age - RISE) / (HIT_MS - RISE)).clamp(0.0, 1.0) as f32;
        u * u * (3.0 - 2.0 * u)
    }
}

fn load_photo(path: &FsPath, gray: bool) -> Result<Pixmap, String> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PHOTO_SIDE);
    limits.max_image_height = Some(MAX_PHOTO_SIDE);
    limits.max_alloc = Some(MAX_PHOTO_BYTES);
    reader.limits(limits);
    let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = dec.dimensions();
    if w > MAX_PHOTO_SIDE || h > MAX_PHOTO_SIDE || dec.total_bytes() > MAX_PHOTO_BYTES {
        return Err(format!("image is too large ({w}x{h})"));
    }
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    img.apply_orientation(orient);
    let img = img.thumbnail(1000, 1000);
    let img = if gray { image::DynamicImage::ImageLuma8(img.to_luma8()) } else { img };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        for c in &mut px[..3] {
            *c = (*c as u16 * a / 255) as u8;
        }
    }
    Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(w, h).ok_or("empty image")?).ok_or_else(|| "bad image size".into())
}

fn language(file: &str) -> &'static str {
    match file.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "js" | "mjs" | "jsx" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "py" => "Python",
        "rs" => "Rust",
        "go" => "Go",
        "c" | "h" => "C",
        "cpp" | "cc" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "lua" => "Lua",
        _ => "Plain Text",
    }
}

pub(crate) fn badge(file: &str) -> (String, Rgb) {
    let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let col = match ext.as_str() {
        "js" | "mjs" | "jsx" => (0xf1, 0xe0, 0x5a),
        "ts" | "tsx" => (0x31, 0x78, 0xc6),
        "py" => (0x4b, 0x8b, 0xbe),
        "rs" => (0xde, 0xa5, 0x84),
        _ => (0x9a, 0x9a, 0x9a),
    };
    (ext.chars().take(2).collect::<String>().to_uppercase(), col)
}

/// System monospace fonts, tried after any font placed in a `fonts` folder next to the app.
const FONT_PATHS: &[&str] = &[
    r"C:\Windows\Fonts\CascadiaMono.ttf",
    r"C:\Windows\Fonts\consolab.ttf",
    r"C:\Windows\Fonts\consola.ttf",
    "/System/Library/Fonts/Menlo.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf",
    // Android
    "/system/fonts/DroidSansMono.ttf",
    "/system/fonts/CutiveMono.ttf",
];

fn font_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("fonts")))
        && let Ok(rd) = std::fs::read_dir(dir)
    {
        let mut own: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf")))
            .collect();
        own.sort();
        out.extend(own);
    }
    out.extend(FONT_PATHS.iter().map(PathBuf::from));
    out
}

#[derive(Clone)]
pub struct Font {
    face: ttf_parser::Face<'static>,
    px_per_unit: f32,
    pub cw: f32,
    glyphs: HashMap<char, Option<Path>>,
}

struct Outline {
    pb: PathBuilder,
    s: f32,
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pb.move_to(x * self.s, -y * self.s);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.pb.line_to(x * self.s, -y * self.s);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.pb.quad_to(x1 * self.s, -y1 * self.s, x * self.s, -y * self.s);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.pb.cubic_to(x1 * self.s, -y1 * self.s, x2 * self.s, -y2 * self.s, x * self.s, -y * self.s);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

impl Font {
    pub fn load() -> Result<Font, String> {
        for p in font_candidates() {
            let Ok(data) = std::fs::read(&p) else { continue };
            let data: &'static [u8] = Box::leak(data.into_boxed_slice());
            let Ok(mut face) = ttf_parser::Face::parse(data, 0) else { continue };
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 600.0);
            let px_per_unit = FS / face.units_per_em() as f32;
            let Some(m) = face.glyph_index('M') else { continue };
            let cw = face.glyph_hor_advance(m).unwrap_or(0) as f32 * px_per_unit;
            let mut f = Font { face, px_per_unit, cw, glyphs: HashMap::new() };
            f.prepare(' '..='~');
            return Ok(f);
        }
        Err("No monospace font found. Put a .ttf into a 'fonts' folder next to the app.".into())
    }

    /// Glyph outlines are cached up front so the font can be shared read-only across render threads.
    pub fn prepare(&mut self, chars: impl Iterator<Item = char>) {
        for c in chars {
            if self.glyphs.contains_key(&c) {
                continue;
            }
            let path = self.face.glyph_index(c).and_then(|g| {
                let mut o = Outline { pb: PathBuilder::new(), s: self.px_per_unit };
                self.face.outline_glyph(g, &mut o)?;
                o.pb.finish()
            });
            self.glyphs.insert(c, path);
        }
    }

    fn glyph(&self, c: char) -> Option<&Path> {
        self.glyphs.get(&c).and_then(Option::as_ref)
    }

    fn gut(&self) -> f32 {
        self.cw * 2.4
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Cam {
    x: f32,
    y: f32,
    z: f32,
    rot: f32,
    yaw: f32,
    pitch: f32,
    ax: f32,
    ay: f32,
    fin: f32,
}

impl Default for Cam {
    fn default() -> Self {
        Cam { x: 0.0, y: 0.0, z: 0.8, rot: 0.0, yaw: 0.0, pitch: 0.0, ax: W * 0.07, ay: H * 0.5, fin: 0.0 }
    }
}

/// World (code) space to output space at scale 1, ignoring the 3D swing.
fn cam_transform(c: &Cam) -> Transform {
    Transform::from_translate(c.ax, c.ay).pre_rotate(c.rot.to_degrees()).pre_scale(c.z, c.z).pre_translate(-c.x, -c.y)
}

/// Perspective camera. The code lies on a plane that swings around the caret (the anchor point).
#[derive(Clone, Copy)]
struct View {
    c: Cam,
    s: f32,
    pre: Transform,
}

impl View {
    fn new(c: Cam, s: f32) -> View {
        View { c, s, pre: Transform::identity() }
    }

    /// Same camera, with an extra world-space transform applied first (echo trails).
    fn with_pre(self, pre: Transform) -> View {
        View { pre, ..self }
    }

    fn scaled(self, k: f32) -> View {
        View { s: self.s * k, ..self }
    }

    fn project(&self, x: f32, y: f32) -> (f32, f32) {
        let mut pt = [Point::from_xy(x, y)];
        self.pre.map_points(&mut pt);
        let c = &self.c;
        let (dx, dy) = ((pt[0].x - c.x) * c.z, (pt[0].y - c.y) * c.z);
        let (sr, cr) = c.rot.sin_cos();
        let (rx, ry) = (dx * cr - dy * sr, dx * sr + dy * cr);
        let (sy, cy) = c.yaw.sin_cos();
        let (sp, cp) = c.pitch.sin_cos();
        let (x1, z1) = (rx * cy, rx * sy);
        let (y2, z2) = (ry * cp, z1 + ry * sp);
        let k = FOCAL / (FOCAL + z2).max(FOCAL * 0.3);
        let (px, py) = (c.ax + x1, c.ay + y2);
        let (ox, oy) = (W / 2.0, H / 2.0);
        ((ox + (px - ox) * k) * self.s, (oy + (py - oy) * k) * self.s)
    }

    /// Affine map that matches the projection around (x, y); good enough for one glyph.
    fn at(&self, x: f32, y: f32) -> Transform {
        let h = 4.0;
        let (px, py) = self.project(x, y);
        let (ax, ay) = self.project(x + h, y);
        let (bx, by) = self.project(x, y + h);
        let (a, b) = ((ax - px) / h, (ay - py) / h);
        let (c, d) = ((bx - px) / h, (by - py) / h);
        Transform::from_row(a, b, c, d, px - a * x - c * y, py - b * x - d * y)
    }

    /// Linear size factor around (x, y), for stroke widths.
    fn scale_at(&self, x: f32, y: f32) -> f32 {
        let t = self.at(x, y);
        (t.sx * t.sy - t.kx * t.ky).abs().sqrt()
    }

    /// Projects every point of a world-space path.
    fn warp(&self, path: &Path) -> Option<Path> {
        let p = |q: Point| self.project(q.x, q.y);
        let mut pb = PathBuilder::new();
        for seg in path.segments() {
            match seg {
                PathSegment::MoveTo(a) => {
                    let (x, y) = p(a);
                    pb.move_to(x, y);
                }
                PathSegment::LineTo(a) => {
                    let (x, y) = p(a);
                    pb.line_to(x, y);
                }
                PathSegment::QuadTo(a, b) => {
                    let ((x1, y1), (x, y)) = (p(a), p(b));
                    pb.quad_to(x1, y1, x, y);
                }
                PathSegment::CubicTo(a, b, c) => {
                    let ((x1, y1), (x2, y2), (x, y)) = (p(a), p(b), p(c));
                    pb.cubic_to(x1, y1, x2, y2, x, y);
                }
                PathSegment::Close => pb.close(),
            }
        }
        pb.finish()
    }
}

/// Everything needed to draw one frame. Produced sequentially (camera smoothing), drawn in parallel.
#[derive(Clone, Copy, PartialEq)]
pub struct FrameParams {
    t: f64,
    saved: bool,
    shown: usize,
    cur_line: usize,
    cur_col: usize,
    caret_x: f32,
    caret_y: f32,
    cam: Cam,
    vx: f32,
    vy: f32,
    echo: Option<(usize, f32)>,
    caret_visible: bool,
    fade: f32,
    /// Beat pulse at this moment (already scaled by the effect amount).
    pulse: f32,
}

impl FrameParams {
    /// Brightness for the start/finish fade (1 = none).
    pub fn with_fade(mut self, fade: f32) -> FrameParams {
        self.fade = fade;
        self
    }
}

#[derive(Default)]
pub struct Stepper {
    cam: Cam,
    last_char: f64,
}

impl Stepper {
    pub fn reset(&mut self) {
        *self = Stepper::default();
    }

    /// Runs the camera for a moment before `t` so it is settled after a seek.
    /// Bounded by step count, so a huge `t` (where `u += dt` no longer changes `u`) cannot hang.
    pub fn settle(&mut self, font: &Font, scene: &Scene, t: f64, cfg: CamCfg) {
        self.reset();
        if !t.is_finite() {
            return;
        }
        let dt = 1000.0 / 60.0;
        let start = (t - SETTLE_MS).max(0.0);
        let n = (((t - start) / dt).ceil() as usize).min(SETTLE_STEPS);
        for i in 0..n {
            let u = start + i as f64 * dt;
            self.step(font, scene, u, (dt / 1000.0) as f32, true, cfg, u);
        }
    }

    /// `blink_ms` drives the idle cursor blink.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, font: &Font, scene: &Scene, t: f64, dt: f32, playing: bool, cfg: CamCfg, blink_ms: f64) -> FrameParams {
        let tl = scene.tl;
        let (motion, depth) = (cfg.motion, cfg.depth);
        let usable = if cfg.framed { 0.82 } else { 0.9 };
        let cw = font.cw;
        let gut = font.gut();
        let shown = tl.times.partition_point(|&x| x <= t);
        if shown > 0 && tl.times[shown - 1] > self.last_char {
            self.last_char = tl.times[shown - 1];
        }
        let cur_line = tl.line_of[shown];
        let cur_col = tl.col_of[shown];
        let caret_x = gut + cur_col as f32 * cw;
        let caret_y = cur_line as f32 * LH;
        let finishing = playing && t >= tl.fin_t;
        let tf = t as f32;

        let k = 1.0 - (-dt * if finishing { 2.2 } else { 4.0 }).exp();
        let k3 = 1.0 - (-dt * if finishing { 1.6 } else { 2.2 }).exp();
        let (px, py) = (self.cam.x, self.cam.y);
        let (tx, ty, tz, tax, tay, trot, tyaw, tpitch);
        if finishing {
            let cwid = gut + tl.max_cols as f32 * cw;
            let chei = tl.lines.len() as f32 * LH;
            tz = (W * (usable + 0.02) / cwid).min(H * 0.6 / chei).min(1.1);
            tx = cwid / 2.0 + if cfg.framed { MINIMAP_W * 0.5 / tz } else { 0.0 };
            ty = chei / 2.0 - LH / 2.0;
            tax = W / 2.0;
            tay = H / 2.0;
            trot = 0.0;
            tyaw = depth * 0.05 * (tf / 1800.0).sin();
            tpitch = -depth * 0.12;
        } else {
            let last = tl.lines.len() - 1;
            let wmax = (cur_line.saturating_sub(5)..=(cur_line + 1).min(last)).map(|i| tl.lines[i].len).fold(10, usize::max);
            let line_w = gut + (wmax as f32 + 1.5) * cw;
            let fit_z = (W * usable / line_w).clamp(0.5, 1.15);
            let typing = playing && cur_col > 0 && t - self.last_char < 500.0;
            let mv = scene.lines.get(&cur_line).map_or(CamMove::Auto, |l| l.camera);
            let zoom = match mv {
                CamMove::CloseUp => 1.25,
                CamMove::Wide => 0.8,
                _ => 1.0,
            };
            let (mut z, x);
            if typing && motion > 0.0 {
                z = (fit_z * (1.0 + 0.7 * motion)).min(1.3) * zoom;
                x = (caret_x - W * 0.6 / z).max(0.0);
            } else {
                z = fit_z * zoom;
                x = (caret_x + cw * 1.5 - W * usable / z).max(0.0);
            }
            z *= 1.0 + (tf / 2300.0).sin() * 0.015 * motion;
            tz = z;
            tx = x;
            ty = caret_y + (cur_line as f32 * 1.7).sin() * LH * 0.18 * motion;
            tax = W * 0.07;
            tay = H * 0.5;
            let roll = motion * if cur_line % 2 == 1 { 0.03 } else { -0.025 } + (tf / 2900.0).sin() * 0.008;
            // swing the page left/right per line, lean old lines back into the distance
            let side = if cur_line % 2 == 1 { 1.0 } else { -1.0 };
            let energy = if typing { 1.0 } else { 0.6 };
            let swing = depth * (side * 0.34 * energy + (tf / 3100.0).sin() * 0.06);
            tpitch = -depth * (0.42 * energy + (tf / 2600.0).sin() * 0.05);
            (trot, tyaw) = match mv {
                CamMove::TiltLeft => (roll - 0.08, swing - 0.18),
                CamMove::TiltRight => (roll + 0.08, swing + 0.18),
                CamMove::Orbit => {
                    // sweep across the page while the line is typed
                    let ln = &tl.lines[cur_line];
                    if ln.len > 0 {
                        let t0 = tl.times[ln.start];
                        let t1 = tl.times.get(ln.start + ln.len).copied().unwrap_or(tl.times[ln.start + ln.len - 1] + 500.0);
                        let u = ((t - t0) / (t1 - t0).max(1.0)).clamp(0.0, 1.0) as f32;
                        (roll, (u - 0.5) * 0.9)
                    } else {
                        (roll, swing)
                    }
                }
                _ => (roll, swing),
            };
        }
        let c = &mut self.cam;
        c.x += (tx - c.x) * k;
        c.y += (ty - c.y) * k;
        c.z += (tz - c.z) * k;
        c.ax += (tax - c.ax) * k;
        c.ay += (tay - c.ay) * k;
        c.rot += (trot - c.rot) * k;
        c.yaw += (tyaw - c.yaw) * k3;
        c.pitch += (tpitch - c.pitch) * k3;
        c.fin += (if finishing { 1.0 } else { 0.0 } - c.fin) * k;
        let vx = (c.x - px) * c.z;
        let vy = (c.y - py) * c.z;

        let echo =
            tl.echoes.iter().find(|e| t > e.1 && t < e.1 + 1900.0).map(|e| (e.0, (std::f64::consts::PI * (t - e.1) / 1900.0).sin() as f32));

        let idle = !playing || t - self.last_char > 450.0;
        let caret_visible = !idle || ((blink_ms / 530.0).floor() as i64) % 2 == 0;

        // beat pulse and hits ride on top of the smoothed camera so they stay snappy
        let mut cam = self.cam;
        let pulse = scene.pulse(t);
        let mut zk = (1.0 + 0.04 * pulse) * (1.0 + 0.07 * scene.rhythm(t));
        if let Some(age) = scene.hit_age(t, Hit::ZoomPunch) {
            zk *= 1.0 + 0.16 * punch(age);
        }
        if zk != 1.0 {
            // zoom about the caret so it stays where it is on screen
            cam.x = caret_x - (caret_x - cam.x) / zk;
            cam.y = caret_y - (caret_y - cam.y) / zk;
            cam.z *= zk;
        }
        if let Some(age) = scene.hit_age(t, Hit::Shake) {
            let e = decay(age);
            let slot = (t / 33.0) as usize;
            cam.ax += (hash01(slot, 11) - 0.5) * 68.0 * e;
            cam.ay += (hash01(slot, 12) - 0.5) * 68.0 * e;
            cam.rot += (hash01(slot, 13) - 0.5) * 0.07 * e;
        }
        // handheld shake adds its own speed (over a fixed 1/60 s, so it does not depend on dt) so the
        // motion blur follows it
        let (mut vx, mut vy) = (vx, vy);
        if scene.fx.shake > 0.001 {
            let (x, y, r) = shake_at(scene.fx, t);
            let (x0, y0, _) = shake_at(scene.fx, t - 1000.0 / 60.0);
            cam.ax += x;
            cam.ay += y;
            cam.rot += r;
            vx -= x - x0;
            vy -= y - y0;
        }

        FrameParams {
            t,
            saved: playing && t >= tl.fin_t,
            shown,
            cur_line,
            cur_col,
            caret_x,
            caret_y,
            cam,
            vx,
            vy,
            echo,
            caret_visible,
            fade: 1.0,
            pulse,
        }
    }
}

pub(crate) fn line_alpha(i: usize, cur: usize, fin: f32) -> f32 {
    if i >= cur {
        return 1.0;
    }
    let a = (0.62 - (cur - 1 - i) as f32 * 0.1).max(0.14);
    a + (1.0 - a) * fin
}

pub(crate) fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// The wavy underline editors draw under problems.
pub(crate) fn squiggle(x0: f32, x1: f32, y: f32) -> Option<Path> {
    let (step, amp) = (7.0, 4.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y);
    let (mut x, mut up) = (x0, true);
    while x < x1 {
        let nx = (x + step).min(x1);
        pb.quad_to((x + nx) / 2.0, if up { y - amp * 2.0 } else { y + amp * 2.0 }, nx, y);
        x = nx;
        up = !up;
    }
    pb.finish()
}

pub(crate) fn fill(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, rgb: Rgb, a: f32, ts: Transform) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pix.fill_rect(r, &paint(rgb, a), ts, None);
    }
}

pub(crate) fn fill_path(pix: &mut Pixmap, path: Option<Path>, rgb: Rgb, a: f32, ts: Transform) {
    if let Some(p) = path {
        pix.fill_path(&p, &paint(rgb, a), FillRule::Winding, ts, None);
    }
}

pub(crate) fn stroke_path(pix: &mut Pixmap, path: Option<Path>, rgb: Rgb, a: f32, width: f32, ts: Transform) {
    if let Some(p) = path {
        let st = Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pix.stroke_path(&p, &paint(rgb, a), &st, ts, None);
    }
}

/// Draws `s` with its left edge at `x`; returns the x after the last char.
#[allow(clippy::too_many_arguments)]
pub(crate) fn text(pix: &mut Pixmap, font: &Font, s: &str, x: f32, ymid: f32, size: f32, rgb: Rgb, a: f32, ts: Transform) -> f32 {
    let chars: Vec<char> = s.chars().collect();
    draw_chars(pix, font, &chars, x, ymid, size, rgb, a, ts);
    x + chars.len() as f32 * font.cw * size
}

// world-space drawing through the perspective camera

fn wfill(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, rgb: Rgb, a: f32, v: &View) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        wfill_path(pix, Some(PathBuilder::from_rect(r)), rgb, a, v);
    }
}

fn wfill_path(pix: &mut Pixmap, path: Option<Path>, rgb: Rgb, a: f32, v: &View) {
    if let Some(p) = path.and_then(|p| v.warp(&p)) {
        pix.fill_path(&p, &paint(rgb, a), FillRule::Winding, Transform::identity(), None);
    }
}

fn wstroke_path(pix: &mut Pixmap, path: Option<Path>, rgb: Rgb, a: f32, width: f32, v: &View) {
    let Some(path) = path else { return };
    let b = path.bounds();
    let w = width * v.scale_at(b.left() + b.width() / 2.0, b.top() + b.height() / 2.0);
    if let Some(p) = v.warp(&path) {
        let st = Stroke { width: w, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pix.stroke_path(&p, &paint(rgb, a), &st, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn wchars(pix: &mut Pixmap, font: &Font, chars: &[char], x0: f32, ymid: f32, size: f32, rgb: Rgb, alpha: f32, v: &View) {
    let p = paint(rgb, alpha);
    let base = FS * 0.35 * size;
    for (k, &c) in chars.iter().enumerate() {
        if c == ' ' {
            continue;
        }
        if let Some(path) = font.glyph(c) {
            let (gx, gy) = (x0 + k as f32 * font.cw * size, ymid + base);
            let t = v.at(gx, gy - base).pre_translate(gx, gy).pre_scale(size, size);
            pix.fill_path(path, &p, FillRule::Winding, t, None);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn wtext(pix: &mut Pixmap, font: &Font, s: &str, x: f32, ymid: f32, size: f32, rgb: Rgb, a: f32, v: &View) -> f32 {
    let chars: Vec<char> = s.chars().collect();
    wchars(pix, font, &chars, x, ymid, size, rgb, a, v);
    x + chars.len() as f32 * font.cw * size
}

fn kind_icon(pix: &mut Pixmap, kind: Kind, cx: f32, cy: f32, r: f32, a: f32, v: &View) {
    let (rgb, path) = match kind {
        Kind::Method => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.line_to(cx + r, cy);
            pb.line_to(cx, cy + r);
            pb.line_to(cx - r, cy);
            pb.close();
            ((0xb1, 0x80, 0xd7), pb.finish())
        }
        Kind::Variable => ((0x75, 0xbe, 0xff), rrect(cx - r, cy - r * 0.7, r * 2.0, r * 1.4, r * 0.3)),
        Kind::Property => ((0x75, 0xbe, 0xff), PathBuilder::from_circle(cx, cy, r * 0.8)),
        Kind::Keyword => {
            let mut pb = PathBuilder::new();
            for k in [-0.5, 0.0, 0.5] {
                pb.move_to(cx - r, cy + k * r);
                pb.line_to(cx + r * if k == 0.0 { 0.4 } else { 1.0 }, cy + k * r);
            }
            ((0xd4, 0xd4, 0xd4), pb.finish())
        }
    };
    wstroke_path(pix, path, rgb, a, r * 0.3, v);
}

pub(crate) fn paint(rgb: Rgb, alpha: f32) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color_rgba8(rgb.0, rgb.1, rgb.2, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
    p
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_chars(
    pix: &mut Pixmap,
    font: &Font,
    chars: &[char],
    x0: f32,
    ymid: f32,
    size: f32,
    rgb: Rgb,
    alpha: f32,
    ts: Transform,
) {
    let p = paint(rgb, alpha);
    let base = FS * 0.35 * size;
    for (k, &c) in chars.iter().enumerate() {
        if c == ' ' {
            continue;
        }
        if let Some(path) = font.glyph(c) {
            let t = ts.pre_translate(x0 + k as f32 * font.cw * size, ymid + base).pre_scale(size, size);
            pix.fill_path(path, &p, FillRule::Winding, t, None);
        }
    }
}

/// Glyph scale of a text layer `width` output pixels wide.
fn text_scale(font: &Font, text: &str, width: f32) -> f32 {
    let max_cols = text.lines().map(|line| line.chars().count()).max().unwrap_or(1).max(1);
    (width / (font.cw * max_cols as f32)).min(2.5)
}

/// A layer's box at one moment, in output pixels at scale 1 (1080 x 1920): centre, size and rotation
/// (degrees, clockwise, about the centre).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerBox {
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub rotation: f32,
}

impl LayerBox {
    /// True when output point (x, y) is inside the rotated box.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let (s, c) = self.rotation.to_radians().sin_cos();
        let (dx, dy) = (x - self.cx, y - self.cy);
        let (lx, ly) = (dx * c + dy * s, -dx * s + dy * c);
        lx.abs() <= self.w * 0.5 && ly.abs() <= self.h * 0.5
    }

    /// The corners, clockwise from the top left, rotated.
    pub fn corners(&self) -> [(f32, f32); 4] {
        let (s, c) = self.rotation.to_radians().sin_cos();
        let (hw, hh) = (self.w * 0.5, self.h * 0.5);
        [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].map(|(x, y)| (self.cx + x * c - y * s, self.cy + x * s + y * c))
    }
}

/// Where `layer` draws at video second `second` (None while it is hidden or outside its time). Photos are
/// looked up in `media`; a missing one gets a square.
pub fn layer_box(font: &Font, media: &Media, layer: &Layer, second: f64) -> Option<LayerBox> {
    let pose = layer.pose(second)?;
    let (cx, cy, w) = (pose.x * W, pose.y * H, pose.size * W);
    let (w, h) = match &layer.content {
        Content::Text(text) => {
            let size = text_scale(font, text, w);
            let cols = text.lines().map(|line| line.chars().count()).max().unwrap_or(1).max(1);
            let rows = text.lines().count().max(1);
            (cols as f32 * font.cw * size, ((rows - 1) as f32 * 1.1 + 1.0) * FS * size)
        }
        Content::Photo(index) => {
            let photo = media.photo_indices.iter().position(|i| i == index).and_then(|i| media.photos.get(i));
            (w, photo.map_or(w, |p| p.height() as f32 * w / p.width() as f32))
        }
        _ => (w, w),
    };
    Some(LayerBox { cx, cy, w, h, rotation: pose.rotation })
}

fn layer_shape(shape: &Content, x: f32, y: f32, radius: f32) -> Option<Path> {
    let bounds = Rect::from_xywh(x - radius, y - radius, radius * 2.0, radius * 2.0)?;
    match shape {
        Content::Rectangle => Some(PathBuilder::from_rect(bounds)),
        Content::Ellipse => PathBuilder::from_oval(bounds),
        Content::Star | Content::Heart => {
            let mut p = PathBuilder::new();
            if matches!(shape, Content::Star) {
                for i in 0..10 {
                    let angle = (i as f32 / 10.0 - 0.25) * std::f32::consts::TAU;
                    let r = radius * if i % 2 == 0 { 1.0 } else { 0.45 };
                    let (px, py) = (x + r * angle.cos(), y + r * angle.sin());
                    if i == 0 {
                        p.move_to(px, py);
                    } else {
                        p.line_to(px, py);
                    }
                }
            } else {
                p.move_to(x, y + radius);
                p.cubic_to(x - radius * 2.0, y - radius * 0.25, x - radius * 0.7, y - radius * 1.65, x, y - radius * 0.54);
                p.cubic_to(x + radius * 0.7, y - radius * 1.65, x + radius * 2.0, y - radius * 0.25, x, y + radius);
            }
            p.close();
            p.finish()
        }
        _ => None,
    }
}

/// Chars `a..b` of the text as `anim` shows them at `t`; one transform per glyph, about its center.
#[allow(clippy::too_many_arguments)]
fn wchars_anim(
    pix: &mut Pixmap,
    font: &Font,
    tl: &Timeline,
    (a, b): (usize, usize),
    x0: f32,
    ymid: f32,
    rgb: Rgb,
    alpha: f32,
    v: &View,
    anim: TextAnim,
    t: f64,
) {
    let base = FS * 0.35;
    let half = font.cw * 0.5;
    for k in a..b {
        let c = tl.text[k];
        if c == ' ' {
            continue;
        }
        let (dy, sc, op, g) = animate(anim, k, c, t - tl.times[k], t);
        if op <= 0.004 || sc <= 0.01 {
            continue;
        }
        if let Some(path) = font.glyph(g) {
            let (cx, cy) = (x0 + (k - a) as f32 * font.cw + half, ymid + dy);
            let ts = v.at(cx, cy).pre_translate(cx, cy).pre_scale(sc, sc).pre_translate(-half, base);
            pix.fill_path(path, &paint(rgb, alpha * op), FillRule::Winding, ts, None);
        }
    }
}

/// `current` lights up the line number like the editor does for the caret line.
/// `paint_as` draws every run in that color instead of its syntax color. Chars typed less than
/// `anim_ms` before `t` are drawn by the text animator.
#[allow(clippy::too_many_arguments)]
fn draw_line(
    pix: &mut Pixmap,
    font: &Font,
    tl: &Timeline,
    idx: usize,
    shown: usize,
    alpha: f32,
    current: bool,
    paint_as: Option<Rgb>,
    v: &View,
    (anim, t): (TextAnim, f64),
) {
    let y = idx as f32 * LH;
    let num: Vec<char> = format!("{:02}", idx + 1).chars().collect();
    let (nc, na) = if current { (UI_FG, alpha * 0.9) } else { (color::LINE_NO, alpha * 0.6) };
    wchars(pix, font, &num, 0.0, y + FS * 0.05, 0.42, nc, na, v);
    let gut = font.gut();
    for r in &tl.lines[idx].runs {
        let b = r.end.min(shown);
        if b <= r.a {
            break;
        }
        let (x, rgb) = (gut + r.col as f32 * font.cw, paint_as.unwrap_or(r.color));
        if t - tl.times[b - 1] < anim_ms(anim) {
            wchars_anim(pix, font, tl, (r.a, b), x, y, rgb, alpha, v, anim, t);
        } else {
            wchars(pix, font, &tl.text[r.a..b], x, y, 1.0, rgb, alpha, v);
        }
    }
}

/// Three-pass box blur (approximates a gaussian) of RGBA pixels limited to `area` = (x0, y0, x1, y1),
/// with clamped edges. `tmp` is scratch space.
fn box_blur(pix: &mut Pixmap, r: usize, area: (usize, usize, usize, usize), tmp: &mut Vec<u8>) {
    let w = pix.width() as usize;
    let (x0, y0, x1, y1) = area;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (rw, rh) = (x1 - x0, y1 - y0);
    let data = pix.data_mut();
    // sum / (2r + 1) as a multiply; exact for these small sums
    let div = (2 * r + 1) as u64;
    let inv = (1u64 << 32).div_ceil(div);
    let avg = |sum: u32| ((sum as u64 * inv) >> 32) as u8;
    let ri = r as isize;
    let mut sums = vec![0u32; rw * 4];
    for _ in 0..3 {
        // rows: a sliding window along each row
        for y in y0..y1 {
            let line = &mut data[(y * w + x0) * 4..(y * w + x1) * 4];
            tmp.clear();
            tmp.extend_from_slice(line);
            let at = |i: isize| i.clamp(0, rw as isize - 1) as usize * 4;
            let mut sum = [0u32; 4];
            for i in -ri..=ri {
                let k = at(i);
                for c in 0..4 {
                    sum[c] += tmp[k + c] as u32;
                }
            }
            for i in 0..rw {
                let (add, sub) = (at(i as isize + ri + 1), at(i as isize - ri));
                for c in 0..4 {
                    line[i * 4 + c] = avg(sum[c]);
                    sum[c] = sum[c] + tmp[add + c] as u32 - tmp[sub + c] as u32;
                }
            }
        }
        // columns: the same window sliding down, all columns at once
        tmp.clear();
        for y in y0..y1 {
            tmp.extend_from_slice(&data[(y * w + x0) * 4..(y * w + x1) * 4]);
        }
        let row = |j: isize| {
            let j = j.clamp(0, rh as isize - 1) as usize;
            &tmp[j * rw * 4..(j + 1) * rw * 4]
        };
        sums.fill(0);
        for j in -ri..=ri {
            for (s, &v) in sums.iter_mut().zip(row(j)) {
                *s += v as u32;
            }
        }
        for j in 0..rh {
            let y = y0 + j;
            for (d, &s) in data[(y * w + x0) * 4..(y * w + x1) * 4].iter_mut().zip(&sums) {
                *d = avg(s);
            }
            let (add, sub) = (row(j as isize + ri + 1), row(j as isize - ri));
            for ((s, &a), &b) in sums.iter_mut().zip(add).zip(sub) {
                *s = *s + a as u32 - b as u32;
            }
        }
    }
}

/// Premultiplied source-over of `src` onto `dst` shifted by (dx, dy), skipping transparent pixels.
fn blend_over(dst: &mut Pixmap, src: &Pixmap, dx: i32, dy: i32, opacity: f32) {
    let (w, h) = (dst.width() as i32, dst.height() as i32);
    let op = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    let s = src.data();
    let d = dst.data_mut();
    let (xa, xb) = (dx.max(0), (w + dx).min(w));
    for y in dy.max(0)..(h + dy).min(h) {
        let sy = y - dy;
        for x in xa..xb {
            let si = ((sy * w + x - dx) * 4) as usize;
            if s[si + 3] == 0 {
                continue;
            }
            let di = ((y * w + x) * 4) as usize;
            let sa = s[si + 3] as u32 * op / 255;
            let inv = 255 - sa;
            for c in 0..4 {
                let sc = s[si + c] as u32 * op / 255;
                d[di + c] = (sc + (d[di + c] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

pub(crate) fn radial(cx: f32, cy: f32, r: f32, stops: Vec<GradientStop>) -> Paint<'static> {
    let shader = RadialGradient::new(Point::from_xy(cx, cy), Point::from_xy(cx, cy), r, stops, SpreadMode::Pad, Transform::identity())
        .expect("valid gradient");
    Paint { shader, ..Default::default() }
}

/// Cheap repeatable pseudo-random numbers in 0..1 for layout jitter.
fn hash01(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    (x & 0xffff) as f32 / 65535.0
}

/// Owns the pixel buffers for one frame. `scale` 1.0 = 1080x1920 output, 0.5 = preview.
pub struct Surface {
    s: f32,
    /// Premultiplied RGBA.
    pub frame: Pixmap,
    scene: Pixmap,
    /// Quarter resolution: the current-line glow, then reused for bloom and light leaks.
    glow: Pixmap,
    backdrop: Pixmap,
    backdrop_mark: Option<String>,
    cards: Option<(String, Pixmap, Pixmap)>,
    /// No backdrop or vignette; for overlays with alpha.
    transparent: bool,
    /// (pixel, edge darkness 0..65535) for every pixel the vignette touches.
    vignette: Vec<(u32, u16)>,
    /// Brightness kept per darkness level for `vig_amt`.
    vig_lut: Vec<u8>,
    vig_amt: f32,
    // scratch for the post effects
    row: Vec<u8>,
    shift: Vec<usize>,
    acc: Vec<u32>,
    rows: Rows,
    noise: Vec<i8>,
    /// Glass refraction: (dx, dy, highlight) per grid node, and one row of them blended vertically.
    grid: Vec<[f32; 3]>,
    grid_row: Vec<[f32; 3]>,
}

impl Surface {
    pub fn new(s: f32) -> Surface {
        Surface::build(s, false)
    }

    /// A surface with a clear background, for exporting with alpha.
    pub fn new_transparent(s: f32) -> Surface {
        Surface::build(s, true)
    }

    fn build(s: f32, transparent: bool) -> Surface {
        let (fw, fh) = ((W * s).round() as u32, (H * s).round() as u32);
        Surface {
            s,
            frame: Pixmap::new(fw, fh).unwrap(),
            scene: Pixmap::new(fw, fh).unwrap(),
            glow: Pixmap::new(fw.div_ceil(4), fh.div_ceil(4)).unwrap(),
            backdrop: Pixmap::new(fw, fh).unwrap(),
            backdrop_mark: None,
            cards: None,
            transparent,
            vignette: if transparent { Vec::new() } else { vignette(fw, fh, s) },
            vig_lut: vec![255; 65536],
            vig_amt: f32::NAN,
            row: Vec::new(),
            shift: Vec::new(),
            acc: Vec::new(),
            rows: Rows::default(),
            noise: noise_tile(),
            grid: Vec::new(),
            grid_row: Vec::new(),
        }
    }

    pub fn draw(&mut self, font: &Font, scene: &Scene, p: &FrameParams) {
        let (tl, look, fx) = (scene.tl, scene.look, scene.fx);
        let s = self.s;
        let cw = font.cw;
        let gut = font.gut();
        let c = p.cam;
        let view = View::new(c, s);
        let has_line = p.cur_line < tl.lines.len();

        self.scene.fill(Color::TRANSPARENT);

        // caret-line highlight and indent guides, like the editor
        if has_line && c.fin < 0.99 {
            let y = p.cur_line as f32 * LH;
            let wide = (tl.max_cols as f32 + 30.0) * cw;
            wfill(&mut self.scene, gut - cw * 0.5, y - LH * 0.42, wide, LH * 0.84, (255, 255, 255), 0.045 * (1.0 - c.fin), &view);
        }
        for i in 0..=p.cur_line.min(tl.lines.len().saturating_sub(1)) {
            let ln = &tl.lines[i];
            let typed = if i == p.cur_line { p.shown.saturating_sub(ln.start).min(ln.len) } else { ln.len };
            let indent = tl.text[ln.start..ln.start + typed].iter().take_while(|&&ch| ch == ' ').count();
            let a = line_alpha(i, p.cur_line, c.fin) * 0.16;
            for k in 0..indent / INDENT {
                wfill(&mut self.scene, gut + (k * INDENT) as f32 * cw + 3.0, i as f32 * LH - LH * 0.5, 2.5, LH, (255, 255, 255), a, &view);
            }
        }

        // the transition into the current line: (kind, eased progress, a bump that is 0 at both ends)
        let trans = scene.transition(p.t, p.cur_line).map(|(kind, u)| (kind, u * u * (3.0 - 2.0 * u), (std::f32::consts::PI * u).sin()));
        let about = |k: f32| Transform::from_translate(gut, p.caret_y).pre_scale(k, k).pre_translate(-gut, -p.caret_y);
        let (old_view, new_view, new_alpha) = match trans {
            Some((LineTransition::Slide, e, bump)) => (
                view.with_pre(Transform::from_translate(0.0, -LH * 0.5 * bump)),
                view.with_pre(Transform::from_translate(0.0, LH * 0.6 * (1.0 - e))),
                e,
            ),
            Some((LineTransition::Zoom, e, bump)) => {
                (view.with_pre(about(1.0 - 0.12 * bump)), view.with_pre(about(1.0 + 0.6 * (1.0 - e))), e)
            }
            Some((_, e, _)) => (view, view, e),
            None => (view, view, 1.0),
        };
        let old_alpha = |i: usize| match trans {
            // dim the earlier lines gradually instead of in one step
            Some((LineTransition::Fade, e, _)) => {
                let before = line_alpha(i, p.cur_line - 1, c.fin);
                before + (line_alpha(i, p.cur_line, c.fin) - before) * e
            }
            _ => line_alpha(i, p.cur_line, c.fin),
        };
        for i in 0..p.cur_line {
            draw_line(&mut self.scene, font, tl, i, p.shown, old_alpha(i), false, scene.line_color(i), &old_view, (scene.anim_of(i), p.t));
        }

        if let Some((line, env)) = p.echo {
            for n in (1..=5).rev() {
                let n = n as f32;
                let pre = Transform::from_translate(-n * cw * 0.35 * env, -n * LH * 0.45 * env).pre_concat(Transform::from_row(
                    1.0,
                    0.0,
                    -0.14 * env,
                    1.0,
                    0.0,
                    0.0,
                ));
                let a = (1.0 - n / 6.0) * 0.4 * env;
                draw_line(
                    &mut self.scene,
                    font,
                    tl,
                    line,
                    p.shown,
                    a,
                    false,
                    scene.line_color(line),
                    &view.with_pre(pre),
                    (scene.anim_of(line), p.t),
                );
            }
        }

        if let Some((LineTransition::Blur, _, bump)) = trans {
            let r = (12.0 * s * bump).round() as usize;
            if r >= 1 {
                let (w, h) = (self.scene.width() as usize, self.scene.height() as usize);
                box_blur(&mut self.scene, r, (0, 0, w, h), &mut self.row);
            }
        }

        let caret = (p.caret_x + 4.0, p.caret_y - FS * 0.55, cw * 0.55, FS * 1.1);
        let cur_color = scene.line_color(p.cur_line);
        let cur_anim = (scene.anim_of(p.cur_line), p.t);

        // soft glow under the current line and cursor, blurred at quarter resolution
        let glow = fx.glow + p.pulse;
        if glow > 0.004 {
            self.glow.fill(Color::TRANSPARENT);
            let gview = view.scaled(0.25);
            if has_line {
                draw_line(&mut self.glow, font, tl, p.cur_line, p.shown, new_alpha, false, cur_color, &new_view.scaled(0.25), cur_anim);
            }
            if p.caret_visible {
                wfill(&mut self.glow, caret.0, caret.1, caret.2, caret.3, color::CARET, 1.0, &gview);
            }
            if let Some(area) = self.glow_area(font, tl, p, &view) {
                let r = (2.0 * s).round().max(1.0) as usize;
                let (gw, gh) = (self.glow.width() as usize, self.glow.height() as usize);
                let q = |v: f32, max: usize| ((v / 4.0) as usize).min(max);
                box_blur(
                    &mut self.glow,
                    r,
                    (q(area.left(), gw), q(area.top(), gh), q(area.right() + 4.0, gw), q(area.bottom() + 4.0, gh)),
                    &mut self.row,
                );
                // more than full strength stacks another layer
                let mut left = glow;
                while left > 0.004 {
                    let op = left.min(1.0);
                    let gp = Paint {
                        shader: Pattern::new(
                            self.glow.as_ref(),
                            SpreadMode::Pad,
                            tiny_skia::FilterQuality::Bilinear,
                            op,
                            Transform::from_scale(4.0, 4.0),
                        ),
                        ..Paint::default()
                    };
                    self.scene.fill_rect(area, &gp, Transform::identity(), None);
                    left -= op;
                }
            }
        }

        if has_line {
            draw_line(&mut self.scene, font, tl, p.cur_line, p.shown, new_alpha, c.fin < 0.5, cur_color, &new_view, cur_anim);
        }

        if look.errors {
            for d in tl.diags.iter().take_while(|d| p.t >= d.t) {
                let a = ((p.t - d.t) / 150.0).min(1.0) as f32 * line_alpha(d.line, p.cur_line, c.fin);
                let (x0, x1) = (gut + tl.col_of[d.a] as f32 * cw, gut + tl.col_of[d.end] as f32 * cw);
                wstroke_path(&mut self.scene, squiggle(x0, x1, d.line as f32 * LH + FS * 0.64), ERR, a, 3.5, &view);
            }
        }

        if p.caret_visible {
            wfill(&mut self.scene, caret.0, caret.1, caret.2, caret.3, color::CARET, 1.0, &view);
        }

        if look.suggest
            && c.fin < 0.5
            && let Some(sg) = tl.suggests.iter().find(|sg| p.shown > sg.a && p.shown < sg.end)
        {
            self.suggest_popup(font, tl, p, sg.a, &sg.items, &view);
        }
        if look.errors
            && c.fin < 0.5
            && let Some(d) = tl.diags.iter().rev().find(|d| p.t >= d.t && p.t < d.t + TIP_MS)
        {
            let age = p.t - d.t;
            let a = (age / 120.0).min((TIP_MS - age) / 220.0).clamp(0.0, 1.0) as f32;
            self.hover_tip(font, tl, d, a, &view);
        }

        // compose the frame
        if self.transparent {
            self.frame.fill(Color::TRANSPARENT);
        } else {
            if self.backdrop_mark.as_deref() != Some(look.watermark.as_str()) {
                self.build_backdrop(font, &look.watermark);
            }
            self.frame.data_mut().copy_from_slice(self.backdrop.data());
        }
        self.polaroids(p, scene);

        let moving = (p.vx * p.vx + p.vy * p.vy).sqrt() > 5.0;
        if moving {
            for i in (1..=4).rev() {
                let i = i as f32;
                let (dx, dy) = ((p.vx * i * 0.3 * s).round() as i32, (p.vy * i * 0.3 * s).round() as i32);
                blend_over(&mut self.frame, &self.scene, dx, dy, 0.1);
            }
        }
        blend_over(&mut self.frame, &self.scene, 0, 0, if moving { 0.9 } else { 1.0 });

        if !self.transparent && fx.vignette > 0.002 {
            self.apply_vignette(fx.vignette);
        }

        if look.frame {
            self.editor_frame(font, scene, p, cam_transform(&c));
        }
        self.post(scene, p);
        self.title_cards(font, tl, p, look);
        self.layers(font, scene, p.t);

        if p.fade < 1.0 {
            let k = (p.fade.clamp(0.0, 1.0) * 256.0) as u16;
            // a transparent frame fades out its alpha too
            let n = if self.transparent { 4 } else { 3 };
            for px in self.frame.data_mut().as_chunks_mut::<4>().0 {
                for c in &mut px[..n] {
                    *c = ((*c as u16 * k) >> 8) as u8;
                }
            }
        }
    }

    fn layers(&mut self, font: &Font, scene: &Scene, t: f64) {
        let video_start = scene.photo_clips.map_or(0.0, |(_, start)| start);
        let second = (t - video_start) / 1000.0;
        for layer in scene.layers {
            let Some(pose) = layer.pose(second) else { continue };
            let [r, g, b] = layer.color;
            let alpha = pose.opacity;
            let (x, y, width) = (pose.x * W, pose.y * H, pose.size * W);
            let ts = Transform::from_scale(self.s, self.s).pre_concat(Transform::from_rotate_at(pose.rotation, x, y));
            match &layer.content {
                Content::Text(text) => {
                    let size = text_scale(font, text, width);
                    let top = y - (text.lines().count().saturating_sub(1)) as f32 * FS * size * 0.55;
                    for (row, line) in text.lines().enumerate() {
                        let chars: Vec<_> = line.chars().collect();
                        let left = x - chars.len() as f32 * font.cw * size * 0.5;
                        draw_chars(&mut self.frame, font, &chars, left, top + row as f32 * FS * size * 1.1, size, (r, g, b), alpha, ts);
                    }
                }
                Content::Photo(index) => {
                    let Some(photo) = scene.media.photo_indices.iter().position(|i| i == index).and_then(|i| scene.media.photos.get(i))
                    else {
                        continue;
                    };
                    let scale = width / photo.width() as f32;
                    let height = photo.height() as f32 * scale;
                    let pp = PixmapPaint { opacity: alpha, quality: tiny_skia::FilterQuality::Bilinear, ..PixmapPaint::default() };
                    let transform = ts.pre_translate(x - width * 0.5, y - height * 0.5).pre_scale(scale, scale);
                    self.frame.draw_pixmap(0, 0, photo.as_ref(), &pp, transform, None);
                }
                shape => {
                    let Some(path) = layer_shape(shape, x, y, width * 0.5) else { continue };
                    self.frame.fill_path(&path, &paint((r, g, b), alpha), FillRule::Winding, ts, None);
                }
            }
        }
    }

    fn apply_vignette(&mut self, amount: f32) {
        if amount != self.vig_amt {
            for (d, keep) in self.vig_lut.iter_mut().enumerate() {
                *keep = ((1.0 - d as f32 / 65535.0 * amount).max(0.0) * 255.0).round() as u8;
            }
            self.vig_amt = amount;
        }
        let data = self.frame.data_mut();
        for &(i, d) in &self.vignette {
            let keep = self.vig_lut[d as usize] as u16;
            for c in &mut data[i as usize * 4..i as usize * 4 + 3] {
                *c = ((*c as u16 * keep) / 255) as u8;
            }
        }
    }

    /// Whole-frame effects, deterministic for a given `p.t` so preview and export match.
    fn post(&mut self, scene: &Scene, p: &FrameParams) {
        let fx = scene.fx;
        if fx.glass > 0.005 {
            self.glass(fx.glass, p.t);
        }
        if fx.datamosh > 0.005 {
            self.datamosh(fx.datamosh, p.t, (p.vx, p.vy));
        }
        let bloom = fx.bloom + p.pulse * 0.6;
        let glow = bloom > 0.005 || fx.light_leak > 0.005;
        if glow {
            self.glow_layer(bloom, fx.light_leak, p.t);
        }
        self.finish(fx, glow, (p.t.max(0.0) * 60.0 / 1000.0) as u32);
        if fx.vhs > 0.005 {
            self.vhs(fx.vhs, p.t);
        }

        // glitch: rare random bursts from the base amount, plus line-start hits
        let mut g = 0.0f32;
        let slot = (p.t.max(0.0) / 90.0) as usize;
        if fx.glitch > 0.005 && hash01(slot, 21) < fx.glitch * 0.35 {
            g = fx.glitch * (0.5 + hash01(slot, 22));
        }
        if let Some(age) = scene.hit_age(p.t, Hit::Glitch) {
            g = g.max(decay(age) * (0.8 + fx.glitch).min(1.0));
        }
        if g > 0.01 {
            self.glitch(g.min(1.0), (p.t.max(0.0) / 40.0) as usize);
        }

        if let Some(age) = scene.hit_age(p.t, Hit::Flash) {
            let k = (0.6 * decay(age) * 256.0) as u32;
            if k > 0 {
                for px in self.frame.data_mut().as_chunks_mut::<4>().0 {
                    let a = px[3] as u32;
                    for c in &mut px[..3] {
                        *c = (*c as u32 + (((a - (*c as u32).min(a)) * k) >> 8)) as u8;
                    }
                }
            }
        }

        // the pulse brightens on the beat (it zooms in the stepper)
        let e = scene.rhythm(p.t);
        if e > 0.01 {
            let (gain, lift) = ((e * 0.5 * 256.0) as u32, (e * 14.0) as u32);
            let bright = |v: u32, a: u32| (v + ((v * gain) >> 8) + lift * a / 255).min(a) as u8;
            let opaque: [u8; 256] = std::array::from_fn(|v| bright(v as u32, 255));
            for px in self.frame.data_mut().as_chunks_mut::<4>().0 {
                let a = px[3] as u32;
                for c in &mut px[..3] {
                    *c = if a == 255 { opaque[*c as usize] } else { bright(*c as u32, a) };
                }
            }
        }
    }

    /// Refraction through rippled glass. A smooth height field (three drifting wave trains plus rings
    /// spreading from above the centre) is evaluated on a coarse grid; its slope moves where each pixel
    /// is read from, red a little further than blue, and lights the slopes facing the top left.
    fn glass(&mut self, amount: f32, t: f64) {
        // (direction, radians per px, radians per second, height)
        const WAVES: [((f32, f32), f32, f32, f32); 3] =
            [((0.8, 0.6), 0.011, 0.9, 1.0), ((-0.5, 0.866), 0.017, -1.3, 0.6), ((0.1, -0.995), 0.007, 0.5, 0.8)];
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        let s = self.s;
        let tf = (t.max(0.0) / 1000.0) as f32;
        let cell = ((12.0 * s).round() as usize).max(2);
        let (gw, gh) = (w / cell + 2, h / cell + 2);
        // slope to displacement in output pixels
        let push = 1100.0 * amount * s;
        self.grid.clear();
        for j in 0..gh {
            for i in 0..gw {
                let (x, y) = ((i * cell) as f32 / s, (j * cell) as f32 / s);
                let (mut gx, mut gy) = (0.0f32, 0.0f32);
                for ((dx, dy), f, speed, a) in WAVES {
                    let c = a * f * ((dx * x + dy * y) * f + tf * speed).cos();
                    gx += c * dx;
                    gy += c * dy;
                }
                let (rx, ry) = (x - W * 0.5, y - H * 0.38);
                let r = rx.hypot(ry).max(1.0);
                let c = 0.9 * 0.02 * (r * 0.02 - tf * 2.0).cos();
                gx += c * rx / r;
                gy += c * ry / r;
                let lit = ((-0.6 * gx - 0.8 * gy) / 0.03).clamp(0.0, 1.0);
                self.grid.push([gx * push, gy * push, lit * lit * 70.0 * amount]);
            }
        }
        // the scene layer is not needed once composed, so its buffer holds the unrefracted frame
        let src = self.scene.data_mut();
        src.copy_from_slice(self.frame.data());
        let src = src.as_chunks::<4>().0;
        let frame = self.frame.data_mut().as_chunks_mut::<4>().0;
        let row = &mut self.grid_row;
        row.resize(gw, [0.0; 3]);
        let cf = cell as f32;
        let (xmax, ymax) = (w as i32 - 1, h as i32 - 1);
        for y in 0..h {
            let (j, fy) = (y / cell, (y % cell) as f32 / cf);
            for (i, v) in row.iter_mut().enumerate() {
                let (a, b) = (self.grid[j * gw + i], self.grid[(j + 1) * gw + i]);
                *v = [a[0] + (b[0] - a[0]) * fy, a[1] + (b[1] - a[1]) * fy, a[2] + (b[2] - a[2]) * fy];
            }
            let line = &mut frame[y * w..(y + 1) * w];
            for (i, pair) in row.windows(2).enumerate() {
                // stepped across the cell in 16.16 fixed point
                let fix = |v: f32| (v * 65536.0) as i32;
                let (a, b) = (pair[0], pair[1]);
                let step = [fix((b[0] - a[0]) / cf), fix((b[1] - a[1]) / cf), fix((b[2] - a[2]) / cf)];
                let mut v = [fix(a[0]), fix(a[1]), fix(a[2])];
                let x0 = i * cell;
                for (k, px) in line[x0..(x0 + cell).min(w)].iter_mut().enumerate() {
                    let x = x0 + k;
                    let o = (y as i32 + ((v[1] + 32768) >> 16)).clamp(0, ymax) as usize * w;
                    let at = |d: i32| &src[o + (x as i32 + ((d + 32768) >> 16)).clamp(0, xmax) as usize];
                    let g = at(v[0]);
                    let alpha = g[3] as i32;
                    let lit = ((v[2] >> 8) * alpha) >> 16;
                    // red bends a little more than green, blue a little less
                    px[0] = (at(v[0] + (v[0] >> 3))[0] as i32 + lit).min(alpha) as u8;
                    px[1] = (g[1] as i32 + lit).min(alpha) as u8;
                    px[2] = (at(v[0] - (v[0] >> 3))[2] as i32 + lit).min(alpha) as u8;
                    px[3] = alpha as u8;
                    for c in 0..3 {
                        v[c] += step[c];
                    }
                }
            }
        }
    }

    /// Datamosh. A real one keeps moving old pixels with the motion vectors of later frames, but frames are
    /// drawn out of order on many threads, so there is no previous frame to reuse (and rendering one at
    /// t - 1/60 for every frame would halve the export speed). Instead each group of pictures (`GOP_MS`)
    /// picks blocks and motion vectors from hashes of its index, adds the camera's own velocity, and drags
    /// those blocks along the vector, smearing further as the group ages until the next clean frame.
    /// It depends only on t and the camera, so preview and export match.
    fn datamosh(&mut self, amount: f32, t: f64, vel: (f32, f32)) {
        const GOP_MS: f64 = 700.0;
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        let s = self.s;
        let t = t.max(0.0);
        let gop = (t / GOP_MS) as usize;
        let grow = ((t % GOP_MS) / GOP_MS).sqrt() as f32;
        let bs = ((16.0 * s).round() as usize).max(4);
        let (bw, bh) = (w.div_ceil(bs), h.div_ceil(bs));
        let cover = amount * (0.2 + 0.4 * grow);
        let reach = 110.0 * amount * s * (0.2 + 0.8 * grow);
        let src = self.scene.data_mut();
        src.copy_from_slice(self.frame.data());
        let frame = self.frame.data_mut();
        let (xmax, ymax) = (w as isize - 1, h as isize - 1);
        let at = |x: usize, y: usize, (dx, dy): (isize, isize)| {
            ((y as isize - dy).clamp(0, ymax) as usize * w + (x as isize - dx).clamp(0, xmax) as usize) * 4
        };
        for by in 0..bh {
            for bx in 0..bw {
                if hash01(gop.wrapping_mul(104_729) ^ (by * bw + bx), 81) >= cover {
                    continue;
                }
                // blocks in the same 4x4 region share a motion vector, like a codec's
                let region = gop.wrapping_mul(7919) ^ ((by / 4) * 1000 + bx / 4);
                let mx = (hash01(region, 82) - 0.5) * 2.0 * reach - vel.0 * 3.0 * s * amount;
                let my = (hash01(region, 83) - 0.5) * 1.2 * reach - vel.1 * 3.0 * s * amount;
                // most regions smear (bright pixels drag into trails), the rest just slide
                let smear = hash01(region, 84) < 0.6;
                let taps = [1.0, 0.75, 0.5, 0.25].map(|k: f32| ((mx * k).round() as isize, (my * k).round() as isize));
                for y in by * bs..((by + 1) * bs).min(h) {
                    for x in bx * bs..((bx + 1) * bs).min(w) {
                        let o = (y * w + x) * 4;
                        if smear {
                            for d in taps {
                                let q = at(x, y, d);
                                for c in 0..4 {
                                    frame[o + c] = frame[o + c].max(src[q + c]);
                                }
                            }
                        } else {
                            let q = at(x, y, taps[0]);
                            frame[o..o + 4].copy_from_slice(&src[q..q + 4]);
                        }
                    }
                }
            }
        }
    }

    /// Worn VHS tape: rows wobble sideways, colour bleeds to the right and washes out, a noisy tracking
    /// band rolls down the picture and the bottom rows tear like a head switch.
    fn vhs(&mut self, amount: f32, t: f64) {
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        let s = self.s;
        let t = t.max(0.0);
        let tf = (t / 1000.0) as f32;
        let frame_no = (t * 60.0 / 1000.0) as usize;
        // smoothing along the row, in 1/256: chroma smears much further than luma
        let ky = (256.0 / (1.0 + 1.2 * amount * s)) as i32;
        let kc = (256.0 / (1.0 + 22.0 * amount * s)) as i32;
        let sat = (256.0 * (1.0 - 0.35 * amount)) as i32;
        let band_h = h as f32 * (0.02 + 0.025 * amount);
        let band_y = (tf * 0.11 + 0.3).fract() * (h as f32 + 2.0 * band_h) - band_h;
        let head = ((h as f32 * 0.02) as usize).max(1);
        let data = self.frame.data_mut();
        let row = &mut self.row;
        for y in 0..h {
            let yf = y as f32;
            // slow bends down the picture, a faster ripple and a little jitter per row
            let mut dx = amount
                * s
                * (2.5 * (yf / h as f32 * 9.0 + tf * 1.3).sin()
                    + 1.5 * (yf * 0.045 / s + tf * 17.0).sin()
                    + 1.6 * (hash01(y ^ frame_no.wrapping_mul(31), 72) - 0.5));
            let d = ((yf - band_y) / band_h).abs();
            let band = if d < 1.0 { 1.0 - d * d } else { 0.0 };
            if band > 0.0 {
                dx += band * amount * s * (hash01(y ^ frame_no.wrapping_mul(7919), 71) - 0.3) * 22.0;
            }
            if y + head >= h {
                let k = (y + head - h) as f32 / head as f32;
                dx += k * k * 40.0 * s * amount;
            }
            let dx = dx.round() as isize;
            let line = &mut data[y * w * 4..(y + 1) * w * 4];
            row.clear();
            row.extend_from_slice(line);
            let specks = (band * 0.05 * amount * 65535.0) as u32;
            // running luma and chroma, x256
            let (mut ly, mut lcb, mut lcr) = (0i32, 0i32, 0i32);
            let src = row.as_chunks::<4>().0;
            for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let s = src[(x as isize - dx).clamp(0, w as isize - 1) as usize];
                let (r, g, b, a) = (s[0] as i32, s[1] as i32, s[2] as i32, s[3] as i32);
                let l = (r * 54 + g * 183 + b * 19) >> 8;
                let (cb, cr) = ((b - l) << 8, (r - l) << 8);
                if x == 0 {
                    (ly, lcb, lcr) = (l << 8, cb, cr);
                }
                ly += (((l << 8) - ly) * ky) >> 8;
                lcb += ((cb - lcb) * kc) >> 8;
                lcr += ((cr - lcr) * kc) >> 8;
                let mut l2 = ly >> 8;
                if specks > 0 && (hash01(x + y * w, frame_no as u32) * 65535.0) as u32 > 65535 - specks {
                    l2 += 150;
                }
                let (cb2, cr2) = (((lcb >> 8) * sat) >> 8, ((lcr >> 8) * sat) >> 8);
                px[0] = (l2 + cr2).clamp(0, a) as u8;
                px[1] = (l2 - (((54 * cr2 + 19 * cb2) * 358) >> 16)).clamp(0, a) as u8;
                px[2] = (l2 + cb2).clamp(0, a) as u8;
                px[3] = a as u8;
            }
        }
    }

    /// Fills the quarter-resolution buffer with blurred bright parts (bloom) and warm light leaks.
    fn glow_layer(&mut self, bloom: f32, leak: f32, t: f64) {
        let (fw, fh) = (self.frame.width() as usize, self.frame.height() as usize);
        let (qw, qh) = (self.glow.width() as usize, self.glow.height() as usize);
        let s = self.s;
        self.glow.fill(Color::TRANSPARENT);
        if bloom > 0.005 {
            // bright pass: weight each pixel by how bright its strongest channel is, average 4x4 blocks
            let mut bright = [0u32; 256];
            for (m, w) in bright.iter_mut().enumerate() {
                *w = (((m as f32 - 60.0) / 170.0).clamp(0.0, 1.0) * 255.0) as u32;
            }
            let gain = (bloom * 2.6 * (1u64 << 20) as f32 / (255.0 * 16.0)) as u64;
            let src = self.frame.data();
            let q = self.glow.data_mut();
            let acc = &mut self.acc;
            acc.resize(qw * 3, 0);
            for qy in 0..qh {
                acc.fill(0);
                for y in qy * 4..(qy * 4 + 4).min(fh) {
                    for (x, px) in src[y * fw * 4..(y + 1) * fw * 4].as_chunks::<4>().0.iter().enumerate() {
                        let w = bright[px[0].max(px[1]).max(px[2]) as usize];
                        if w == 0 {
                            continue;
                        }
                        let a = &mut acc[(x / 4) * 3..(x / 4) * 3 + 3];
                        a[0] += px[0] as u32 * w;
                        a[1] += px[1] as u32 * w;
                        a[2] += px[2] as u32 * w;
                    }
                }
                for qx in 0..qw {
                    let o = (qy * qw + qx) * 4;
                    for c in 0..3 {
                        q[o + c] = ((acc[qx * 3 + c] as u64 * gain) >> 20).min(255) as u8;
                    }
                }
            }
            box_blur(&mut self.glow, (6.0 * s).round().max(1.0) as usize, (0, 0, qw, qh), &mut self.row);
        }
        if leak > 0.005 {
            let tf = (t / 1000.0) as f32;
            // (x, y, radius) as fractions of the frame width, color, phase
            const LEAKS: [(f32, f32, f32, [f32; 3], f32); 3] = [
                (0.95, 0.12, 0.42, [255.0, 120.0, 40.0], 0.0),
                (0.05, 0.82, 0.38, [255.0, 70.0, 130.0], 2.1),
                (0.15, 0.30, 0.26, [255.0, 140.0, 110.0], 4.2),
            ];
            let q = self.glow.data_mut();
            let k = W * s / 4.0;
            for (bx, by, rf, col, ph) in LEAKS {
                let cx = (bx + 0.16 * (tf * 0.21 + ph).sin()) * k;
                let cy = (by * H / W + 0.12 * (tf * 0.17 + ph * 1.3).cos()) * k;
                let r = rf * H / W * k;
                let amt = leak * 0.7 * (0.75 + 0.25 * (tf * 0.5 + ph).sin());
                let (y0, y1) = ((cy - r).max(0.0) as usize, ((cy + r).ceil().max(0.0) as usize).min(qh));
                let (x0, x1) = ((cx - r).max(0.0) as usize, ((cx + r).ceil().max(0.0) as usize).min(qw));
                for y in y0..y1 {
                    for x in x0..x1 {
                        let d2 = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)) / (r * r);
                        if d2 >= 1.0 {
                            continue;
                        }
                        let f = (1.0 - d2) * (1.0 - d2) * amt;
                        let o = (y * qw + x) * 4;
                        for c in 0..3 {
                            q[o + c] = q[o + c].saturating_add((col[c] * f) as u8);
                        }
                    }
                }
            }
        }
    }

    /// Chromatic aberration and the glow layer (screened on, upsampled bilinearly), then color
    /// grade, scanlines and film grain. Each pass is compiled per combination of effects in use.
    fn finish(&mut self, fx: &Effects, glow: bool, frame_no: u32) {
        let w = self.frame.width() as usize;
        let max_shift = 6.0 * fx.chroma * self.s;
        let chroma = fx.chroma > 0.005 && max_shift >= 0.5;
        if chroma {
            // red from the right and blue from the left, more toward the sides
            let cx = w as f32 / 2.0;
            self.shift.clear();
            self.shift.extend((0..w).map(|x| (max_shift * (0.35 + 0.65 * (x as f32 + 0.5 - cx).abs() / cx)).round() as usize));
        }
        let sp = Spatial { glow: &self.glow, shift: &self.shift, clamp: self.transparent };
        let rows = &mut self.rows;
        let frame = self.frame.data_mut();
        match (chroma, glow) {
            (true, true) => spatial::<true, true>(frame, w, &sp, rows),
            (true, false) => spatial::<true, false>(frame, w, &sp, rows),
            (false, true) => spatial::<false, true>(frame, w, &sp, rows),
            (false, false) => {}
        }

        let grade = (fx.contrast - 1.0).abs() > 0.005 || (fx.saturation - 1.0).abs() > 0.005 || fx.warmth.abs() > 0.005;
        let desat = (fx.saturation - 1.0).abs() > 0.005;
        let scan = fx.scanlines > 0.005;
        let grain = fx.grain > 0.005;
        if !(grade || scan || grain) {
            return;
        }
        // contrast around mid gray, then warmth (+red -blue, more in the brights), then scanline
        // darkening, as per-channel curves; one set for normal rows and one for dark rows
        let dark = 1.0 - fx.scanlines.clamp(0.0, 1.0) * 0.5;
        let mut curve = [[[0u8; 256]; 3]; 2];
        for (set, k) in curve.iter_mut().zip([1.0, if scan { dark } else { 1.0 }]) {
            for (c, cv) in set.iter_mut().enumerate() {
                let tint = fx.warmth * [1.0, 0.2, -1.0][c];
                for (v, o) in cv.iter_mut().enumerate() {
                    let x = if grade { (v as f32 - 127.5) * fx.contrast + 127.5 } else { v as f32 };
                    let x = if grade { x + tint * (14.0 + 0.12 * x.max(0.0)) } else { x };
                    *o = (x.clamp(0.0, 255.0) * k).round() as u8;
                }
            }
        }
        // grain: a fixed noise tile, shifted to a random spot each frame
        let (ox, oy) = ((hash01(frame_no as usize, 41) * 256.0) as usize, (hash01(frame_no as usize, 42) * 256.0) as usize);
        let tone = Tone {
            curve: &curve,
            sat: (fx.saturation * 256.0).round() as i32,
            band: (3.0 * self.s).round().max(1.0) as usize,
            amp: (fx.grain * 40.0).round() as i32,
            noise: &self.noise,
            off: (ox, oy),
        };
        // with saturation, the whole grade is one color matrix per row set when it fits 16-bit math
        if let Some(mat) = desat.then(|| grade_matrix(fx, dark)).flatten() {
            match grain {
                true => tone_matrix::<true>(frame, w, &tone, &mat),
                false => tone_matrix::<false>(frame, w, &tone, &mat),
            }
            return;
        }
        let lut = grade || scan;
        match (lut, desat, grain) {
            (true, true, true) => tone_pass::<true, true, true>(frame, w, &tone),
            (true, true, false) => tone_pass::<true, true, false>(frame, w, &tone),
            (true, false, true) => tone_pass::<true, false, true>(frame, w, &tone),
            (true, false, false) => tone_pass::<true, false, false>(frame, w, &tone),
            (false, _, true) => tone_pass::<false, false, true>(frame, w, &tone),
            (false, _, false) => {}
        }
    }

    /// Horizontal slices torn sideways with split color channels, like a bad tape.
    fn glitch(&mut self, amount: f32, seed: usize) {
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        let s = self.s;
        let data = self.frame.data_mut();
        let row = &mut self.row;
        for j in 0..2 + (amount * 6.0) as usize {
            let k = seed * 16 + j;
            let y0 = (hash01(k, 31) * h as f32) as usize;
            let bh = ((4.0 + hash01(k, 32) * 90.0 * amount) * s).max(1.0) as usize;
            let dx = ((hash01(k, 33) - 0.5) * 220.0 * amount * s).round() as isize;
            let split = ((3.0 + 12.0 * amount) * s).round() as isize;
            for y in y0..(y0 + bh).min(h) {
                let line = &mut data[y * w * 4..(y + 1) * w * 4];
                row.clear();
                row.extend_from_slice(line);
                let get = |x: isize, c: usize| row[x.clamp(0, w as isize - 1) as usize * 4 + c];
                for x in 0..w {
                    let sx = x as isize - dx;
                    let a = get(sx, 3);
                    line[x * 4] = get(sx + split, 0).min(a);
                    line[x * 4 + 1] = get(sx, 1).min(a);
                    line[x * 4 + 2] = get(sx - split, 2).min(a);
                    line[x * 4 + 3] = a;
                }
            }
        }
    }

    /// Memory photos as tilted polaroid prints behind the code, one at a time across the song.
    fn polaroids(&mut self, p: &FrameParams, scene: &Scene<'_>) {
        let (tl, look, media) = (scene.tl, scene.look, scene.media);
        let n = media.photos.len();
        if n == 0 || look.photo_strength <= 0.0 {
            return;
        }
        for (i, photo) in media.photos.iter().enumerate() {
            let index = media.photo_indices.get(i).copied().unwrap_or(i);
            let manual = scene
                .photo_clips
                .and_then(|(clips, origin)| clips.get(&index).map(|c| (origin + c.start_s * 1000.0, origin + c.end_s * 1000.0)));
            let (a0, a1) = manual.unwrap_or_else(|| crate::project::photo_slot(tl, i, n));
            let fade = if manual.is_some() { ((a1 - a0) * 0.2).min(900.0) } else { 900.0 };
            let (visible_from, visible_to) = if manual.is_some() { (a0, a1) } else { (a0 - fade, a1 + fade) };
            if !(visible_from..visible_to).contains(&p.t) {
                continue;
            }
            let alpha = ((p.t - visible_from) / fade).min((visible_to - p.t) / fade).clamp(0.0, 1.0) as f32;
            let prog = ((p.t - a0) / (a1 - a0)).clamp(0.0, 1.0) as f32;
            let (pw, ph) = (photo.width() as f32, photo.height() as f32);
            let fit = 540.0 / pw.max(ph);
            let (iw, ih) = (pw * fit, ph * fit);
            let (side, top, bottom) = (26.0, 26.0, 104.0);
            let (fw, fh) = (iw + side * 2.0, ih + top + bottom);
            let cx = W * (0.5 + (hash01(i, 1) - 0.5) * 0.22) + (hash01(i, 2) - 0.5) * 140.0 * prog;
            let cy = H * (0.71 + (hash01(i, 3) - 0.5) * 0.08) + (hash01(i, 4) - 0.5) * 90.0 * prog;
            let angle = (hash01(i, 5) - 0.5) * 16.0 + (hash01(i, 6) - 0.5) * 4.0 * prog;
            let grow = 1.0 + 0.07 * prog;
            let ts = Transform::from_scale(self.s, self.s)
                .pre_translate(cx, cy)
                .pre_rotate(angle)
                .pre_scale(grow, grow)
                .pre_translate(-fw / 2.0, -fh / 2.0);
            let a = alpha * look.photo_strength;
            fill_path(&mut self.frame, rrect(14.0, 22.0, fw, fh, 6.0), (0, 0, 0), a * 0.7, ts);
            fill_path(&mut self.frame, rrect(0.0, 0.0, fw, fh, 4.0), (0xf2, 0xee, 0xe6), a, ts);
            let pp = Paint {
                shader: Pattern::new(
                    photo.as_ref(),
                    SpreadMode::Pad,
                    tiny_skia::FilterQuality::Bicubic,
                    a,
                    Transform::from_translate(side, top).pre_scale(fit, fit),
                ),
                ..Default::default()
            };
            if let Some(r) = Rect::from_xywh(side, top, iw, ih) {
                self.frame.fill_rect(r, &pp, ts, None);
            }
        }
    }

    /// Intro card while waiting for the first lyric, outro card after the finale.
    fn title_cards(&mut self, font: &Font, tl: &Timeline, p: &FrameParams, look: &Look) {
        let first = tl.times.first().copied().unwrap_or(0.0);
        let intro_a = if look.intro { ((first - 300.0 - p.t) / 600.0).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let outro_a = if look.outro { ((p.t - (tl.end_t - 400.0)) / 800.0).clamp(0.0, 1.0) as f32 } else { 0.0 };
        if intro_a <= 0.0 && outro_a <= 0.0 {
            return;
        }
        let key = format!("{}\u{1}{}\u{1}{}", look.title, look.artist, look.watermark);
        if self.cards.as_ref().is_none_or(|c| c.0 != key) {
            let intro = crate::cover::card(font, look, crate::cover::Card::Intro, self.s);
            let outro = crate::cover::card(font, look, crate::cover::Card::Outro, self.s);
            self.cards = Some((key, intro, outro));
        }
        let (_, intro, outro) = self.cards.as_ref().unwrap();
        if intro_a > 0.0 {
            blend_over(&mut self.frame, intro, 0, 0, intro_a);
        }
        if outro_a > 0.0 {
            blend_over(&mut self.frame, outro, 0, 0, outro_a);
        }
    }

    /// IntelliSense-style list under the word being typed, filtered by what is typed so far.
    fn suggest_popup(&mut self, font: &Font, tl: &Timeline, p: &FrameParams, a: usize, items: &[(String, Kind)], v: &View) {
        let typed: String = tl.text[a..p.shown].iter().collect::<String>().to_lowercase();
        let rows: Vec<&(String, Kind)> = items.iter().filter(|(w, _)| w.to_lowercase().starts_with(&typed)).take(6).collect();
        if rows.is_empty() {
            return;
        }
        let (size, row_h, pad, icon) = (0.42, 58.0, 10.0, 40.0);
        let ccw = font.cw * size;
        let longest = rows.iter().map(|(w, _)| w.chars().count()).max().unwrap_or(1) as f32;
        let w = pad * 2.0 + icon + 14.0 + longest * ccw + 40.0;
        let h = pad * 2.0 + rows.len() as f32 * row_h;
        let line_y = tl.line_of[a] as f32 * LH;
        let x = font.gut() + tl.col_of[a] as f32 * font.cw - pad - icon - 14.0;
        let y = line_y + LH * 0.45;
        let sc = &mut self.scene;
        wfill_path(sc, rrect(x + 8.0, y + 10.0, w, h, 10.0), (0, 0, 0), 0.45, v);
        wfill_path(sc, rrect(x, y, w, h, 10.0), (0x1d, 0x20, 0x23), 0.98, v);
        wstroke_path(sc, rrect(x, y, w, h, 10.0), (0x45, 0x48, 0x4c), 1.0, 2.0, v);
        let n = typed.chars().count();
        for (j, (word, kind)) in rows.iter().enumerate() {
            let ry = y + pad + j as f32 * row_h;
            if j == 0 {
                wfill_path(sc, rrect(x + 5.0, ry, w - 10.0, row_h, 6.0), (0x06, 0x3b, 0x4a), 1.0, v);
                wstroke_path(sc, rrect(x + 5.0, ry, w - 10.0, row_h, 6.0), UI_ACCENT, 0.55, 2.0, v);
            }
            kind_icon(sc, *kind, x + pad + icon / 2.0, ry + row_h / 2.0, 11.0, 1.0, v);
            let tx = x + pad + icon + 14.0;
            let (head, tail): (String, String) = (word.chars().take(n).collect(), word.chars().skip(n).collect());
            let fg = if j == 0 { (0xff, 0xff, 0xff) } else { UI_FG };
            let after = wtext(sc, font, &head, tx, ry + row_h / 2.0, size, (0x18, 0xc8, 0xf0), 1.0, v);
            wtext(sc, font, &tail, after, ry + row_h / 2.0, size, fg, 1.0, v);
        }
    }

    /// Hover card above a squiggle: message, rule, quick actions.
    fn hover_tip(&mut self, font: &Font, tl: &Timeline, d: &Diag, a: f32, v: &View) {
        let size = 0.4;
        let ccw = font.cw * size;
        let actions = "View Problem (Alt+F8)   Quick Fix... (Ctrl+.)";
        let first = format!("{} {}", d.msg, d.code);
        let cols = first.chars().count().max(actions.chars().count()) as f32;
        let (pad, row) = (22.0, 50.0);
        let w = pad * 2.0 + cols * ccw;
        let h = pad * 2.0 + row * 2.0 + 18.0;
        let x = font.gut() + tl.col_of[d.a] as f32 * font.cw - pad;
        let y = d.line as f32 * LH - LH * 0.42 - h;
        let sc = &mut self.scene;
        wfill_path(sc, rrect(x + 8.0, y + 10.0, w, h, 8.0), (0, 0, 0), 0.4 * a, v);
        wfill_path(sc, rrect(x, y, w, h, 8.0), (0x1d, 0x20, 0x23), 0.98 * a, v);
        wstroke_path(sc, rrect(x, y, w, h, 8.0), (0x45, 0x48, 0x4c), a, 2.0, v);
        let r1 = y + pad + row / 2.0;
        let after = wtext(sc, font, &d.msg, x + pad, r1, size, UI_FG, a, v);
        wtext(sc, font, d.code, after + ccw, r1, size, UI_DIM, a, v);
        wfill(sc, x, y + pad + row + 8.0, w, 2.0, (0x45, 0x48, 0x4c), a, v);
        wtext(sc, font, actions, x + pad, y + pad + row + 18.0 + row / 2.0, size, UI_LINK, a, v);
    }

    /// Screen-space editor chrome: tabs, breadcrumbs, minimap, status bar.
    fn editor_frame(&mut self, font: &Font, scene: &Scene, p: &FrameParams, world: Transform) {
        let (tl, look) = (scene.tl, scene.look);
        let ts = Transform::from_scale(self.s, self.s);
        let f = &mut self.frame;
        let file = if look.file_name.trim().is_empty() { "lyrics.js" } else { look.file_name.trim() };

        // tabs
        fill(f, 0.0, 0.0, W, TAB_H, UI_BAR, 1.0, ts);
        fill(f, 0.0, TAB_H - 2.0, W, 2.0, UI_EDGE, 1.0, ts);
        let (code, code_col) = badge(file);
        let mid = TAB_H / 2.0 + 2.0;
        let name_w = (code.chars().count() as f32 * 0.34 + 0.5 + file.chars().count() as f32 * 0.4) * font.cw;
        let tab_w = 30.0 + name_w + 70.0;
        fill(f, 0.0, 0.0, tab_w, TAB_H, EDITOR_BG, 1.0, ts);
        fill(f, 0.0, 0.0, tab_w, 4.0, UI_ACCENT, 1.0, ts);
        fill(f, tab_w, 0.0, 2.0, TAB_H, UI_EDGE, 1.0, ts);
        let after = text(f, font, &code, 30.0, mid, 0.34, code_col, 1.0, ts);
        text(f, font, file, after + font.cw * 0.5 * 0.4, mid, 0.4, (0xff, 0xff, 0xff), 0.95, ts);
        let cx = tab_w - 36.0;
        if p.saved {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 9.0, mid - 9.0);
            pb.line_to(cx + 9.0, mid + 9.0);
            pb.move_to(cx + 9.0, mid - 9.0);
            pb.line_to(cx - 9.0, mid + 9.0);
            stroke_path(f, pb.finish(), UI_FG, 1.0, 3.0, ts);
        } else {
            fill_path(f, PathBuilder::from_circle(cx, mid, 9.0), UI_FG, 1.0, ts);
        }
        let other = "README.md";
        let ox = tab_w + 30.0;
        let after = text(f, font, "MD", ox, mid, 0.34, (0x51, 0x9a, 0xba), 0.7, ts);
        let end = text(f, font, other, after + font.cw * 0.2, mid, 0.4, UI_DIM, 1.0, ts);
        fill(f, end + 40.0, 0.0, 2.0, TAB_H, UI_EDGE, 1.0, ts);

        // breadcrumbs
        fill(f, 0.0, TAB_H, W, CRUMB_H, EDITOR_BG, 0.96, ts);
        let by = TAB_H + CRUMB_H / 2.0;
        let mut x = 30.0;
        for (k, part) in ["lyricom", "src", file].iter().enumerate() {
            if k > 0 {
                x = text(f, font, ">", x + 12.0, by, 0.3, UI_DIM, 0.7, ts) + 12.0;
            }
            x = text(f, font, part, x, by, 0.3, (0xa9, 0xa9, 0xa9), 1.0, ts);
        }

        // minimap
        let (mx, top, bottom) = (W - MINIMAP_W, TAB_H + CRUMB_H, H - STATUS_H);
        fill(f, mx, top, MINIMAP_W, bottom - top, EDITOR_BG, 0.55, ts);
        let (row, cell) = (7.0, 2.2);
        let rows = (p.cur_line + 1).min(tl.lines.len());
        let total = tl.lines.len() as f32 * row;
        let off = (p.cur_line as f32 * row - (bottom - top) * 0.5).clamp(0.0, (total - (bottom - top)).max(0.0));
        for i in 0..rows {
            let y = top + 8.0 + i as f32 * row - off;
            if y < top || y > bottom - row {
                continue;
            }
            let paint_as = scene.line_color(i);
            for r in &tl.lines[i].runs {
                let b = r.end.min(p.shown);
                let mut k = r.a;
                while k < b {
                    if tl.text[k] == ' ' {
                        k += 1;
                        continue;
                    }
                    let start = k;
                    while k < b && tl.text[k] != ' ' {
                        k += 1;
                    }
                    let col = r.col + start - r.a;
                    fill(f, mx + 12.0 + col as f32 * cell, y, (k - start) as f32 * cell, 4.0, paint_as.unwrap_or(r.color), 0.75, ts);
                }
            }
        }
        if let Some(inv) = world.invert() {
            let mut pts = [Point::from_xy(0.0, top), Point::from_xy(W, top), Point::from_xy(0.0, bottom), Point::from_xy(W, bottom)];
            inv.map_points(&mut pts);
            let y0 = pts.iter().map(|q| q.y).fold(f32::MAX, f32::min) / LH + 0.5;
            let y1 = pts.iter().map(|q| q.y).fold(f32::MIN, f32::max) / LH + 0.5;
            let (sy0, sy1) = ((top + 8.0 + y0 * row - off).max(top), (top + 8.0 + y1 * row - off).min(bottom));
            if sy1 > sy0 {
                fill(f, mx, sy0, MINIMAP_W, sy1 - sy0, (0x79, 0x79, 0x79), 0.2, ts);
            }
        }
        fill(f, mx, top, 2.0, bottom - top, (0, 0, 0), 0.5, ts);

        // status bar
        let sy = H - STATUS_H;
        let smid = sy + STATUS_H / 2.0;
        fill(f, 0.0, sy, W, STATUS_H, UI_BAR, 1.0, ts);
        fill(f, 0.0, sy, W, 2.0, UI_EDGE, 1.0, ts);
        fill(f, 0.0, sy, 64.0, STATUS_H, (0x0e, 0x74, 0x90), 1.0, ts);
        text(f, font, "><", 32.0 - font.cw * 0.34, smid, 0.34, (0xff, 0xff, 0xff), 1.0, ts);
        // branch icon
        let bx = 92.0;
        let mut pb = PathBuilder::new();
        pb.move_to(bx, smid - 11.0);
        pb.line_to(bx, smid + 11.0);
        pb.move_to(bx, smid + 2.0);
        pb.quad_to(bx, smid - 6.0, bx + 12.0, smid - 8.0);
        stroke_path(f, pb.finish(), UI_FG, 1.0, 2.5, ts);
        let mut x = text(f, font, "main", bx + 22.0, smid, 0.34, UI_FG, 1.0, ts) + 34.0;
        let errors = if look.errors { tl.diags.iter().take_while(|d| p.t >= d.t).count() } else { 0 };
        let ecol = if errors > 0 { (0xff, 0xff, 0xff) } else { UI_FG };
        stroke_path(f, PathBuilder::from_circle(x + 10.0, smid, 10.0), ecol, 1.0, 2.5, ts);
        let mut pb = PathBuilder::new();
        pb.move_to(x + 6.0, smid - 4.0);
        pb.line_to(x + 14.0, smid + 4.0);
        pb.move_to(x + 14.0, smid - 4.0);
        pb.line_to(x + 6.0, smid + 4.0);
        stroke_path(f, pb.finish(), ecol, 1.0, 2.5, ts);
        x = text(f, font, &errors.to_string(), x + 28.0, smid, 0.34, ecol, 1.0, ts) + 22.0;
        let mut pb = PathBuilder::new();
        pb.move_to(x + 10.0, smid - 10.0);
        pb.line_to(x + 21.0, smid + 9.0);
        pb.line_to(x - 1.0, smid + 9.0);
        pb.close();
        stroke_path(f, pb.finish(), UI_FG, 1.0, 2.5, ts);
        text(f, font, "0", x + 30.0, smid, 0.34, UI_FG, 1.0, ts);

        let right = format!("Ln {}, Col {}   UTF-8   {}", p.cur_line + 1, p.cur_col + 1, language(file));
        let rw = right.chars().count() as f32 * font.cw * 0.34;
        text(f, font, &right, W - 30.0 - rw, smid, 0.34, UI_FG, 1.0, ts);
    }

    /// Screen-space box around the current line and cursor, padded for the blur.
    fn glow_area(&self, font: &Font, tl: &Timeline, p: &FrameParams, v: &View) -> Option<Rect> {
        let len = tl.lines.get(p.cur_line).map_or(0, |l| l.len) as f32;
        let y = p.cur_line as f32 * LH;
        let right = (font.gut() + (len + 2.0) * font.cw).max(p.caret_x + font.cw * 2.0);
        let pts = [(0.0, y - LH), (right, y - LH), (0.0, y + LH), (right, y + LH)].map(|(x, y)| v.project(x, y));
        let (fw, fh) = (self.frame.width() as f32, self.frame.height() as f32);
        let x0 = pts.iter().map(|q| q.0).fold(f32::MAX, f32::min).max(0.0);
        let y0 = pts.iter().map(|q| q.1).fold(f32::MAX, f32::min).max(0.0);
        let x1 = pts.iter().map(|q| q.0).fold(f32::MIN, f32::max).min(fw);
        let y1 = pts.iter().map(|q| q.1).fold(f32::MIN, f32::max).min(fh);
        Rect::from_ltrb(x0, y0, x1, y1)
    }

    fn build_backdrop(&mut self, font: &Font, watermark: &str) {
        let s = self.s;
        let (fw, fh) = (self.frame.width() as f32, self.frame.height() as f32);
        let full = Rect::from_xywh(0.0, 0.0, fw, fh).unwrap();
        let b = &mut self.backdrop;
        b.fill(Color::BLACK);
        let bg = radial(
            W * 0.45 * s,
            H * 0.5 * s,
            H * 0.55 * s,
            vec![GradientStop::new(0.0, Color::from_rgba8(24, 28, 32, 140)), GradientStop::new(1.0, Color::from_rgba8(0, 0, 0, 0))],
        );
        b.fill_rect(full, &bg, Transform::identity(), None);
        if !watermark.is_empty() {
            let chars: Vec<char> = watermark.chars().collect();
            let size = 0.75;
            let width = chars.len() as f32 * font.cw * size;
            draw_chars(b, font, &chars, W / 2.0 - width / 2.0, H * 0.6, size, (255, 255, 255), 0.12, Transform::from_scale(s, s));
        }
        self.backdrop_mark = Some(watermark.to_string());
    }
}

/// Inputs for the chromatic aberration and glow pass.
struct Spatial<'a> {
    /// Quarter-resolution glow layer.
    glow: &'a Pixmap,
    /// Per column chroma shift.
    shift: &'a [usize],
    /// Keep color within alpha (only frames with transparency need it).
    clamp: bool,
}

/// Scratch rows for `spatial`.
#[derive(Default)]
struct Rows {
    /// Copy of the row being shifted.
    src: Vec<u8>,
    /// Glow layer rows blended vertically, x8.
    q: Vec<[u16; 4]>,
    /// Glow layer upsampled to full width.
    up: Vec<u8>,
}

fn spatial<const CHROMA: bool, const GLOW: bool>(frame: &mut [u8], w: usize, sp: &Spatial, rows: &mut Rows) {
    let (qw, qh) = (sp.glow.width() as usize, sp.glow.height() as usize);
    let q = sp.glow.data();
    rows.q.resize(qw, [0; 4]);
    rows.up.resize(w * 4, 0);
    for (y, line) in frame.chunks_exact_mut(w * 4).enumerate() {
        if CHROMA {
            rows.src.clear();
            rows.src.extend_from_slice(line);
            for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let d = sp.shift[x];
                px[0] = rows.src[(x + d).min(w - 1) * 4].min(px[3]);
                px[2] = rows.src[x.saturating_sub(d) * 4 + 2].min(px[3]);
            }
        }
        if !GLOW {
            continue;
        }
        // bilinear 4x upsample, weights in eighths: first between two layer rows...
        let num = 2 * y as isize - 3;
        let y0 = num.div_euclid(8);
        let fy = num.rem_euclid(8) as u16;
        let last = qh as isize - 1;
        let (ra, rb) = (y0.clamp(0, last) as usize * qw * 4, (y0 + 1).clamp(0, last) as usize * qw * 4);
        let mut lit = false;
        for (qx, v) in rows.q.iter_mut().enumerate() {
            for c in 0..3 {
                v[c] = q[ra + qx * 4 + c] as u16 * (8 - fy) + q[rb + qx * 4 + c] as u16 * fy;
            }
            lit |= v[0] | v[1] | v[2] != 0;
        }
        if !lit {
            continue;
        }
        // ...then across: pixels 4m+2..4m+5 sit 1/8, 3/8, 5/8, 7/8 of the way from layer column m to m+1
        let up = rows.up.as_chunks_mut::<4>().0;
        let edge = |v: [u16; 4]| [(v[0] >> 3) as u8, (v[1] >> 3) as u8, (v[2] >> 3) as u8, 0];
        for px in up.iter_mut().take(2) {
            *px = edge(rows.q[0]);
        }
        for (m, pair) in rows.q.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            for (j, f) in [1u16, 3, 5, 7].into_iter().enumerate() {
                if let Some(px) = up.get_mut(4 * m + 2 + j) {
                    for c in 0..3 {
                        px[c] = ((a[c] * (8 - f) + b[c] * f) >> 6) as u8;
                    }
                }
            }
        }
        for px in up.iter_mut().skip(4 * (qw - 1) + 2) {
            *px = edge(rows.q[qw - 1]);
        }
        // screen blend: c + v * (255 - c) / 256
        for (d, &u) in line.iter_mut().zip(rows.up.iter()) {
            *d = (*d as u16 + ((u as u16 * (255 - *d as u16)) >> 8)) as u8;
        }
        if sp.clamp {
            for px in line.as_chunks_mut::<4>().0 {
                for c in 0..3 {
                    px[c] = px[c].min(px[3]);
                }
            }
        }
    }
}

/// Inputs for the grade, scanline and grain pass.
struct Tone<'a> {
    /// [normal row, scanline row][channel][value].
    curve: &'a [[[u8; 256]; 3]; 2],
    /// Saturation, 256 = unchanged.
    sat: i32,
    /// Scanline height in pixels.
    band: usize,
    /// Grain strength.
    amp: i32,
    /// 256x256 noise tile in -127..127.
    noise: &'a [i8],
    off: (usize, usize),
}

fn tone_pass<const LUT: bool, const DESAT: bool, const GRAIN: bool>(frame: &mut [u8], w: usize, tn: &Tone) {
    let sat = tn.sat;
    for (y, line) in frame.chunks_exact_mut(w * 4).enumerate() {
        let cv = &tn.curve[(y / tn.band) % 2];
        let nrow = &tn.noise[((y + tn.off.1) & 255) * 256..][..256];
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = px[3] as i32;
            if a == 0 {
                continue;
            }
            let (mut r, mut g, mut b) = (px[0] as i32, px[1] as i32, px[2] as i32);
            if DESAT {
                let l = (r * 54 + g * 183 + b * 19) >> 8;
                r = (l + (((r - l) * sat) >> 8)).clamp(0, 255);
                g = (l + (((g - l) * sat) >> 8)).clamp(0, 255);
                b = (l + (((b - l) * sat) >> 8)).clamp(0, 255);
            }
            if LUT {
                r = cv[0][r as u8 as usize] as i32;
                g = cv[1][g as u8 as usize] as i32;
                b = cv[2][b as u8 as usize] as i32;
            }
            if GRAIN {
                let d = (nrow[(x + tn.off.0) & 255] as i32 * tn.amp) >> 7;
                r += d;
                g += d;
                b += d;
            }
            px[0] = r.clamp(0, a) as u8;
            px[1] = g.clamp(0, a) as u8;
            px[2] = b.clamp(0, a) as u8;
        }
    }
}

/// Saturation, contrast, warmth and scanline darkening as 6.6 fixed-point affine color matrices
/// ([normal row, scanline row][out channel][r, g, b, offset]), or None if 16-bit math could overflow.
fn grade_matrix(fx: &Effects, dark: f32) -> Option<[[[i16; 4]; 3]; 2]> {
    const LUMA: [f32; 3] = [54.0 / 256.0, 183.0 / 256.0, 19.0 / 256.0];
    let (s, con) = (fx.saturation, fx.contrast);
    let mut out = [[[0i16; 4]; 3]; 2];
    for (set, k) in out.iter_mut().zip([1.0, dark]) {
        for (c, m) in set.iter_mut().enumerate() {
            let tint = fx.warmth * [1.0, 0.2, -1.0][c];
            let gain = k * (1.0 + 0.12 * tint);
            let (mut pos, mut neg) = (0.0f32, 0.0f32);
            for j in 0..3 {
                let sat = (1.0 - s) * LUMA[j] + if j == c { s } else { 0.0 };
                let v = (gain * con * sat * 64.0).round();
                m[j] = v as i16;
                if v > 0.0 { pos += v * 255.0 } else { neg += v * 255.0 }
            }
            let b = (k * ((1.0 + 0.12 * tint) * 127.5 * (1.0 - con) + 14.0 * tint) * 64.0 + 32.0).round();
            m[3] = b as i16;
            if pos + b.max(0.0) > 32767.0 || neg + b.min(0.0) < -32768.0 {
                return None;
            }
        }
    }
    Some(out)
}

fn tone_matrix<const GRAIN: bool>(frame: &mut [u8], w: usize, tn: &Tone, mat: &[[[i16; 4]; 3]; 2]) {
    for (y, line) in frame.chunks_exact_mut(w * 4).enumerate() {
        let m = &mat[(y / tn.band) % 2];
        let nrow = &tn.noise[((y + tn.off.1) & 255) * 256..][..256];
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = px[3] as i16;
            let (r, g, b) = (px[0] as i16, px[1] as i16, px[2] as i16);
            let d = if GRAIN { (nrow[(x + tn.off.0) & 255] as i32 * tn.amp) >> 7 } else { 0 };
            let o = |k: &[i16; 4]| (((k[0] * r + k[1] * g + k[2] * b + k[3]) >> 6) as i32 + d).clamp(0, a as i32) as u8;
            px[0] = o(&m[0]);
            px[1] = o(&m[1]);
            px[2] = o(&m[2]);
        }
    }
}

/// 256x256 tile of triangular noise in -127..127, the same for every surface.
fn noise_tile() -> Vec<i8> {
    (0..65536usize)
        .map(|i| {
            let h = ((hash01(i, 51) + hash01(i, 52)) - 1.0) * 127.0;
            h.round() as i8
        })
        .collect()
}

/// Edge darkness 0..65535 (full strength) for every pixel the vignette darkens.
fn vignette(fw: u32, fh: u32, s: f32) -> Vec<(u32, u16)> {
    let (cx, cy, r) = (fw as f32 / 2.0, fh as f32 / 2.0, H * 0.8 * s);
    let mut out = Vec::new();
    for y in 0..fh {
        for x in 0..fw {
            let d = ((x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / r).min(1.0);
            let a = ((d - 0.375) / (1.0 - 0.375)).clamp(0.0, 1.0);
            if a > 0.0025 {
                out.push((y * fw + x, (a * 65535.0).round() as u16));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_camera_matches_2d_transform() {
        let c = Cam { x: 120.0, y: 300.0, z: 1.1, rot: 0.03, ..Cam::default() };
        let v = View::new(c, 0.5);
        let mut q = [Point::from_xy(400.0, 520.0)];
        Transform::from_scale(0.5, 0.5).pre_concat(cam_transform(&c)).map_points(&mut q);
        let (x, y) = v.project(400.0, 520.0);
        assert!((x - q[0].x).abs() < 0.01 && (y - q[0].y).abs() < 0.01);
    }

    #[test]
    fn pitch_pushes_old_lines_back() {
        let c = Cam { x: 0.0, y: 2000.0, z: 1.0, pitch: -0.3, ..Cam::default() };
        let v = View::new(c, 1.0);
        // a line far above the caret line is drawn smaller than the caret line
        assert!(v.scale_at(200.0, 500.0) < v.scale_at(200.0, 2000.0) * 0.9);
    }

    use crate::project::{Preset, SAMPLE};

    #[test]
    fn settle_is_bounded_for_any_t() {
        let (font, tl, look) = sample();
        let (fx, lines, media) = (Effects::default(), BTreeMap::new(), Media::default());
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &lines, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let started = std::time::Instant::now();
        let mut st = Stepper::default();
        for t in [1e18, f64::INFINITY, f64::NAN, -5.0, 0.0, 4000.0] {
            st.settle(&font, &scene, t, CamCfg::default());
        }
        assert!(started.elapsed().as_secs() < 10);
    }

    #[test]
    fn photo_guards() {
        let dir = std::env::temp_dir().join(format!("lyricom_photo_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ok, wide) = (dir.join("ok.png"), dir.join("wide.png"));
        image::RgbImage::new(4, 3).save(&ok).unwrap();
        image::GrayImage::new(MAX_PHOTO_SIDE + 1, 1).save(&wide).unwrap();
        let paths = [ok.clone(), wide, PathBuf::from("relative.png"), PathBuf::from(r"\\server\share\a.png")];
        let (m, errs) = Media::load(&paths, false);
        assert_eq!(m.photos.len(), 1);
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert_eq!(m.photos[0].width() * 3, m.photos[0].height() * 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sample() -> (Font, Timeline, Look) {
        let look = Look { title: "Quiet Place".into(), artist: "Lyricom".into(), ..Look::default() };
        let tl = crate::timeline::build(&crate::convert::lyrics_to_code(SAMPLE), 75.0, 700.0, true, look.lead_ms(), &[]);
        let mut font = Font::load().unwrap();
        font.prepare(tl.text.iter().copied().chain(look.chars()));
        (font, tl, look)
    }

    /// Steps the camera from 0 like playback does, then draws the frame at `at`.
    fn render_at(font: &Font, scene: &Scene, at: f64, s: &mut Surface) {
        let mut st = Stepper::default();
        let (cam, mut t, mut p) = (CamCfg::default(), 0.0, None);
        while t <= at {
            p = Some(st.step(font, scene, t, 1.0 / 60.0, true, cam, t));
            t += 1000.0 / 60.0;
        }
        s.draw(font, scene, &p.unwrap());
    }

    /// A moment in the middle of typing `line`.
    fn mid_line(tl: &Timeline, line: usize) -> f64 {
        let ln = &tl.lines[line];
        tl.times[ln.start + ln.len * 2 / 3]
    }

    #[test]
    fn clean_effects_change_nothing() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let at = mid_line(&tl, 2);
        let clean = Effects::preset(Preset::Clean);
        let none = BTreeMap::new();
        let scene = Scene { tl: &tl, look: &look, fx: &clean, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let mut a = Surface::new(0.5);
        render_at(&font, &scene, at, &mut a);

        // knobs below their skip thresholds, default per-line entries and beats without pulse
        let tiny = Effects {
            bloom: 0.001,
            grain: 0.001,
            chroma: 0.001,
            scanlines: 0.001,
            light_leak: 0.001,
            glitch: 0.001,
            vhs: 0.001,
            datamosh: 0.001,
            glass: 0.001,
            shake: 0.001,
            pulse: 0.001,
            ..clean
        };
        let defaults: BTreeMap<usize, LineFx> = (0..tl.lines.len()).map(|i| (i, LineFx::default())).collect();
        let beats: Vec<f64> = (0..40).map(|i| i as f64 * 500.0).collect();
        let scene =
            Scene { tl: &tl, look: &look, fx: &tiny, lines: &defaults, beats: &beats, media: &media, photo_clips: None, layers: &[] };
        let mut b = Surface::new(0.5);
        render_at(&font, &scene, at, &mut b);
        assert!(a.frame.data() == b.frame.data());

        // and every preset is deterministic but different from Clean
        for p in Preset::ALL.into_iter().skip(1) {
            let fx = Effects::preset(p);
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
            render_at(&font, &scene, at, &mut b);
            let first = b.frame.data().to_vec();
            assert!(first != a.frame.data(), "{p:?}");
            render_at(&font, &scene, at, &mut b);
            assert!(first == b.frame.data(), "{p:?} is not deterministic");
        }
    }

    #[test]
    fn hits_and_colors_show() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let fx = Effects::default();
        let none = BTreeMap::new();
        let line = 2;
        let at = tl.times[tl.lines[line].start] + 80.0;
        let mut plain = Surface::new(0.5);
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        render_at(&font, &scene, at, &mut plain);
        let mut s = Surface::new(0.5);
        let mean = |px: &Pixmap| px.data().iter().map(|&v| v as u64).sum::<u64>() as f64 / px.data().len() as f64;
        for hit in [Hit::Shake, Hit::Flash, Hit::ZoomPunch, Hit::Glitch] {
            let lines = BTreeMap::from([(line, LineFx { hit, ..LineFx::default() })]);
            let scene = Scene { lines: &lines, ..scene };
            render_at(&font, &scene, at, &mut s);
            assert!(s.frame.data() != plain.frame.data(), "{hit:?}");
            if hit == Hit::Flash {
                assert!(mean(&s.frame) > mean(&plain.frame) + 40.0);
            }
            // long after the line started, the hit is over
            let later = tl.times[tl.lines[line].start] + HIT_MS + 5.0;
            assert!(scene.hit_age(later, hit).is_none());
        }
        let lines = BTreeMap::from([(line, LineFx { color: Some([0, 255, 0]), ..LineFx::default() })]);
        let scene = Scene { lines: &lines, ..scene };
        let at = mid_line(&tl, line);
        render_at(&font, &scene, at, &mut s);
        render_at(&font, &Scene { lines: &none, ..scene }, at, &mut plain);
        let green = |px: &Pixmap| px.data().as_chunks::<4>().0.iter().filter(|p| p[1] > 200 && p[0] < 60 && p[2] < 60).count();
        assert!(green(&s.frame) > green(&plain.frame) + 50);
    }

    #[test]
    fn beat_pulse_zooms_in() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let fx = Effects { beat_pulse: 1.0, ..Effects::default() };
        let none = BTreeMap::new();
        let at = mid_line(&tl, 1);
        let beats = [at - 10.0];
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &beats, media: &media, photo_clips: None, layers: &[] };
        assert!(scene.pulse(at) > 0.9 && scene.pulse(at + 1000.0) < 0.01);
        let calm = Scene { beats: &[], ..scene };
        let step = |sc: &Scene| {
            let mut st = Stepper::default();
            st.settle(&font, sc, at, CamCfg::default());
            st.step(&font, sc, at, 1.0 / 60.0, true, CamCfg::default(), at)
        };
        assert!(step(&scene).cam.z > step(&calm).cam.z * 1.03);
    }

    #[test]
    fn transparent_surface_keeps_background_clear() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let fx = Effects::preset(Preset::Cinematic);
        let none = BTreeMap::new();
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let mut s = Surface::new_transparent(0.5);
        render_at(&font, &scene, mid_line(&tl, 2), &mut s);
        let d = s.frame.data();
        let (w, h) = (s.frame.width() as usize, s.frame.height() as usize);
        // the middle of the empty space below the code is see-through; the tab bar is opaque
        assert_eq!(d[((h * 88 / 100) * w + w / 3) * 4 + 3], 0);
        assert_eq!(d[(10 * w + 10) * 4 + 3], 255);
        assert!(d.as_chunks::<4>().0.iter().all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "not premultiplied");
    }

    /// Each new whole-frame effect on its own, at a strength that clearly shows.
    fn new_effects() -> [(&'static str, Effects); 5] {
        let d = Effects::default();
        [
            ("vhs", Effects { vhs: 0.8, ..d }),
            ("datamosh", Effects { datamosh: 0.8, ..d }),
            ("glass", Effects { glass: 0.7, ..d }),
            ("shake", Effects { shake: 0.9, shake_speed: 0.7, ..d }),
            ("pulse", Effects { pulse: 0.9, pulse_beats: false, ..d }),
        ]
    }

    /// A moment shortly after a pulse beat at 120 BPM, while `line` is being typed.
    fn on_beat(tl: &Timeline, line: usize) -> f64 {
        (mid_line(tl, line) / 500.0).floor() * 500.0 + 40.0
    }

    #[test]
    fn new_effects_show_and_are_deterministic() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let none = BTreeMap::new();
        let at = on_beat(&tl, 2);
        let clean = Effects::default();
        let scene = Scene { tl: &tl, look: &look, fx: &clean, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let mut plain = Surface::new(0.5);
        render_at(&font, &scene, at, &mut plain);
        let mut s = Surface::new(0.5);
        for (name, fx) in new_effects()
            .into_iter()
            .chain([Preset::VhsTape, Preset::DreamGlass, Preset::HypePulse].map(|p| (p.label(), Effects::preset(p))))
        {
            let scene = Scene { fx: &fx, ..scene };
            render_at(&font, &scene, at, &mut s);
            let first = s.frame.data().to_vec();
            assert!(first != plain.frame.data(), "{name} changes nothing");
            // another moment in between must not leak into the next frame
            render_at(&font, &scene, at - 700.0, &mut s);
            render_at(&font, &scene, at, &mut s);
            assert!(first == s.frame.data(), "{name} is not deterministic");
        }
    }

    #[test]
    fn shake_moves_the_camera_and_blurs() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let none = BTreeMap::new();
        let (calm, shaky) = (Effects::default(), Effects { shake: 1.0, shake_speed: 1.0, ..Effects::default() });
        let scene = Scene { tl: &tl, look: &look, fx: &calm, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let at = mid_line(&tl, 1);
        let step = |sc: &Scene, t: f64| {
            let mut st = Stepper::default();
            st.settle(&font, sc, t, CamCfg::default());
            st.step(&font, sc, t, 1.0 / 60.0, true, CamCfg::default(), t)
        };
        let (a, b) = (step(&scene, at), step(&Scene { fx: &shaky, ..scene }, at));
        assert!((a.cam.ax - b.cam.ax).abs() + (a.cam.ay - b.cam.ay).abs() > 1.0);
        // somewhere in a second of shaking the camera moves fast enough to blur
        let fast = (0..60).map(|i| step(&Scene { fx: &shaky, ..scene }, at + i as f64 * 16.0)).any(|p| p.vx.hypot(p.vy) > 5.0);
        assert!(fast);
    }

    #[test]
    fn pulse_follows_bpm_or_beats() {
        let (_, tl, look) = sample();
        let (media, none) = (Media::default(), BTreeMap::new());
        let fx = Effects { pulse: 1.0, pulse_bpm: 60.0, pulse_beats: false, ..Effects::default() };
        let beats = [1500.0];
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &beats, media: &media, photo_clips: None, layers: &[] };
        assert!(scene.rhythm(3000.0) > 0.99 && scene.rhythm(3800.0) < 0.05);
        let locked = Effects { pulse_beats: true, ..fx };
        let scene = Scene { fx: &locked, ..scene };
        assert!(scene.rhythm(1500.0) > 0.99 && scene.rhythm(3000.0) < 0.01 && scene.rhythm(1000.0) == 0.0);
        // with no beats found it falls back to the BPM
        assert!(Scene { beats: &[], ..scene }.rhythm(3000.0) > 0.99);
    }

    #[test]
    fn text_animators_keep_layout_and_timing() {
        let look = Look { intro: false, ..Look::default() };
        let src = crate::convert::lyrics_to_code("[00:01.00]first line here\n[00:09.00]second line too");
        let tl = crate::timeline::build(&src, 75.0, 700.0, true, look.lead_ms(), &[]);
        let mut font = Font::load().unwrap();
        font.prepare(tl.text.iter().copied());
        let (media, none) = (Media::default(), BTreeMap::new());
        let base = Effects::default();
        let scene = Scene { tl: &tl, look: &look, fx: &base, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let line = (0..tl.lines.len()).find(|&i| tl.lines[i].len > 8).unwrap();
        let ln = &tl.lines[line];
        let mid = tl.times[ln.start + 6] + 30.0;
        let settled = tl.times[ln.start + ln.len - 1] + 3000.0;
        let frame = |sc: &Scene, t: f64| {
            let mut s = Surface::new(0.5);
            render_at(&font, sc, t, &mut s);
            s.frame.data().to_vec()
        };
        let params = |sc: &Scene, t: f64| {
            let mut st = Stepper::default();
            st.settle(&font, sc, t, CamCfg::default());
            st.step(&font, sc, t, 1.0 / 60.0, true, CamCfg::default(), t)
        };
        let (type_mid, type_late) = (frame(&scene, mid), frame(&scene, settled));
        for anim in TextAnim::ALL.into_iter().skip(1) {
            let fx = Effects { text_anim: anim, ..base };
            let sc = Scene { fx: &fx, ..scene };
            // the same chars at the same moments, so the camera and caret do not change
            assert!(params(&sc, mid) == params(&scene, mid), "{anim:?}");
            let m = frame(&sc, mid);
            assert!(m != type_mid, "{anim:?} shows nothing mid-reveal");
            assert!(frame(&sc, settled) == type_late, "{anim:?} has not settled");
            // a per-line choice wins over the project default
            let lines = BTreeMap::from([(line, LineFx { anim: Some(anim), ..LineFx::default() })]);
            assert!(frame(&Scene { lines: &lines, ..scene }, mid) == m, "{anim:?} per line");
            let back = BTreeMap::from([(line, LineFx { anim: Some(TextAnim::Typewriter), ..LineFx::default() })]);
            assert!(frame(&Scene { lines: &back, ..sc }, mid) == type_mid, "{anim:?} override");
        }
    }

    /// Writes %TEMP%/lyricom_fx_<effect>.png for each new effect and preset and lyricom_anim_<animator>.png
    /// for each text animator mid-reveal. Run with: cargo test --release new_effects_snapshots -- --ignored
    #[test]
    #[ignore]
    fn new_effects_snapshots() {
        let (font, tl, look) = sample();
        let (media, none) = (Media::default(), BTreeMap::new());
        let dir = std::env::temp_dir();
        let slug = |s: &str| s.to_lowercase().replace([' ', '-'], "_");
        let at = on_beat(&tl, 2);
        let presets = [Preset::VhsTape, Preset::DreamGlass, Preset::HypePulse].map(|p| (p.label(), Effects::preset(p)));
        for (name, fx) in new_effects().into_iter().chain(presets) {
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
            let mut s = Surface::new(1.0);
            render_at(&font, &scene, at, &mut s);
            let out = dir.join(format!("lyricom_fx_{}.png", slug(name)));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
        let ln = &tl.lines[2];
        let mid = tl.times[ln.start + ln.len / 2] + 40.0;
        for anim in TextAnim::ALL {
            let fx = Effects { text_anim: anim, ..Effects::default() };
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
            let mut s = Surface::new(1.0);
            render_at(&font, &scene, mid, &mut s);
            let out = dir.join(format!("lyricom_anim_{}.png", slug(anim.label())));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
    }
    /// Writes %TEMP%/lyricom_fx_<preset>.png, lyricom_hit_<hit>.png and lyricom_cam_<move>.png.
    /// Run with: cargo test --release effects_snapshots -- --ignored
    #[test]
    #[ignore]
    fn effects_snapshots() {
        let (font, tl, look) = sample();
        let media = Media::default();
        let none = BTreeMap::new();
        let dir = std::env::temp_dir();
        let slug = |s: &str| s.to_lowercase().replace(' ', "_");
        let at = mid_line(&tl, 2);
        for p in Preset::ALL {
            let fx = Effects::preset(p);
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
            let mut s = Surface::new(1.0);
            render_at(&font, &scene, at, &mut s);
            let out = dir.join(format!("lyricom_fx_{}.png", slug(p.label())));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
        let fx = Effects::default();
        let line = 2;
        for hit in Hit::ALL.into_iter().skip(1) {
            let lines = BTreeMap::from([(line, LineFx { hit, ..LineFx::default() })]);
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &lines, beats: &[], media: &media, photo_clips: None, layers: &[] };
            let mut s = Surface::new(1.0);
            render_at(&font, &scene, tl.times[tl.lines[line].start] + 80.0, &mut s);
            let out = dir.join(format!("lyricom_hit_{}.png", slug(hit.label())));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
        for mv in CamMove::ALL.into_iter().skip(1) {
            let lines = BTreeMap::from([(line, LineFx { camera: mv, color: Some([0x22, 0xd3, 0xee]), ..LineFx::default() })]);
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &lines, beats: &[], media: &media, photo_clips: None, layers: &[] };
            let mut s = Surface::new(1.0);
            render_at(&font, &scene, at, &mut s);
            let out = dir.join(format!("lyricom_cam_{}.png", slug(mv.label())));
            s.frame.save_png(&out).unwrap();
            println!("{}", out.display());
        }
        let fx = Effects::preset(Preset::Cinematic);
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let mut s = Surface::new_transparent(1.0);
        render_at(&font, &scene, at, &mut s);
        let out = dir.join("lyricom_fx_transparent.png");
        s.frame.save_png(&out).unwrap();
        println!("{}", out.display());
    }

    #[test]
    fn rotated_layers_render_and_are_deterministic() {
        let (mut font, tl, look) = sample();
        font.prepare("hi there".chars());
        let (fx, none) = (Effects::default(), BTreeMap::new());
        let mut photo = Pixmap::new(40, 30).unwrap();
        photo.fill(Color::from_rgba8(200, 60, 40, 255));
        let media = Media { photos: vec![photo], photo_indices: vec![0] };
        let at = mid_line(&tl, 1);
        let second = at / 1000.0;
        let make = |content: Content, rotation: f32| Layer {
            content,
            start_s: 0.0,
            end_s: second + 5.0,
            y: 0.7,
            size: 0.4,
            rotation,
            ..Layer::default()
        };
        for content in [Content::Text("hi there".into()), Content::Photo(0), Content::Rectangle, Content::Star] {
            let (flat, turned) = ([make(content.clone(), 0.0)], [make(content.clone(), 30.0)]);
            let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &flat };
            let (mut a, mut b) = (Surface::new(0.5), Surface::new(0.5));
            render_at(&font, &scene, at, &mut a);
            let scene = Scene { layers: &turned, ..scene };
            render_at(&font, &scene, at, &mut b);
            assert!(a.frame.data() != b.frame.data(), "{content:?}");
            let first = b.frame.data().to_vec();
            render_at(&font, &scene, at, &mut b);
            assert!(first == b.frame.data(), "{content:?} is not deterministic");
            // the box turns with the layer and stays centred on it
            let bx = layer_box(&font, &media, &turned[0], second).unwrap();
            assert_eq!((bx.cx, bx.cy, bx.rotation), (0.5 * W, 0.7 * H, 30.0));
            assert!(bx.contains(bx.cx, bx.cy) && !bx.contains(bx.cx + bx.w + bx.h, bx.cy));
        }
    }

    #[test]
    fn line_transitions_show_mid_way_and_are_deterministic() {
        let (font, tl, look) = sample();
        let (fx, media, none) = (Effects::default(), Media::default(), BTreeMap::new());
        let line = 2;
        let since = tl.times[tl.line_of.partition_point(|&l| l < line) - 1];
        let (mid, after) = (since + 300.0, since + 900.0);
        let scene = Scene { tl: &tl, look: &look, fx: &fx, lines: &none, beats: &[], media: &media, photo_clips: None, layers: &[] };
        let (mut plain, mut s) = (Surface::new(0.5), Surface::new(0.5));
        render_at(&font, &scene, mid, &mut plain);
        let plain_mid = plain.frame.data().to_vec();
        render_at(&font, &scene, after, &mut plain);
        let plain_after = plain.frame.data().to_vec();
        for kind in [LineTransition::Fade, LineTransition::Slide, LineTransition::Zoom, LineTransition::Blur] {
            let look = Look { transition: Transition { kind, secs: 0.8 }, ..look.clone() };
            let scene = Scene { look: &look, ..scene };
            assert!(scene.transition(mid, line).is_some_and(|(k, u)| k == kind && (u - 0.375).abs() < 1e-4));
            render_at(&font, &scene, mid, &mut s);
            let frame = s.frame.data().to_vec();
            assert!(frame != plain_mid, "{kind:?} shows nothing");
            render_at(&font, &scene, mid, &mut s);
            assert!(frame == s.frame.data(), "{kind:?} is not deterministic");
            render_at(&font, &scene, after, &mut s);
            assert!(s.frame.data() == plain_after.as_slice(), "{kind:?} is still running");
            // a line's own transition wins over the project's
            let off = BTreeMap::from([(
                line,
                LineFx { transition: Some(Transition { kind: LineTransition::None, secs: 0.8 }), ..LineFx::default() },
            )]);
            render_at(&font, &Scene { lines: &off, ..scene }, mid, &mut s);
            assert!(s.frame.data() == plain_mid.as_slice(), "{kind:?} override");
        }
    }
}
