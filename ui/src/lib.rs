//! The Lyricom editor shared by the desktop and Android apps: [`State`] holds the project and all
//! editing logic (undo, preview, playback, sync, render queue, settings), and its `panel_*`
//! methods draw the editor panels into any `egui::Ui`. OS services come through [`Platform`].
//! The desktop shell (title bar, library, player, inspector, timeline) is [`desktop`], behind
//! the `desktop` feature.

#[cfg(feature = "desktop")]
pub mod desktop;
mod ease_graph;
mod gizmo;
mod history;
mod layers;
mod library;
pub mod mobile;
mod panels;
mod platform;
mod prefs;
mod preview;
mod queue;
mod sync;
pub mod theme;
mod timeline;

pub use platform::{Insets, PickKind, Platform};

use eframe::egui::{self, Color32, Id, Key, KeyboardShortcut, Modifiers, RichText, Vec2};
use history::History;
use lyricom::export::{self, Format, SongInfo};
use lyricom::project::{self, Param, Project, SongClip, Track};
use lyricom::render::{Font, Media, Scene, Stepper};
use lyricom::timeline::Timeline;
use lyricom::{ai, convert};
use prefs::Prefs;
use preview::{Previewer, Quality};
use queue::Queue;
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use sync::{LyricsMatch, LyricsQuery, TrackLink};
use theme::*;

/// Places a shell can bring to the front: the asset library tabs, the project tabs of the
/// inspector, and the export dialog.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tab {
    Media,
    Lyrics,
    Text,
    Layers,
    Effects,
    Camera,
    Cover,
    Basic,
    Look,
    Animation,
    Export,
}

impl Tab {
    /// The asset library tabs, top to bottom.
    pub const LIBRARY: [Tab; 7] = [Tab::Media, Tab::Lyrics, Tab::Text, Tab::Layers, Tab::Effects, Tab::Camera, Tab::Cover];
    /// The inspector tabs shown when nothing is selected.
    pub const PROJECT: [Tab; 3] = [Tab::Basic, Tab::Look, Tab::Animation];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Media => "Media",
            Tab::Lyrics => "Lyrics",
            Tab::Text => "Text",
            Tab::Layers => "Layers",
            Tab::Effects => "Effects",
            Tab::Camera => "Camera",
            Tab::Cover => "Cover",
            Tab::Basic => "Basic",
            Tab::Look => "Look",
            Tab::Animation => "Animation",
            Tab::Export => "Export",
        }
    }

    pub fn is_library(self) -> bool {
        Tab::LIBRARY.contains(&self)
    }

    /// `--panel` names: the tab labels, plus the panel names of earlier versions.
    fn parse(s: &str) -> Option<Tab> {
        let k = s.to_ascii_lowercase();
        let old = match k.as_str() {
            "project" | "song" | "photos" => Some(Tab::Media),
            "properties" | "inspector" | "typing" => Some(Tab::Basic),
            "presets" => Some(Tab::Effects),
            "queue" | "render" => Some(Tab::Export),
            "keyframes" => Some(Tab::Animation),
            _ => None,
        };
        old.or_else(|| {
            [Tab::LIBRARY.as_slice(), &Tab::PROJECT, &[Tab::Export]].concat().into_iter().find(|t| t.label().to_ascii_lowercase() == k)
        })
    }
}

/// Command-line options: a project to open, plus a few switches used for screenshots.
#[derive(Default)]
pub struct Args {
    pub open: Option<PathBuf>,
    pub select_line: Option<usize>,
    /// 1-based layer to select (shows its box on the player and its properties in the inspector).
    pub select_layer: Option<usize>,
    pub panel: Option<String>,
    pub seek_s: Option<f64>,
}

impl Args {
    pub fn parse() -> Args {
        let mut a = Args::default();
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--open" => a.open = it.next().map(PathBuf::from),
                "--select-line" => a.select_line = it.next().and_then(|n| n.parse().ok()),
                "--select-layer" => a.select_layer = it.next().and_then(|n| n.parse().ok()),
                "--panel" => a.panel = it.next(),
                "--seek" => a.seek_s = it.next().and_then(|n| n.parse().ok()),
                s if !s.starts_with("--") => a.open = Some(PathBuf::from(s)),
                _ => {}
            }
        }
        a
    }
}

struct Tap {
    /// Source lines as they were, stamps included; kept for lines that get no new stamp.
    orig: Vec<String>,
    lines: Vec<String>,
    targets: Vec<usize>,
    idx: usize,
    stamps: HashMap<usize, f64>,
    started: Instant,
    clip: SongClip,
}

struct SongState {
    path: PathBuf,
    wav: PathBuf,
    peaks: Vec<f32>,
    onsets: Vec<f64>,
    duration_s: f64,
}

type LyricsLookup = (LyricsQuery, Receiver<Result<Vec<LyricsMatch>, String>>);

enum Msg {
    Song(PathBuf, Result<SongInfo, String>),
    Photos((Vec<PathBuf>, bool), Media, Vec<String>),
    Models(Result<Vec<String>, String>),
    Cover(Result<ai::CoverText, String>),
    Lib(library::LibMsg),
}

/// What to do once unsaved changes are dealt with.
#[derive(Clone)]
enum After {
    New,
    Open(Option<PathBuf>),
    Exit,
    /// The desktop start screen.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    Home,
}

/// What the open file picker's answer is for.
enum Pending {
    Song,
    Lyrics,
    Photos,
    Open,
    /// Save the project there, then run the action that waited for the save.
    SaveAs(Option<After>),
    Covers,
    /// A folder for the backup zip of this library project (all projects when None).
    Backup(Option<String>),
    /// A backup zip to restore.
    Restore,
    /// Export output for `fmt`; `add` puts the job in the queue once chosen.
    Output {
        fmt: Format,
        name: String,
        add: bool,
    },
}

/// Inputs the timeline is built from; it is rebuilt only when these change.
type TlKey = (String, u64, u64, bool, bool, Vec<(usize, u32)>);

fn tl_key(p: &Project) -> TlKey {
    (
        p.src.clone(),
        p.speed.to_bits(),
        p.pause.to_bits(),
        p.look.suggest,
        p.look.intro,
        p.lines.iter().map(|(&i, l)| (i, l.speed.to_bits())).collect(),
    )
}

pub fn fmt_time(ms: f64) -> String {
    let cs = (ms / 10.0).round() as u64;
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

/// The open project and everything the editor knows about it. A shell calls
/// [`State::begin_frame`], draws panels with the `panel_*` methods, then [`State::end_frame`].
pub struct State {
    ctx: egui::Context,
    platform: Arc<dyn Platform>,
    /// A file picker is open; its answer goes to this.
    picking: Option<Pending>,
    pub project: Project,
    path: Option<PathBuf>,
    /// The project as last saved or opened, for the unsaved-changes dot.
    saved: Project,
    hist: History,
    /// A button or menu changed the project: record an undo step this frame.
    discrete: bool,
    prefs: Prefs,

    font: Option<Arc<Font>>,
    prepared: HashSet<char>,
    ffmpeg: Option<PathBuf>,
    tl: Arc<Timeline>,
    tl_key: TlKey,
    beats: Arc<Vec<f64>>,

    song: Option<SongState>,
    song_key: Option<PathBuf>,
    /// The song being analysed in the background.
    analyzing: Option<PathBuf>,
    media: Arc<Media>,
    media_key: (Vec<PathBuf>, bool),
    photos_loading: bool,

    stepper: Stepper,
    preview: Previewer,
    texture: Option<egui::TextureHandle>,
    quality: Quality,
    playing: bool,
    loop_on: bool,
    /// Play the preview without the song (the phone's audio layer eye).
    mute_preview: bool,
    pos: f64,
    play_started: Instant,
    t_origin: f64,
    last_frame: Instant,
    boot: Instant,
    resume_after_scrub: bool,
    audio: Option<(OutputStream, OutputStreamHandle)>,
    sink: Option<Sink>,
    tap: Option<Tap>,
    auto_tab: bool,
    lyrics_lookup: Option<LyricsLookup>,
    lyrics_match: Option<(LyricsQuery, Vec<LyricsMatch>)>,
    lyrics_choice: usize,
    lyrics_link: String,
    lyrics_source_start_s: f64,
    lyrics_lookup_notice: String,

    /// Selected lyric line (code line index).
    sel_line: Option<usize>,
    sel_layer: Option<usize>,
    /// A drag on the player moving, scaling or rotating a layer.
    layer_drag: Option<gizmo::LayerDrag>,
    /// Selected keyframe: (track index, key index).
    sel_key: Option<(usize, usize)>,
    key_drag: Option<(usize, usize)>,
    lyric_drag: Option<timeline::LyricDrag>,
    sel_media: Option<timeline::MediaClip>,
    media_drag: Option<timeline::MediaDrag>,
    snap_beats: bool,
    /// The animatable value last edited, for the timeline's add-keyframe button.
    last_param: Option<Param>,
    /// Photo visibility to restore when the photo track is shown again (None: not hidden).
    hidden_photos: Option<f32>,
    /// Small photo thumbnails by photo index, for the media library and timeline.
    photo_thumbs: (usize, Vec<Option<egui::TextureHandle>>),
    /// Preset thumbnails drawn by the renderer, and what they were drawn from.
    preset_thumbs: (usize, Vec<Option<egui::TextureHandle>>),
    /// Visible timeline range (start ms, length ms); None fits the whole video.
    tl_view: Option<(f64, f64)>,
    tl_vscroll: f32,

    queue: Queue,

    cover_tex: Option<egui::TextureHandle>,
    cover_key: Option<(lyricom::cover::Spec, usize, usize)>,
    ai: ai::Config,
    ai_path: Option<PathBuf>,
    ai_models: Vec<String>,
    ai_busy: bool,

    status: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    confirm: Option<After>,
    allow_close: bool,
    show_keys: bool,
    show_about: bool,
    title: String,
    focus_tab: Option<Tab>,
    /// Project library: autosave target, recovery, home screen state.
    lib: library::LibState,
}

impl State {
    /// Opens `args.open` (or a new project) and applies the other `args`.
    pub fn new(ctx: &egui::Context, platform: Arc<dyn Platform>, args: &Args) -> State {
        let (font, mut status) = match Font::load() {
            Ok(f) => (Some(Arc::new(f)), String::new()),
            Err(e) => (None, e),
        };
        let ffmpeg = platform.ffmpeg();
        if ffmpeg.is_none() && status.is_empty() {
            status = "ffmpeg not found. Install it with: winget install Gyan.FFmpeg".into();
        }
        let data_dir = platform.data_dir();
        let prefs = Prefs::load(data_dir.as_ref().map(|d| d.join("prefs.json")));
        let ai_path = data_dir.as_ref().map(|d| d.join("ai.json"));
        let lib = library::LibState::new(data_dir);
        let project = Project::default();
        let (tx, rx) = channel();
        let mut st = State {
            ctx: ctx.clone(),
            platform,
            picking: None,
            saved: project.clone(),
            hist: History::new(&project),
            tl: Arc::new(project.timeline()),
            tl_key: tl_key(&project),
            project,
            path: None,
            discrete: false,
            quality: Quality::ALL[prefs.quality.min(2)],
            prefs,
            font,
            prepared: HashSet::new(),
            ffmpeg,
            beats: Arc::new(Vec::new()),
            song: None,
            song_key: None,
            analyzing: None,
            media: Arc::new(Media::default()),
            media_key: (Vec::new(), false),
            photos_loading: false,
            stepper: Stepper::default(),
            preview: Previewer::spawn(ctx.clone()),
            texture: None,
            playing: false,
            loop_on: false,
            mute_preview: false,
            pos: 0.0,
            play_started: Instant::now(),
            t_origin: 0.0,
            last_frame: Instant::now(),
            boot: Instant::now(),
            resume_after_scrub: false,
            audio: None,
            sink: None,
            tap: None,
            auto_tab: true,
            lyrics_lookup: None,
            lyrics_match: None,
            lyrics_choice: 0,
            lyrics_link: String::new(),
            lyrics_source_start_s: 0.0,
            lyrics_lookup_notice: String::new(),
            sel_line: None,
            sel_layer: None,
            layer_drag: None,
            sel_key: None,
            key_drag: None,
            lyric_drag: None,
            sel_media: None,
            media_drag: None,
            snap_beats: false,
            last_param: None,
            hidden_photos: None,
            photo_thumbs: (0, Vec::new()),
            preset_thumbs: (0, Vec::new()),
            tl_view: None,
            tl_vscroll: 0.0,
            queue: Queue::default(),
            cover_tex: None,
            cover_key: None,
            ai: ai_path.as_deref().map_or_else(ai::Config::default, ai::Config::load_from),
            ai_path,
            ai_models: Vec::new(),
            ai_busy: false,
            status,
            tx,
            rx,
            confirm: None,
            allow_close: false,
            show_keys: false,
            show_about: false,
            title: String::new(),
            focus_tab: args.panel.as_deref().and_then(Tab::parse),
            lib,
        };
        match &args.open {
            Some(p) => st.open_path(p.clone()),
            None => st.new_project(),
        }
        st.lib_start();
        if let Some(n) = args.select_line {
            st.sel_line = Some(n.saturating_sub(1));
        }
        if let Some(n) = args.select_layer {
            st.sel_layer = Some(n.saturating_sub(1)).filter(|&i| i < st.project.layers.len());
        }
        if let Some(s) = args.seek_s {
            st.seek(s * 1000.0);
        }
        st
    }

    // ---- time ----

    /// First and last moment of the video, in timeline ms (same as the export).
    pub fn span(&self) -> (f64, f64) {
        let (s, e) = export::video_span(&self.project, &self.tl);
        (s, e.max(s + 1000.0))
    }

    fn editor_span(&self) -> (f64, f64) {
        let (start, end) = self.span();
        let audio_end = self.audio_clip().map_or(end, |c| start + c.end_s() * 1000.0);
        (start, end.max(audio_end))
    }

    /// Timestamp in the lyric source (seconds), independent of audio clip placement.
    fn song_s(&self, t: f64) -> f64 {
        self.project.offset_s + (t - self.project.video_start(&self.tl)) / 1000.0
    }

    fn song_t(&self, s: f64) -> f64 {
        self.project.video_start(&self.tl) + (s - self.project.offset_s) * 1000.0
    }

    pub fn now_t(&self) -> f64 {
        if self.playing { self.t_origin + self.play_started.elapsed().as_secs_f64() * 1000.0 } else { self.pos }
    }

    /// The analysed song, if it is the project's song.
    fn song_info(&self) -> Option<&SongState> {
        self.song.as_ref().filter(|s| Some(&s.path) == self.project.song.as_ref())
    }

    fn audio_clip(&self) -> Option<SongClip> {
        self.project.audio_clip(self.song_info()?.duration_s)
    }

    fn select_media(&mut self, clip: timeline::MediaClip) {
        self.sel_line = None;
        self.sel_key = None;
        if let timeline::MediaClip::Layer(i) = clip {
            self.sel_media = None;
            self.sel_layer = Some(i);
            self.focus_tab = Some(Tab::Layers);
        } else {
            self.sel_media = Some(clip);
        }
    }

    fn set_audio_clip(&mut self, clip: SongClip, discrete: bool) {
        self.pause_playback();
        self.project.song_clip = Some(clip);
        self.discrete |= discrete;
    }

    fn settle_camera(&mut self) {
        let Some(font) = &self.font else { return };
        let r = self.project.resolve(self.pos);
        let scene = Scene {
            tl: &self.tl,
            look: &r.look,
            fx: &r.fx,
            lines: &self.project.lines,
            beats: &self.beats,
            media: &self.media,
            photo_clips: Some((&self.project.photo_clips, self.project.video_start(&self.tl))),
            layers: &self.project.layers,
        };
        self.stepper.settle(font, &scene, self.pos, r.cam);
    }

    // ---- playback ----

    fn start_audio(&mut self, at_s: f64, to_s: f64, delay_s: f64) -> bool {
        let Some(wav) = self.song_info().filter(|s| at_s < s.duration_s).map(|s| s.wav.clone()) else { return false };
        if self.audio.is_none() {
            match OutputStream::try_default() {
                Ok(a) => self.audio = Some(a),
                Err(e) => {
                    self.status = format!("No audio output: {e}");
                    return false;
                }
            }
        }
        let handle = &self.audio.as_ref().unwrap().1;
        let file = match std::fs::File::open(&wav) {
            Ok(f) => f,
            Err(e) => {
                self.status = e.to_string();
                return false;
            }
        };
        match (Sink::try_new(handle), rodio::Decoder::new(std::io::BufReader::new(file))) {
            (Ok(sink), Ok(mut dec)) => {
                let at = Duration::from_secs_f64(at_s.max(0.0));
                let duration = Duration::from_secs_f64(to_s - at_s);
                let delay = Duration::from_secs_f64(delay_s);
                // seeking jumps straight there; skip_duration decodes everything before it
                match dec.try_seek(at) {
                    Ok(()) => sink.append(dec.take_duration(duration).delay(delay)),
                    Err(_) => sink.append(dec.skip_duration(at).take_duration(duration).delay(delay)),
                }
                sink.set_volume(self.project.audio.volume / 100.0);
                self.sink = Some(sink);
                true
            }
            _ => {
                self.status = "Could not play the song preview.".into();
                false
            }
        }
    }

    fn stop_audio(&mut self) {
        if let Some(s) = self.sink.take() {
            s.stop();
        }
    }

    /// Preview volume at timeline time `t`: the song volume and the export's fades (EQ and normalize are
    /// export-only).
    fn preview_gain(&self, t: f64) -> f32 {
        let a = &self.project.audio;
        let (start, end) = self.span();
        let (fade_in, fade_out) = a.fades(self.project.look.fade);
        a.volume / 100.0 * lyricom::audio::fade_gain((t - start) / 1000.0, (end - start) / 1000.0, fade_in, fade_out)
    }

    /// Song second under the playhead, when it is inside the audio clip.
    fn playhead_song_s(&self) -> Option<f64> {
        let c = self.audio_clip()?;
        let s = c.in_s + (self.now_t() - self.project.video_start(&self.tl)) / 1000.0 - c.start_s;
        (c.in_s..=c.out_s).contains(&s).then_some(s)
    }

    /// Adds a beat mark at the playhead, or removes the beat that is there (B, or the beat button).
    pub fn toggle_beat_mark(&mut self) {
        let (Some(s), Some(song)) = (self.playhead_song_s(), self.song_info()) else {
            self.status = "Move the playhead over the song to mark a beat.".into();
            return;
        };
        let detected = song.onsets.clone();
        let added = self.project.audio.toggle_beat(&detected, s);
        self.discrete = true;
        self.status = format!("Beat {} at {}", if added { "added" } else { "removed" }, fmt_time(s * 1000.0));
    }

    /// Hand-placed beats and hidden detected beats, for the panels.
    pub fn beat_mark_counts(&self) -> (usize, usize) {
        (self.project.audio.beats_manual.len(), self.project.audio.beats_hidden.len())
    }

    pub fn clear_beat_marks(&mut self) {
        self.project.audio.beats_manual.clear();
        self.project.audio.beats_hidden.clear();
        self.discrete = true;
    }

    /// Keeps the export estimate current (call while the export settings are shown) and returns the line to
    /// show plus whether the free space looks too small.
    pub fn export_estimate(&mut self) -> Option<(String, bool)> {
        let font = self.font.clone()?;
        let mut p = self.project.clone();
        p.export.frame_ms = 0.0;
        let beats = self.beats.clone();
        let busy = self.queue.active();
        self.queue.estimate.update(&p, &font, &self.media, &beats, self.ffmpeg.as_deref(), busy);
        match &self.queue.estimate.last {
            Some(Ok(e)) => {
                let dir = match (&self.queue.out, self.project_dir()) {
                    (Some(o), _) => o.parent().map(PathBuf::from),
                    (None, Some(d)) => Some(d),
                    (None, None) => self.platform.data_dir().or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from)),
                };
                Some(queue::estimate_line(e, dir.as_deref().and_then(export::free_space)))
            }
            Some(Err(e)) => Some((format!("No estimate: {e}"), false)),
            None => self.queue.estimate.pending().then(|| ("Estimating\u{2026}".to_string(), false)),
        }
    }

    fn play(&mut self) {
        if self.tap.is_some() || self.font.is_none() {
            return;
        }
        let (start, end) = self.editor_span();
        if self.pos >= end - 50.0 || self.pos < start {
            self.pos = start;
        }
        self.settle_camera();
        self.playing = true;
        self.t_origin = self.pos;
        if let Some(c) = self.audio_clip().filter(|_| !self.mute_preview) {
            let elapsed = (self.pos - start) / 1000.0 - c.start_s;
            let at = c.in_s + elapsed.max(0.0);
            if at < c.out_s {
                self.start_audio(at, c.out_s, (-elapsed).max(0.0));
            }
        }
        self.play_started = Instant::now();
        self.last_frame = Instant::now();
    }

    fn pause_playback(&mut self) {
        if self.playing {
            self.pos = self.now_t();
        }
        self.playing = false;
        self.stop_audio();
        self.preview.dirty = true;
    }

    pub fn toggle_play(&mut self) {
        if self.playing { self.pause_playback() } else { self.play() }
    }

    pub fn seek(&mut self, t: f64) {
        let (start, end) = self.editor_span();
        let was = self.playing;
        self.pause_playback();
        self.pos = t.clamp(start, end);
        self.settle_camera();
        if was {
            self.play();
        }
    }

    /// Jumps the playhead to the previous / next lyric start (or the ends of the video).
    pub fn jump_line(&mut self, forward: bool) {
        let (start, end) = self.editor_span();
        let now = self.now_t();
        let starts = self.tl.cues.iter().map(|&i| self.tl.line_starts[i]);
        let t = if forward {
            starts.filter(|&t| t > now + 1.0).fold(end, f64::min)
        } else {
            starts.filter(|&t| t < now - 250.0).fold(start, f64::max)
        };
        self.seek(t);
    }

    // ---- tap sync ----

    fn start_tap(&mut self) {
        let Some(clip) = self.audio_clip() else {
            self.status = "Tap sync needs an audio clip with a playable trim range.".into();
            return;
        };
        self.pause_playback();
        let orig = sync::source_lines(&self.project.src);
        let lines: Vec<String> = orig.iter().map(|l| convert::strip_stamp(l).to_string()).collect();
        let targets = self.project.timeline().cues;
        if targets.is_empty() {
            self.status = "Nothing to sync: paste some lyrics first.".into();
            return;
        }
        if self.start_audio(clip.in_s, clip.out_s, 0.0) {
            self.tap = Some(Tap { orig, lines, targets, idx: 0, stamps: HashMap::new(), started: Instant::now(), clip });
        }
    }

    fn tap_now(&mut self) {
        let offset = self.project.offset_s;
        let Some(t) = &mut self.tap else { return };
        t.stamps.insert(t.targets[t.idx], offset + t.clip.start_s + t.started.elapsed().as_secs_f64());
        t.idx += 1;
        if t.idx >= t.targets.len() {
            self.finish_tap();
        }
    }

    fn finish_tap(&mut self) {
        let Some(t) = self.tap.take() else { return };
        self.stop_audio();
        if t.stamps.is_empty() {
            self.status = "Tap sync stopped; nothing changed.".into();
            return;
        }
        let last_index = t.targets[t.idx - 1];
        let last_tap = t.stamps[&last_index];
        self.project.src = t
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| match t.stamps.get(&i) {
                Some(s) => convert::fmt_stamp(*s) + l,
                None if i > last_index && sync::stamp(&t.orig[i]).is_some_and(|s| s < last_tap) => l.clone(),
                None => t.orig[i].clone(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.discrete = true;
        self.status = format!("Synced {} lines. Press Play to check.", t.stamps.len());
    }

    fn lyrics_to_code(&mut self) {
        if self.tap.is_some() {
            return;
        }
        self.project.src = convert::lyrics_to_code(&self.project.src);
        self.discrete = true;
        self.status = "Lyrics converted to code.".into();
    }

    fn clear_times(&mut self) {
        if self.tap.is_some() {
            return;
        }
        let lines = sync::source_lines(&self.project.src);
        self.project.src = lines.iter().map(|l| convert::strip_stamp(l)).collect::<Vec<_>>().join("\n");
        self.discrete = true;
    }

    fn import_lyrics(&mut self) {
        self.request(Pending::Lyrics, PickKind::Lyrics);
    }

    fn read_lyrics(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => {
                self.replace_lyrics(text.trim_start_matches('\u{feff}').into());
                self.status = format!("Imported {}.", path.file_name().unwrap_or_default().to_string_lossy());
            }
            Ok(_) => self.status = "The lyrics file is empty.".into(),
            Err(e) => self.status = format!("Could not read the lyrics file: {e}"),
        }
    }

    fn replace_lyrics(&mut self, text: String) {
        self.project.src = convert::normalize_lrc(&text);
        self.project.lines.clear();
        self.sel_line = None;
        self.lyric_drag = None;
        self.tl_view = None;
        self.discrete = true;
    }

    fn estimate_times(&mut self) {
        let Some(clip) = self.audio_clip() else { return };
        let mut lines = sync::source_lines(&self.project.src);
        let beats: Vec<_> = self.beats.iter().map(|&t| self.song_s(t)).collect();
        let offset = self.project.offset_s;
        let n = sync::estimate(&mut lines, &self.project.timeline().cues, &beats, offset + clip.start_s, offset + clip.end_s());
        if n > 0 {
            self.project.src = lines.join("\n");
            self.discrete = true;
            self.status = format!("Estimated {n} lyric starts. Play the song to check them.");
        } else {
            self.status = "No untimed lines with room for a timestamp.".into();
        }
    }

    fn lyrics_query(&self) -> Option<LyricsQuery> {
        let title = self.project.look.title.trim();
        let artist = self.project.look.artist.trim();
        let link = if self.lyrics_link.trim().is_empty() { None } else { Some(TrackLink::parse(&self.lyrics_link).ok()?) };
        (!title.is_empty() || link.is_some()).then(|| LyricsQuery {
            title: title.into(),
            artist: artist.into(),
            duration: self.song_info().map(|s| s.duration_s),
            link,
        })
    }

    fn find_lyrics(&mut self) {
        if !self.lyrics_link.trim().is_empty()
            && let Err(e) = TrackLink::parse(&self.lyrics_link)
        {
            self.lyrics_lookup_notice = e;
            return;
        }
        let Some(query) = self.lyrics_query().filter(|_| self.lyrics_lookup.is_none()) else { return };
        let (tx, rx) = channel();
        let task = query.clone();
        std::thread::spawn(move || {
            let _ = tx.send(task.fetch());
        });
        self.lyrics_match = None;
        self.lyrics_choice = 0;
        self.lyrics_source_start_s = 0.0;
        self.lyrics_lookup_notice.clear();
        self.lyrics_lookup = Some((query, rx));
        self.status = "Looking for synced lyrics…".into();
    }

    fn apply_lyrics_match(&mut self) {
        let Some((query, results)) = &self.lyrics_match else { return };
        if self.lyrics_query().as_ref() != Some(query) {
            return;
        }
        let Some(result) = results.get(self.lyrics_choice) else { return };
        let Some(lrc) = &result.synced_lyrics else { return };
        let lyrics = if let Some(clip) = self.audio_clip() {
            sync::fit_lyrics(lrc, clip, self.lyrics_source_start_s, self.project.offset_s)
        } else if self.song_info().is_some() {
            self.lyrics_lookup_notice = "Adjust the audio trim before applying lyrics.".into();
            return;
        } else {
            lrc.clone()
        };
        if lyrics.trim().is_empty() {
            self.lyrics_lookup_notice =
                "No lyric starts fall inside this cut. Check where the local file starts in the reference recording.".into();
            return;
        }
        if query.link.is_some() || self.project.look.artist.trim().is_empty() {
            self.project.look.title = result.track_name.clone();
            self.project.look.artist = result.artist_name.clone();
        }
        self.lyrics_match = None;
        self.lyrics_lookup_notice = "Synced lyrics applied. Play the clip to verify the timing.".into();
        self.replace_lyrics(lyrics);
        self.status = "Imported synced lyrics from LRCLIB.".into();
    }

    fn cue_bounds(&self, i: usize) -> Option<(f64, f64, f64)> {
        let n = self.tl.cues.binary_search(&i).ok()?;
        let now = self.song_s(self.tl.line_starts[i]);
        let lo = n.checked_sub(1).map_or(self.project.offset_s, |k| self.song_s(self.tl.line_starts[self.tl.cues[k]]));
        let hi = self.tl.cues.get(n + 1).map_or_else(|| self.song_s(self.editor_span().1), |&k| self.song_s(self.tl.line_starts[k]));
        let limit = lyricom::timeline::MAX_STAMP_S;
        let centis = |s: f64| (s.clamp(0.0, limit) * 100.0).round() / 100.0;
        Some((centis(now), centis(lo.min(now)), centis(hi.max(now))))
    }

    fn move_cue(&mut self, i: usize, proposed: f64, discrete: bool) {
        if self.project.src != self.tl_key.0 {
            self.refresh();
        }
        let Some((now, lo, hi)) = self.cue_bounds(i) else { return };
        let time = (proposed.clamp(lo, hi) * 100.0).round() / 100.0;
        let mut lines = sync::source_lines(&self.project.src);
        if time == now && sync::stamp(&lines[i]).is_some() {
            return;
        }
        self.pause_playback();
        let audio_pos = self.song_s(self.pos);
        // Anchor the other cues to their current times so one move cannot retime the rest.
        for &k in &self.tl.cues {
            if k == i || sync::stamp(&lines[k]).is_none() {
                let s = if k == i { time } else { self.song_s(self.tl.line_starts[k]).min(lyricom::timeline::MAX_STAMP_S) };
                sync::set_stamp(&mut lines[k], s);
            }
        }
        self.project.src = lines.join("\n");
        self.discrete |= discrete;
        self.refresh();
        self.seek(self.song_t(audio_pos));
    }

    // ---- files ----

    fn load_project(&mut self, p: Project, path: Option<PathBuf>) {
        self.pause_playback();
        self.finish_tap();
        self.cancel_project_autosync();
        self.project = p;
        self.saved = self.project.clone();
        self.hist.reset(&self.project);
        self.path = path;
        self.sel_line = None;
        self.sel_layer = None;
        self.sel_key = None;
        self.key_drag = None;
        self.lyric_drag = None;
        self.sel_media = None;
        self.media_drag = None;
        self.lyrics_lookup = None;
        self.lyrics_match = None;
        self.lyrics_link.clear();
        self.lyrics_lookup_notice.clear();
        self.tl_view = None;
        self.tl_vscroll = 0.0;
        self.refresh();
        self.pos = self.span().0;
        self.settle_camera();
        let path = self.path.clone();
        self.lib_bind(path.as_deref());
    }

    fn new_project(&mut self) {
        let mut p = Project::default();
        p.look.watermark = self.prefs.watermark.clone();
        if let Some(f) = &self.prefs.file_name {
            p.look.file_name = f.clone();
        }
        self.load_project(p, None);
        self.status = "New project.".into();
    }

    fn open_path(&mut self, path: PathBuf) {
        match Project::load(&path) {
            Ok(p) => {
                self.load_project(p, Some(path.clone()));
                // library projects are listed on the home screen instead
                if !self.is_lib_file(&path) {
                    self.prefs.push_recent(&path);
                    self.prefs.save();
                }
                self.status = format!("Opened {}", path.display());
            }
            Err(e) => self.status = e,
        }
    }

    /// Folder of the open project, where dialogs start.
    fn project_dir(&self) -> Option<PathBuf> {
        self.path.as_ref().filter(|p| !self.is_lib_file(p)).and_then(|p| p.parent()).map(PathBuf::from)
    }

    /// Opens a file picker whose answer goes to `pending` (see `picked`). Ignored while one is open.
    fn request(&mut self, pending: Pending, kind: PickKind) {
        if self.picking.is_some() {
            return;
        }
        self.picking = Some(pending);
        self.platform.pick(kind);
    }

    fn picked(&mut self, pending: Pending, paths: Vec<PathBuf>) {
        let first = paths.first().cloned();
        match (pending, first) {
            (Pending::Photos, Some(_)) => {
                self.project.photos.extend(paths);
                self.discrete = true;
            }
            (Pending::Song, Some(p)) => self.set_song(p),
            (Pending::Lyrics, Some(p)) => self.read_lyrics(p),
            (Pending::Open, Some(p)) => self.open_path(p),
            (Pending::SaveAs(after), Some(p)) => {
                if self.save_to(p)
                    && let Some(after) = after
                {
                    self.run_after(after);
                }
            }
            (Pending::Covers, Some(dir)) => self.write_covers(&dir),
            (Pending::Backup(id), Some(dir)) => self.write_backup(id, dir),
            (Pending::Restore, Some(zip)) => self.read_backup(zip),
            (Pending::Output { fmt, name, add }, Some(p)) => {
                let out = if fmt.is_sequence() { p.join(format!("{name}-frames")) } else { p };
                self.queue.out = Some(out);
                self.queue.out_fmt = Some(fmt);
                if add {
                    self.add_to_queue();
                }
            }
            _ => {}
        }
    }

    fn open_dialog(&mut self) {
        self.request(Pending::Open, PickKind::OpenProject { dir: self.project_dir() });
    }

    fn save(&mut self) {
        self.save_then(None);
    }

    /// Saves (asking where when the project has no file yet), then runs `after` if that worked.
    fn save_then(&mut self, after: Option<After>) {
        match self.path.clone() {
            Some(p) => {
                if self.save_to(p)
                    && let Some(after) = after
                {
                    self.run_after(after);
                }
            }
            // a project without a file is saved into the library (asked where when there is none)
            None => match self.lib_save_target() {
                Some(p) => {
                    if self.save_to(p)
                        && let Some(after) = after
                    {
                        self.run_after(after);
                    }
                }
                None => self.save_as_then(after),
            },
        }
    }

    fn save_as(&mut self) {
        self.save_as_then(None);
    }

    fn save_as_then(&mut self, after: Option<After>) {
        let name = format!("{}.{}", export::slug(&self.project.look.title), project::EXT);
        self.request(Pending::SaveAs(after), PickKind::SaveProject { dir: self.project_dir(), name });
    }

    fn save_to(&mut self, mut path: PathBuf) -> bool {
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(project::EXT)) {
            path.set_extension(project::EXT);
        }
        // into the library: the entry's own write (media copies, version, thumbnail); elsewhere:
        // the file, and the library copy of a bound project follows
        let in_lib = self.is_lib_file(&path);
        let res = if in_lib {
            self.lib_save()
        } else {
            self.project.save(&path).map(|()| {
                let _ = self.lib_save();
            })
        };
        match res {
            Ok(()) => {
                self.saved = self.project.clone();
                if in_lib {
                    self.status = format!(
                        "Saved {}",
                        if self.project.look.title.trim().is_empty() { "Untitled" } else { self.project.look.title.trim() }
                    );
                } else {
                    self.prefs.push_recent(&path);
                    self.prefs.save();
                    self.status = format!("Saved {}", path.display());
                }
                self.path = Some(path);
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    fn dirty(&self) -> bool {
        self.project != self.saved
    }

    /// Runs `after`, first asking about unsaved changes (and, for Exit, a running render).
    fn guard(&mut self, after: After) {
        if self.dirty() || (matches!(after, After::Exit) && self.queue.active()) {
            self.confirm = Some(after)
        } else {
            self.run_after(after)
        }
    }

    fn run_after(&mut self, after: After) {
        match after {
            After::New => self.new_project(),
            After::Open(Some(p)) => self.open_path(p),
            After::Open(None) => self.open_dialog(),
            After::Exit => {
                self.queue.cancel_all();
                self.allow_close = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            After::Home => self.go_home(),
        }
    }

    fn import_song(&mut self) {
        self.request(Pending::Song, PickKind::Song);
    }

    fn set_song(&mut self, path: PathBuf) {
        let old = Project::create(None, self.project.song.clone(), None, None, None);
        let named = Project::create(None, Some(path.clone()), None, None, None);
        if self.project.look.title.is_empty() || self.project.look.title == old.look.title {
            self.project.look.title = named.look.title;
        }
        if self.project.look.artist.is_empty() || self.project.look.artist == old.look.artist {
            self.project.look.artist = named.look.artist;
        }
        if self.project.song.as_ref() != Some(&path) {
            self.project.song_clip = None;
        }
        self.project.song = Some(path);
        self.lyrics_match = None;
        self.lyrics_lookup = None;
        self.lyrics_lookup_notice.clear();
        self.tl_view = None;
        self.discrete = true;
    }

    fn add_photos(&mut self) {
        self.request(Pending::Photos, PickKind::Photos);
    }

    fn cover_sizes(&self) -> Vec<lyricom::cover::Size> {
        lyricom::cover::Size::ALL.into_iter().zip(self.project.cover.sizes).filter(|(_, on)| *on).map(|(s, _)| s).collect()
    }

    fn save_covers(&mut self) {
        if self.font.is_none() {
            return;
        }
        if self.cover_sizes().is_empty() {
            self.status = "Tick at least one cover size.".into();
            return;
        }
        self.request(Pending::Covers, PickKind::Folder { dir: None, title: "Folder for the cover images".into() });
    }

    fn write_covers(&mut self, dir: &std::path::Path) {
        let Some(font) = self.font.clone() else { return };
        let sizes = self.cover_sizes();
        if sizes.is_empty() {
            self.status = "Tick at least one cover size.".into();
            return;
        }
        self.status = match export::save_covers(&self.project, &font, dir, &sizes) {
            Ok(files) => {
                // the desktop keeps them where they are; Android copies them into the gallery
                let saved: Result<Vec<PathBuf>, String> = files.iter().map(|f| self.platform.save_to_gallery(f)).collect();
                let names: Vec<String> = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
                let gallery = saved.as_ref().map_or(0, |s| s.iter().zip(&files).filter(|(s, f)| s != f).count());
                if let Err(e) = saved {
                    format!("Could not save the covers to the gallery: {e}")
                } else if gallery > 0 {
                    format!("Saved {gallery} cover image(s) to the gallery.")
                } else {
                    format!("Saved to {}: {}", dir.display(), names.join(", "))
                }
            }
            Err(e) => e,
        };
    }

    fn save_ai(&self) {
        if let Some(p) = &self.ai_path {
            self.ai.save_to(p);
        }
    }

    fn ai_fetch_models(&mut self) {
        self.save_ai();
        let (cfg, tx) = (self.ai.clone(), self.tx.clone());
        self.ai_busy = true;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Models(ai::list_models(&cfg)));
        });
    }

    fn ai_write_cover(&mut self) {
        self.save_ai();
        let (cfg, tx) = (self.ai.clone(), self.tx.clone());
        let code: String = self.tl.text.iter().collect();
        let (title, artist) = (self.project.look.title.clone(), self.project.look.artist.clone());
        self.ai_busy = true;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Cover(ai::cover_text(&cfg, &code, &title, &artist)));
        });
    }

    // ---- keyframes ----

    pub fn track_of(&self, p: Param) -> Option<usize> {
        self.project.keys.iter().position(|tr| tr.param == p)
    }

    pub fn key_mark(&self, p: Param) -> KeyMark {
        let t = self.now_t();
        match self.track_of(p).map(|i| &self.project.keys[i]) {
            Some(tr) if tr.keys.iter().any(|k| (k.t - t).abs() < 1.0) => KeyMark::Here,
            Some(tr) if !tr.keys.is_empty() => KeyMark::Elsewhere,
            _ => KeyMark::None,
        }
    }

    /// Value of `p` at the playhead, after keyframes.
    pub fn value_at(&self, p: Param) -> f32 {
        let r = self.project.resolve(self.now_t());
        p.get(&r.cam, &r.look, &r.fx)
    }

    /// Sets `p` from a control: writes a key at the playhead when animated, else the base value.
    pub fn set_value(&mut self, p: Param, v: f32) {
        match self.track_of(p) {
            Some(i) if !self.project.keys[i].keys.is_empty() => {
                // editing an animated value pauses playback, so the edit lands in one key
                // instead of a new key every frame
                if self.playing {
                    self.pause_playback();
                }
                let (lo, hi) = p.range();
                let (t, before) = (self.now_t(), self.project.keys[i].keys.len());
                let k = self.project.keys[i].set_key(t, v.clamp(lo, hi));
                if self.project.keys[i].keys.len() > before {
                    // a key was inserted: the keys after it moved up one
                    for sel in [&mut self.sel_key, &mut self.key_drag] {
                        if let Some((st, sk)) = sel
                            && *st == i
                            && *sk >= k
                        {
                            *sk += 1;
                        }
                    }
                }
            }
            _ => {
                let pr = &mut self.project;
                p.set(&mut pr.cam, &mut pr.look, &mut pr.fx, v);
            }
        }
        self.preview.dirty = true;
    }

    /// The diamond button: adds a key at the playhead, or removes the one that is there.
    pub fn toggle_key(&mut self, p: Param) {
        let t = self.now_t();
        let v = self.value_at(p);
        let i = match self.track_of(p) {
            Some(i) => i,
            None => {
                self.project.keys.push(Track::new(p));
                self.project.keys.len() - 1
            }
        };
        if let Some(k) = self.project.keys[i].keys.iter().position(|k| (k.t - t).abs() < 1.0) {
            self.remove_key(i, k);
        } else {
            let k = self.project.keys[i].set_key(t, v);
            self.sel_key = Some((i, k));
            self.key_drag = None;
        }
        self.discrete = true;
    }

    /// Removes a key; when it was the track's last one the track goes too and its value stays as the base.
    pub fn remove_key(&mut self, ti: usize, ki: usize) {
        let Some(tr) = self.project.keys.get_mut(ti) else { return };
        let removed = tr.remove_key(ki);
        if tr.keys.is_empty() {
            let p = tr.param;
            self.project.keys.remove(ti);
            if let Some(k) = removed {
                let pr = &mut self.project;
                p.set(&mut pr.cam, &mut pr.look, &mut pr.fx, k.v);
            }
        }
        self.sel_key = None;
        self.key_drag = None;
        self.discrete = true;
    }

    // ---- derived state ----

    /// Brings everything computed from the project up to date after it changed.
    fn refresh(&mut self) {
        let key = tl_key(&self.project);
        if key != self.tl_key {
            self.tl = Arc::new(self.project.timeline());
            self.tl_key = key;
        }
        if let Some(font) = &mut self.font {
            let spec = self.project.cover_spec();
            let prepared = &mut self.prepared;
            let missing: Vec<char> = self
                .tl
                .text
                .iter()
                .copied()
                .chain(self.project.look.chars())
                .chain(self.project.layers.iter().flat_map(|layer| layer.chars()))
                .chain(spec.chars())
                .filter(|c| prepared.insert(*c))
                .collect();
            if !missing.is_empty() {
                Arc::make_mut(font).prepare(missing.into_iter());
            }
        }
        let beats = match self.song_info() {
            Some(s) => self.project.audio_beats(&self.tl, &s.onsets),
            None => Vec::new(),
        };
        if *self.beats != beats {
            self.beats = Arc::new(beats);
        }

        let mk = (self.project.photos.clone(), self.project.photo_gray);
        if mk != self.media_key {
            self.media_key = mk.clone();
            self.photos_loading = true;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let (m, errs) = Media::load(&mk.0, mk.1);
                let _ = tx.send(Msg::Photos(mk, m, errs));
            });
        }

        if self.project.song != self.song_key {
            self.song_key = self.project.song.clone();
            self.pause_playback();
            self.analyzing = None;
            if let Some(song) = self.project.song.clone().filter(|p| self.song.as_ref().is_none_or(|s| &s.path != p)) {
                match self.ffmpeg.clone() {
                    Some(ff) => {
                        self.analyzing = Some(song.clone());
                        self.status = "Loading song...".into();
                        let tx = self.tx.clone();
                        std::thread::spawn(move || {
                            let r = export::analyze_song(&ff, &song);
                            let _ = tx.send(Msg::Song(song, r));
                        });
                    }
                    None => self.status = "ffmpeg is needed to load songs. Install it with: winget install Gyan.FFmpeg".into(),
                }
            }
        }

        if self.sel_line.is_some_and(|i| i >= self.tl.lines.len()) {
            self.sel_line = None;
        }
        if matches!(self.sel_media, Some(timeline::MediaClip::Photo(i)) if i >= self.project.photos.len()) {
            self.sel_media = None;
        }
        if self.sel_layer.is_some_and(|i| i >= self.project.layers.len()) {
            self.sel_layer = None;
            self.layer_drag = None;
        }
        let bad_key = |s: Option<(usize, usize)>| s.is_some_and(|(t, k)| self.project.keys.get(t).is_none_or(|tr| k >= tr.keys.len()));
        if bad_key(self.sel_key) {
            self.sel_key = None;
        }
        if bad_key(self.key_drag) {
            self.key_drag = None;
        }
        if !self.playing {
            let (s, e) = self.editor_span();
            self.pos = self.pos.clamp(s, e);
            self.settle_camera();
        }
        self.preview.dirty = true;
    }

    fn poll(&mut self) {
        if self.picking.is_some()
            && let Some(paths) = self.platform.poll_pick()
            && let Some(pending) = self.picking.take()
        {
            self.picked(pending, paths);
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Song(path, r) => {
                    if self.analyzing.as_ref() == Some(&path) {
                        self.analyzing = None;
                    }
                    if self.project.song.as_ref() != Some(&path) {
                        continue;
                    }
                    match r {
                        Ok(info) => {
                            self.status = format!("Song loaded: {} beats found.", info.onsets_s.len());
                            self.song = Some(SongState {
                                path,
                                wav: info.wav,
                                peaks: info.peaks,
                                onsets: info.onsets_s,
                                duration_s: info.duration_s,
                            });
                            self.refresh();
                        }
                        Err(e) => self.status = e,
                    }
                }
                Msg::Photos(key, m, errs) => {
                    if key != self.media_key {
                        continue;
                    }
                    self.photos_loading = false;
                    self.media = Arc::new(m);
                    self.preview.dirty = true;
                    if !errs.is_empty() {
                        self.status = format!("Could not open: {}", errs.join("; "));
                    }
                }
                Msg::Models(Ok(models)) => {
                    self.ai_busy = false;
                    if !models.contains(&self.ai.model)
                        && let Some(m) = models.first()
                    {
                        self.ai.model = m.clone();
                    }
                    self.status = format!("{} models available.", models.len());
                    self.ai_models = models;
                    self.save_ai();
                }
                Msg::Cover(Ok(c)) => {
                    self.ai_busy = false;
                    if !c.title.is_empty() {
                        self.project.look.title = c.title;
                    }
                    self.project.cover.hook = c.hook;
                    self.project.cover.line = c.line;
                    if !c.caption.is_empty() {
                        self.project.cover.caption = c.caption;
                    }
                    self.discrete = true;
                    self.status = "AI filled the cover. Edit anything, then Save cover images.".into();
                }
                Msg::Lib(m) => self.lib_msg(m),
                Msg::Models(Err(e)) | Msg::Cover(Err(e)) => {
                    self.ai_busy = false;
                    self.status = e;
                }
            }
        }
        if let Some((query, rx)) = &self.lyrics_lookup {
            match rx.try_recv() {
                Ok(result) => {
                    if self.lyrics_query().as_ref() == Some(query) {
                        match result {
                            Ok(results) if !results.is_empty() => {
                                self.lyrics_match = Some((query.clone(), results));
                                self.status = "Found synced lyrics. Review the match in Lyrics.".into();
                            }
                            Ok(_) => {
                                self.lyrics_lookup_notice =
                                    "No timed lyrics found. Try the song title without tags, or import an LRC file.".into()
                            }
                            Err(e) => self.lyrics_lookup_notice = e,
                        }
                    }
                    self.lyrics_lookup = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.lyrics_lookup = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(t) = &self.tap
            && t.started.elapsed().as_secs_f64() >= t.clip.out_s - t.clip.in_s
        {
            self.finish_tap();
        }
    }

    // ---- preview ----

    fn step_preview(&mut self) {
        if let Some((buf, size)) = self.preview.take() {
            let img = egui::ColorImage::from_rgba_premultiplied(size, &buf);
            match &mut self.texture {
                Some(tex) => tex.set(img, egui::TextureOptions::LINEAR),
                None => self.texture = Some(self.ctx.load_texture("preview", img, egui::TextureOptions::LINEAR)),
            }
        }
        let now = Instant::now();
        let dt = if self.playing { now.duration_since(self.last_frame).as_secs_f32().min(0.05) } else { 0.0 };
        self.last_frame = now;
        let (start, end) = self.editor_span();
        if self.playing && self.now_t() > end {
            if self.loop_on {
                self.pause_playback();
                self.pos = start;
                self.play();
            } else {
                self.pause_playback();
                self.pos = end;
            }
        }
        let t = self.now_t();
        let Some(font) = &self.font else { return };
        let r = self.project.resolve(t);
        let blink = self.boot.elapsed().as_secs_f64() * 1000.0;
        // the fade only shows while playing; a paused frame should stay readable
        let render_end = self.span().1;
        let fade = if self.playing && t <= render_end { r.look.fade_at(t, start, render_end) } else { 1.0 };
        let scene = Scene {
            tl: &self.tl,
            look: &r.look,
            fx: &r.fx,
            lines: &self.project.lines,
            beats: &self.beats,
            media: &self.media,
            photo_clips: Some((&self.project.photo_clips, self.project.video_start(&self.tl))),
            layers: &self.project.layers,
        };
        let params = self.stepper.step(font, &scene, t, dt, true, r.cam, blink).with_fade(fade);
        if self.playing
            && let Some(sink) = &self.sink
        {
            sink.set_volume(self.preview_gain(t));
        }
        if self.preview.busy || (!self.preview.dirty && self.preview.last == Some(params)) {
            return;
        }
        self.preview.submit(preview::Job {
            font: font.clone(),
            tl: self.tl.clone(),
            look: r.look,
            fx: r.fx,
            lines: self.project.lines.clone(),
            beats: self.beats.clone(),
            media: self.media.clone(),
            photo_clips: self.project.photo_clips.clone(),
            layers: self.project.layers.clone(),
            video_start: self.project.video_start(&self.tl),
            params,
            scale: self.quality.scale(),
        });
    }

    // ---- keyboard ----

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.memory(|m| m.focused().is_some());
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        let (cmd, cmd_shift) = (Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT);

        if self.tap.is_some() {
            if pressed(Modifiers::NONE, Key::Space) {
                self.tap_now();
            }
            if pressed(Modifiers::NONE, Key::Escape) {
                self.finish_tap();
            }
            return;
        }
        if self.confirm.is_some() {
            return;
        }
        if pressed(cmd_shift, Key::S) {
            self.save_as();
        } else if pressed(cmd, Key::S) {
            self.save();
        }
        if pressed(cmd, Key::N) {
            self.guard(After::New);
        }
        if pressed(cmd, Key::O) {
            self.guard(After::Open(None));
        }
        if pressed(cmd, Key::M) {
            self.add_to_queue();
        }
        if !typing {
            if pressed(cmd_shift, Key::Z) || pressed(cmd, Key::Y) {
                self.redo();
            } else if pressed(cmd, Key::Z) {
                self.undo();
            }
            if pressed(Modifiers::NONE, Key::Space) {
                self.toggle_play();
            }
            if pressed(Modifiers::NONE, Key::B) {
                self.toggle_beat_mark();
            }
            for (m, step) in [(Modifiers::SHIFT, 100.0), (Modifiers::NONE, 2000.0)] {
                if pressed(m, Key::ArrowLeft) {
                    self.seek(self.now_t() - step);
                }
                if pressed(m, Key::ArrowRight) {
                    self.seek(self.now_t() + step);
                }
            }
            if (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace))
                && let Some((t, k)) = self.sel_key
            {
                self.remove_key(t, k);
            }
            if pressed(Modifiers::NONE, Key::Escape) {
                self.sel_key = None;
                self.sel_line = None;
                self.sel_layer = None;
                self.layer_drag = None;
                self.lyric_drag = None;
                self.sel_media = None;
                self.media_drag = None;
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        self.hist.can_undo(&self.project)
    }

    pub fn can_redo(&self) -> bool {
        self.hist.can_redo()
    }

    pub fn undo(&mut self) {
        if self.hist.undo(&mut self.project) {
            self.pause_playback();
            self.sel_key = None;
            self.key_drag = None;
            self.lyric_drag = None;
            self.media_drag = None;
            self.layer_drag = None;
            self.status = "Undo".into();
            self.refresh();
        }
    }

    pub fn redo(&mut self) {
        if self.hist.redo(&mut self.project) {
            self.pause_playback();
            self.sel_key = None;
            self.key_drag = None;
            self.lyric_drag = None;
            self.media_drag = None;
            self.layer_drag = None;
            self.status = "Redo".into();
            self.refresh();
        }
    }

    fn add_to_queue(&mut self) {
        let out = match self.queue.out.clone() {
            Some(o) if self.queue.out_fmt == Some(self.project.export.format) => o,
            _ => {
                self.pick_output(true);
                return;
            }
        };
        let media =
            (self.media_key == (self.project.photos.clone(), self.project.photo_gray) && !self.photos_loading).then(|| self.media.clone());
        let beats = self.song_info().is_some().then(|| self.beats.to_vec());
        let mut project = self.project.clone();
        // a still frame is the one at the playhead
        project.export.frame_ms = self.now_t();
        self.queue.add(project, out, media, beats);
        self.queue.out = None;
        self.status = "Added to the render queue.".into();
        self.focus_tab = Some(Tab::Export);
    }

    /// Asks where the render goes: a file, or a folder for a PNG sequence. With `add`, the job
    /// joins the queue once the output is chosen.
    fn pick_output(&mut self, add: bool) {
        let fmt = self.project.export.format;
        let name = export::slug(&self.project.look.title);
        let dir = self.project_dir();
        let kind = if fmt.is_sequence() {
            PickKind::Folder { dir, title: "Folder for the PNG frames".into() }
        } else {
            let ext = fmt.ext();
            PickKind::SaveFile { dir, name: format!("{name}.{ext}"), ext: ext.into() }
        };
        self.request(Pending::Output { fmt, name, add }, kind);
    }

    // ---- frame ----

    /// Call first every frame, before any panel: takes in background results and picker
    /// answers, advances the render queue, handles shortcuts and the preview frame.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.poll();
        if let Some(font) = self.font.clone() {
            self.queue.tick(&font, self.ffmpeg.as_deref());
        }
        self.shortcuts(ctx);
        self.step_preview();
    }

    /// Call last every frame, after the panels: dialogs, undo steps, settings, window title.
    pub fn end_frame(&mut self, ctx: &egui::Context) {
        self.modals(ctx);
        self.after_frame(ctx);
    }

    /// Call when the app closes: stops audio, ends the library session (a normal exit offers no
    /// recovery next time) and deletes the preview WAVs this process decoded (tens of MB each).
    pub fn on_exit(&mut self) {
        self.stop_audio();
        self.lib_end();
        let prefix = format!("lyricom_preview_{}_", std::process::id());
        let Ok(dir) = std::fs::read_dir(self.platform.temp_dir()) else { return };
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(&prefix) && name.ends_with(".wav") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// One line of status: the last message, render progress, song, ffmpeg, version.
    pub fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let small = |s: &str, c: Color32| RichText::new(s.to_string()).size(11.5).color(c);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(small(&format!("v{}", env!("CARGO_PKG_VERSION")), MUTED));
                if self.ffmpeg.is_some() {
                    ui.label(small("ffmpeg \u{2713}", SILVER_DIM));
                } else {
                    ui.label(small("ffmpeg missing", RED)).on_hover_text("Install it with: winget install Gyan.FFmpeg");
                }
                let song = if self.analyzing.is_some() {
                    "Song: analyzing...".to_string()
                } else if let Some(s) = self.song_info() {
                    format!("Song: {} \u{00b7} {} beats", fmt_time(s.duration_s * 1000.0), s.onsets.len())
                } else if self.project.song.is_some() {
                    "Song: not loaded".into()
                } else {
                    "No song".into()
                };
                ui.label(small(&song, SILVER_DIM));
                if let Some(s) = self.queue.summary() {
                    ui.label(small(&s, CYAN));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(small(&self.status, SILVER)).truncate());
                });
            });
        });
    }

    // ---- end of frame ----

    fn after_frame(&mut self, ctx: &egui::Context) {
        if self.hist.track(&self.project) {
            self.refresh();
        }
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        self.hist.settle(&self.project, pointer_down, std::mem::take(&mut self.discrete));
        if !self.hist.pending(&self.project) {
            let (w, f) = (&self.project.look.watermark, &self.project.look.file_name);
            if *w != self.prefs.watermark || Some(f) != self.prefs.file_name.as_ref() {
                self.prefs.watermark = w.clone();
                self.prefs.file_name = Some(f.clone());
                self.prefs.save();
            }
        }
        if self.quality.index() != self.prefs.quality {
            self.prefs.quality = self.quality.index();
            self.prefs.save();
        }

        let title = self.project.look.title.trim();
        let name = match self.path.as_ref().filter(|p| !self.is_lib_file(p)).and_then(|p| p.file_name()) {
            Some(n) => n.to_string_lossy().to_string(),
            None if !title.is_empty() => title.to_string(),
            None => "Untitled".to_string(),
        };
        let title = format!("{name}{} - Lyricom", if self.dirty() { " \u{2022}" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && (self.dirty() || self.queue.active()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(After::Exit);
        }

        self.autosave_tick(ctx);

        let busy = self.playing
            || self.tap.is_some()
            || self.queue.active()
            || self.ai_busy
            || self.lyrics_lookup.is_some()
            || self.photos_loading
            || self.analyzing.is_some()
            || self.preview.busy
            || self.lib.busy;
        if busy {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    fn modals(&mut self, ctx: &egui::Context) {
        self.library_modals(ctx);
        // dialogs keep their width on the desktop and shrink to fit a phone
        let fit = |w: f32| w.min(ctx.content_rect().width() - 48.0);
        if let Some(after) = self.confirm.clone() {
            let mut choice = None;
            let dirty = self.dirty();
            let rendering = matches!(after, After::Exit) && self.queue.active();
            let m = egui::Modal::new(Id::unique("confirm_unsaved")).show(ctx, |ui| {
                ui.set_width(fit(380.0));
                let heading = if dirty {
                    "Save changes?"
                } else if rendering {
                    "Stop the render?"
                } else {
                    "Exit Lyricom?"
                };
                ui.label(RichText::new(heading).heading().color(Color32::WHITE));
                ui.add_space(4.0);
                if dirty {
                    let name = self
                        .path
                        .as_ref()
                        .filter(|p| !self.is_lib_file(p))
                        .and_then(|p| p.file_name())
                        .map_or_else(|| "This project".to_string(), |n| n.to_string_lossy().to_string());
                    ui.label(RichText::new(format!("{name} has changes that are not saved.")).color(SILVER_DIM));
                }
                if rendering {
                    ui.label(RichText::new("A render is still running. Exiting cancels it.").color(AMBER));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if dirty {
                        if ui.add(primary("Save").min_size(Vec2::new(90.0, 26.0))).clicked() {
                            choice = Some(0);
                        }
                        if ui.add(egui::Button::new("Don't save").min_size(Vec2::new(90.0, 26.0))).clicked() {
                            choice = Some(1);
                        }
                    } else if ui.add(primary("Exit").min_size(Vec2::new(90.0, 26.0))).clicked() {
                        choice = Some(1);
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 26.0))).clicked() {
                        choice = Some(2);
                    }
                });
            });
            if m.should_close() && choice.is_none() {
                choice = Some(2);
            }
            match choice {
                Some(0) => {
                    self.confirm = None;
                    self.save_then(Some(after));
                }
                Some(1) => {
                    // New / Open reset `saved` when they load; a cancelled or failed Open keeps the changes
                    self.confirm = None;
                    self.run_after(after);
                }
                Some(_) => self.confirm = None,
                None => {}
            }
        }

        if self.show_keys {
            egui::Window::new("Keyboard shortcuts").open(&mut self.show_keys).collapsible(false).resizable(false).show(ctx, |ui| {
                egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    for (k, what) in [
                        ("Space", "Play / pause (tap a line during Tap sync)"),
                        ("Left / Right", "Jump 2 s"),
                        ("Shift + Left / Right", "Nudge 0.1 s"),
                        ("Ctrl + wheel", "Zoom the timeline"),
                        ("Wheel / Shift + wheel", "Scroll the timeline"),
                        ("Delete", "Remove the selected keyframe"),
                        ("Esc", "Clear the selection / stop Tap sync"),
                        ("Ctrl + Z", "Undo"),
                        ("Ctrl + Y, Ctrl + Shift + Z", "Redo"),
                        ("Ctrl + N / O / S", "New / Open / Save"),
                        ("Ctrl + Shift + S", "Save As"),
                        ("Ctrl + M", "Add to Render Queue"),
                    ] {
                        ui.label(RichText::new(k).monospace().color(CYAN));
                        ui.label(what);
                        ui.end_row();
                    }
                });
            });
        }

        if self.show_about {
            egui::Window::new("About Lyricom").open(&mut self.show_about).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.set_width(fit(340.0));
                ui.label(RichText::new("LYRICOM").size(22.0).strong().color(Color32::WHITE).extra_letter_spacing(5.0));
                ui.label(RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(CYAN));
                ui.add_space(6.0);
                ui.label("Turn song lyrics into cinematic typing videos.");
                ui.label(RichText::new("MIT License. Fonts and ffmpeg come from your system.").color(SILVER_DIM));
                ui.add_space(6.0);
                ui.hyperlink_to("9Router (AI cover writer)", "https://github.com/decolua/9Router");
                ui.hyperlink_to("ffmpeg downloads", "https://ffmpeg.org/download.html");
            });
        }

        if let Some(t) = &self.tap {
            let idx = t.targets[t.idx];
            let mut next = t.lines[idx].trim_start_matches('!').replace('~', "").trim().to_string();
            if let Some(cont) = t.lines.get(idx + 1).filter(|l| l.starts_with('+')) {
                next = format!("{next}  {}", cont[1..].trim());
            }
            let mut tap = false;
            let mut stop = false;
            egui::Modal::new(Id::unique("tapbox")).show(ctx, |ui| {
                ui.set_width(fit(340.0));
                ui.heading("Tap sync");
                ui.label(RichText::new(format!("Line {} of {}", t.idx + 1, t.targets.len())).color(CYAN));
                ui.label(RichText::new(next).strong().size(18.0));
                hint(ui, "Press Space when this line starts.");
                ui.horizontal(|ui| {
                    tap = ui.add(primary("Tap line")).clicked();
                    stop = ui.button("Stop & keep taps").on_hover_text("Esc").clicked();
                });
            });
            if tap {
                self.tap_now();
            } else if stop {
                self.finish_tap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Mutex;

    /// Answers pickers from a script, a frame later, like the Android picker.
    #[derive(Default)]
    struct Fake {
        asked: Mutex<Vec<PickKind>>,
        answer: Mutex<Option<Vec<PathBuf>>>,
        data: Option<PathBuf>,
    }

    impl Platform for Fake {
        fn pick(&self, kind: PickKind) {
            self.asked.lock().unwrap().push(kind);
        }
        fn poll_pick(&self) -> Option<Vec<PathBuf>> {
            self.answer.lock().unwrap().take()
        }
        fn clipboard_text(&self) -> Option<String> {
            None
        }
        fn set_clipboard_text(&self, _text: &str) {}
        fn reveal(&self, _path: &Path) {}
        fn data_dir(&self) -> Option<PathBuf> {
            self.data.clone()
        }
        fn temp_dir(&self) -> PathBuf {
            std::env::temp_dir()
        }
        fn save_to_gallery(&self, path: &Path) -> Result<PathBuf, String> {
            Ok(path.to_path_buf())
        }
        fn share(&self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
        fn ffmpeg(&self) -> Option<PathBuf> {
            None
        }
    }

    #[test]
    fn panel_names_map_to_tabs() {
        assert_eq!(Tab::parse("effects"), Some(Tab::Effects));
        assert_eq!(Tab::parse("Animation"), Some(Tab::Animation));
        assert_eq!(Tab::parse("export"), Some(Tab::Export));
        // names from the docked layout still work
        assert_eq!(Tab::parse("project"), Some(Tab::Media));
        assert_eq!(Tab::parse("properties"), Some(Tab::Basic));
        assert_eq!(Tab::parse("queue"), Some(Tab::Export));
        assert_eq!(Tab::parse("timeline"), None);
    }

    #[test]
    fn pickers_answer_later() {
        let fake = Arc::new(Fake::default());
        let mut st = State::new(&egui::Context::default(), fake.clone(), &Args::default());
        let dir = std::env::temp_dir().join(format!("lyricom_ui_pick_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Save As waits for the picker, then saves and runs what waited (here: a new project)
        st.project.look.title = "Pick Test".into();
        st.save_as_then(Some(After::New));
        st.add_photos(); // ignored: a picker is already open
        assert!(matches!(fake.asked.lock().unwrap().as_slice(), [PickKind::SaveProject { name, .. }] if name == "pick-test.lyricom"));
        st.poll();
        assert!(st.picking.is_some() && st.path.is_none());
        let file = dir.join("pick");
        *fake.answer.lock().unwrap() = Some(vec![file.clone()]);
        st.poll();
        assert!(st.picking.is_none());
        assert!(dir.join("pick.lyricom").is_file());
        assert_eq!(st.path, None, "the waiting New ran after the save");

        // a cancelled picker changes nothing
        st.import_song();
        *fake.answer.lock().unwrap() = Some(Vec::new());
        st.poll();
        assert!(st.picking.is_none() && st.project.song.is_none());

        // Add to queue asks for the output first, then adds the job
        st.add_to_queue();
        assert!(st.queue.jobs.is_empty());
        let out = dir.join("out.mp4");
        *fake.answer.lock().unwrap() = Some(vec![out.clone()]);
        st.poll();
        assert_eq!(st.queue.jobs.len(), 1);
        assert_eq!(st.queue.jobs[0].out, out);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Autosave goes to the library without touching undo or the Save target; a run that ends
    /// without on_exit (a crash) offers the work back as one undoable, unsaved change.
    #[test]
    fn autosave_then_crash_recovery() {
        let data = std::env::temp_dir().join(format!("lyricom_ui_lib_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let fake = || Arc::new(Fake { data: Some(data.clone()), ..Fake::default() });
        let ctx = egui::Context::default();

        let mut st = State::new(&ctx, fake(), &Args::default());
        st.project.look.title = "Autosaved".into();
        st.save(); // no file yet: saved into the library
        let file = st.path.clone().expect("saved into the library");
        assert!(st.is_lib_file(&file) && !st.dirty());
        assert!(st.prefs.recent.is_empty(), "library files stay out of Open Recent");

        st.project.speed = 321.0;
        st.after_frame(&ctx);
        st.autosave();
        assert!(st.dirty(), "autosave is not a save");
        assert_eq!(st.path.as_ref(), Some(&file));
        assert!(st.can_undo());
        let id = st.lib.id.clone().unwrap();
        assert_eq!(Project::load(&file).unwrap().speed, 75.0, "the saved file is untouched");
        assert!(st.can_restore_version());
        drop(st); // crash: no on_exit, the session marker stays

        let mut st = State::new(&ctx, fake(), &Args::default());
        let r = st.lib.recovery.clone().expect("recovery offered");
        assert_eq!((r.id.as_str(), r.title.as_str()), (id.as_str(), "Autosaved"));
        st.recover();
        st.after_frame(&ctx);
        assert_eq!(st.project.speed, 321.0);
        assert!(st.dirty());
        assert_eq!(st.path.as_ref(), Some(&file));
        st.undo();
        assert_eq!(st.project.speed, 75.0, "undo goes back to the saved project");
        st.redo();
        st.save();
        st.on_exit();

        // a normal exit: nothing to recover, the project is listed with its thumbnail details
        let mut st = State::new(&ctx, fake(), &Args::default());
        assert!(st.lib.recovery.is_none());
        let items = st.home_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Autosaved");
        assert!(st.open_entry(&id));
        assert_eq!(st.project.speed, 321.0);

        // a new project autosaved and then discarded goes to the trash on exit
        st.new_project();
        st.project.speed = 111.0;
        st.after_frame(&ctx);
        st.autosave();
        assert_eq!(st.home_items().len(), 2);
        st.on_exit();
        let st = State::new(&ctx, fake(), &Args::default());
        assert!(st.lib.recovery.is_none());
        assert_eq!(st.lib.store.as_ref().unwrap().list().len(), 1);
        drop(st);
        let _ = std::fs::remove_dir_all(&data);
    }
}
