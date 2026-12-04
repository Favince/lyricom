//! The Lyricom editor: menu bar, docked panels, status bar.

mod history;
mod panels;
mod prefs;
mod preview;
mod queue;
mod sync;
mod theme;
mod timeline;

use eframe::egui::{self, Color32, Id, Key, KeyboardShortcut, Modifiers, RichText, Vec2};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use history::History;
use lyricom::export::{self, SongInfo};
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

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tab {
    Project,
    Lyrics,
    Viewer,
    Timeline,
    Properties,
    Effects,
    Cover,
    Queue,
}

impl Tab {
    pub const ALL: [Tab; 8] =
        [Tab::Project, Tab::Lyrics, Tab::Viewer, Tab::Timeline, Tab::Properties, Tab::Effects, Tab::Cover, Tab::Queue];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Project => "Song & Media",
            Tab::Lyrics => "Lyrics",
            Tab::Viewer => "Composition",
            Tab::Timeline => "Timeline",
            Tab::Properties => "Inspector",
            Tab::Effects => "Effects & Presets",
            Tab::Cover => "Cover",
            Tab::Queue => "Render Queue",
        }
    }

    fn parse(s: &str) -> Option<Tab> {
        let k = s.to_ascii_lowercase();
        match k.as_str() {
            "project" => return Some(Tab::Project),
            "viewer" => return Some(Tab::Viewer),
            "properties" => return Some(Tab::Properties),
            _ => {}
        }
        Tab::ALL.into_iter().find(|t| t.label().to_ascii_lowercase().starts_with(&k))
    }
}

fn default_dock() -> DockState<Tab> {
    let mut d = DockState::new(vec![Tab::Viewer]);
    let s = d.main_surface_mut();
    let [top, _] = s.split_below(NodeIndex::root(), 0.65, vec![Tab::Timeline]);
    let [center, left] = s.split_left(top, 0.255, vec![Tab::Project]);
    s.split_below(left, 0.39, vec![Tab::Lyrics]);
    let [_, right] = s.split_right(center, 0.64, vec![Tab::Properties]);
    s.split_below(right, 0.55, vec![Tab::Effects, Tab::Cover, Tab::Queue]);
    d
}

/// Command-line options: a project to open, plus a few switches used for screenshots.
#[derive(Default)]
pub struct Args {
    pub open: Option<PathBuf>,
    pub select_line: Option<usize>,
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
}

/// What to do once unsaved changes are dealt with.
#[derive(Clone)]
enum After {
    New,
    Open(Option<PathBuf>),
    Exit,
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

pub struct State {
    ctx: egui::Context,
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
    /// Selected keyframe: (track index, key index).
    sel_key: Option<(usize, usize)>,
    key_drag: Option<(usize, usize)>,
    lyric_drag: Option<timeline::LyricDrag>,
    sel_media: Option<timeline::MediaClip>,
    media_drag: Option<timeline::MediaDrag>,
    snap_beats: bool,
    /// Visible timeline range (start ms, length ms); None fits the whole video.
    tl_view: Option<(f64, f64)>,
    tl_vscroll: f32,

    queue: Queue,

    cover_tex: Option<egui::TextureHandle>,
    cover_key: Option<(lyricom::cover::Spec, usize, usize)>,
    ai: ai::Config,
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
}

impl State {
    fn new(ctx: &egui::Context, args: &Args) -> State {
        let (font, mut status) = match Font::load() {
            Ok(f) => (Some(Arc::new(f)), String::new()),
            Err(e) => (None, e),
        };
        let ffmpeg = export::find_ffmpeg();
        if ffmpeg.is_none() && status.is_empty() {
            status = "ffmpeg not found. Install it with: winget install Gyan.FFmpeg".into();
        }
        let prefs = Prefs::load();
        let project = Project::default();
        let (tx, rx) = channel();
        let mut st = State {
            ctx: ctx.clone(),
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
            sel_key: None,
            key_drag: None,
            lyric_drag: None,
            sel_media: None,
            media_drag: None,
            snap_beats: false,
            tl_view: None,
            tl_vscroll: 0.0,
            queue: Queue::default(),
            cover_tex: None,
            cover_key: None,
            ai: ai::Config::load(),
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
        };
        match &args.open {
            Some(p) => st.open_path(p.clone()),
            None => st.new_project(),
        }
        if let Some(n) = args.select_line {
            st.sel_line = Some(n.saturating_sub(1));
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
        self.sel_media = Some(clip);
        self.focus_tab = Some(Tab::Properties);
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
        if let Some(c) = self.audio_clip() {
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
        let Some(path) = rfd::FileDialog::new().add_filter("Lyrics", &["lrc", "txt"]).pick_file() else { return };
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
        self.project = p;
        self.saved = self.project.clone();
        self.hist.reset(&self.project);
        self.path = path;
        self.sel_line = None;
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
                self.prefs.push_recent(&path);
                self.prefs.save();
                self.status = format!("Opened {}", path.display());
            }
            Err(e) => self.status = e,
        }
    }

    fn open_dialog(&mut self) {
        let mut d = rfd::FileDialog::new().add_filter("Lyricom project (*.lyricom)", &[project::EXT]);
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        if let Some(p) = d.pick_file() {
            self.open_path(p);
        }
    }

    fn save(&mut self) -> bool {
        match self.path.clone() {
            Some(p) => self.save_to(p),
            None => self.save_as(),
        }
    }

    fn save_as(&mut self) -> bool {
        let name = format!("{}.{}", export::slug(&self.project.look.title), project::EXT);
        let mut d = rfd::FileDialog::new().add_filter("Lyricom project (*.lyricom)", &[project::EXT]).set_file_name(name);
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        match d.save_file() {
            Some(p) => self.save_to(p),
            None => false,
        }
    }

    fn save_to(&mut self, mut path: PathBuf) -> bool {
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(project::EXT)) {
            path.set_extension(project::EXT);
        }
        match self.project.save(&path) {
            Ok(()) => {
                self.saved = self.project.clone();
                self.prefs.push_recent(&path);
                self.prefs.save();
                self.status = format!("Saved {}", path.display());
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
        }
    }

    fn import_song(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Audio / video", &["mp3", "mp4", "m4a", "wav", "flac", "ogg", "aac", "mkv", "webm", "mov"])
            .pick_file()
        else {
            return;
        };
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
        let Some(paths) = rfd::FileDialog::new().add_filter("Photos", &["jpg", "jpeg", "png", "webp"]).pick_files() else { return };
        self.project.photos.extend(paths);
        self.discrete = true;
    }

    fn save_covers(&mut self) {
        let Some(font) = self.font.clone() else { return };
        let sizes: Vec<lyricom::cover::Size> =
            lyricom::cover::Size::ALL.into_iter().zip(self.project.cover.sizes).filter(|(_, on)| *on).map(|(s, _)| s).collect();
        if sizes.is_empty() {
            self.status = "Tick at least one cover size.".into();
            return;
        }
        let Some(dir) = rfd::FileDialog::new().set_title("Folder for the cover images").pick_folder() else { return };
        self.status = match export::save_covers(&self.project, &font, &dir, &sizes) {
            Ok(files) => {
                let names: Vec<String> = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
                format!("Saved to {}: {}", dir.display(), names.join(", "))
            }
            Err(e) => e,
        };
    }

    fn ai_fetch_models(&mut self) {
        self.ai.save();
        let (cfg, tx) = (self.ai.clone(), self.tx.clone());
        self.ai_busy = true;
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Models(ai::list_models(&cfg)));
        });
    }

    fn ai_write_cover(&mut self) {
        self.ai.save();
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
            let missing: Vec<char> =
                self.tl.text.iter().copied().chain(self.project.look.chars()).chain(spec.chars()).filter(|c| prepared.insert(*c)).collect();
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
                    self.ai.save();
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
        };
        let params = self.stepper.step(font, &scene, t, dt, true, r.cam, blink).with_fade(fade);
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
                self.lyric_drag = None;
                self.sel_media = None;
                self.media_drag = None;
            }
        }
    }

    fn undo(&mut self) {
        if self.hist.undo(&mut self.project) {
            self.pause_playback();
            self.sel_key = None;
            self.key_drag = None;
            self.lyric_drag = None;
            self.media_drag = None;
            self.status = "Undo".into();
            self.refresh();
        }
    }

    fn redo(&mut self) {
        if self.hist.redo(&mut self.project) {
            self.pause_playback();
            self.sel_key = None;
            self.key_drag = None;
            self.lyric_drag = None;
            self.media_drag = None;
            self.status = "Redo".into();
            self.refresh();
        }
    }

    fn add_to_queue(&mut self) {
        let out = match self.queue.out.clone() {
            Some(o) if self.queue.out_fmt == Some(self.project.export.format) => o,
            _ => match self.pick_output() {
                Some(o) => o,
                None => return,
            },
        };
        let media =
            (self.media_key == (self.project.photos.clone(), self.project.photo_gray) && !self.photos_loading).then(|| self.media.clone());
        let beats = self.song_info().is_some().then(|| self.beats.to_vec());
        self.queue.add(self.project.clone(), out, media, beats);
        self.queue.out = None;
        self.status = "Added to the render queue.".into();
        self.focus_tab = Some(Tab::Queue);
    }

    /// Asks where the render goes: a file, or a folder for a PNG sequence.
    fn pick_output(&mut self) -> Option<PathBuf> {
        let fmt = self.project.export.format;
        let name = export::slug(&self.project.look.title);
        let mut d = rfd::FileDialog::new();
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            d = d.set_directory(dir);
        }
        let out = if fmt.is_sequence() {
            d.set_title("Folder for the PNG frames").pick_folder().map(|f| f.join(format!("{name}-frames")))
        } else {
            let ext = fmt.ext();
            d.set_file_name(format!("{name}.{ext}")).add_filter(ext.to_uppercase(), &[ext]).save_file()
        }?;
        self.queue.out = Some(out.clone());
        self.queue.out_fmt = Some(fmt);
        Some(out)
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

        let name =
            self.path.as_ref().and_then(|p| p.file_name()).map_or_else(|| "Untitled".to_string(), |n| n.to_string_lossy().to_string());
        let title = format!("{name}{} - Lyricom", if self.dirty() { " \u{2022}" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && (self.dirty() || self.queue.active()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(After::Exit);
        }

        let busy = self.playing
            || self.tap.is_some()
            || self.queue.active()
            || self.ai_busy
            || self.lyrics_lookup.is_some()
            || self.photos_loading
            || self.analyzing.is_some()
            || self.preview.busy;
        if busy {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    // ---- chrome ----

    fn menu_bar(&mut self, ui: &mut egui::Ui, dock: &mut DockState<Tab>) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("LYRICOM").strong().color(Color32::WHITE).size(12.5).extra_letter_spacing(3.0));
            ui.add_space(8.0);
            ui.menu_button("File", |ui| {
                ui.set_min_width(220.0);
                if item(ui, "New", "Ctrl+N") {
                    self.guard(After::New);
                }
                if item(ui, "Open...", "Ctrl+O") {
                    self.guard(After::Open(None));
                }
                ui.add_enabled_ui(!self.prefs.recent.is_empty(), |ui| {
                    ui.menu_button("Open Recent", |ui| {
                        for p in self.prefs.recent.clone() {
                            let label = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                                self.guard(After::Open(Some(p)));
                            }
                        }
                        ui.separator();
                        if ui.button("Clear list").clicked() {
                            self.prefs.recent.clear();
                            self.prefs.save();
                        }
                    });
                });
                ui.separator();
                if item(ui, "Save", "Ctrl+S") {
                    self.save();
                }
                if item(ui, "Save As...", "Ctrl+Shift+S") {
                    self.save_as();
                }
                ui.separator();
                if item(ui, "Import song...", "") {
                    self.import_song();
                }
                if item(ui, "Import lyrics...", "") {
                    self.import_lyrics();
                }
                if item(ui, "Add photos...", "") {
                    self.add_photos();
                }
                ui.separator();
                if item(ui, "Add to Render Queue", "Ctrl+M") {
                    self.add_to_queue();
                }
                if item(ui, "Save covers...", "") {
                    self.save_covers();
                }
                ui.separator();
                if item(ui, "Exit", "Alt+F4") {
                    self.guard(After::Exit);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.set_min_width(220.0);
                if ui.add_enabled(self.hist.can_undo(&self.project), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                    self.undo();
                }
                if ui.add_enabled(self.hist.can_redo(), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                    self.redo();
                }
                ui.separator();
                let idle = self.tap.is_none();
                if ui.add_enabled(idle, egui::Button::new("Lyrics \u{2192} code")).clicked() {
                    self.lyrics_to_code();
                }
                if ui.add_enabled(idle, egui::Button::new("Clear sync times")).clicked() {
                    self.clear_times();
                }
                if ui.add_enabled(idle && self.song_info().is_some(), egui::Button::new("Tap sync")).clicked() {
                    self.start_tap();
                }
            });
            ui.menu_button("View", |ui| {
                ui.set_min_width(220.0);
                for tab in Tab::ALL {
                    let open = dock.find_tab(&tab).is_some();
                    if ui.add(egui::Button::new(tab.label()).selected(open).shortcut_text(if open { "shown" } else { "" })).clicked() {
                        if open {
                            self.focus_tab = Some(tab);
                        } else {
                            dock.main_surface_mut().push_to_focused_leaf(tab);
                        }
                    }
                }
                ui.separator();
                if ui.button("Reset layout").clicked() {
                    *dock = default_dock();
                }
                ui.separator();
                ui.menu_button("Preview quality", |ui| {
                    for q in Quality::ALL {
                        if ui.add(egui::Button::new(q.label()).selected(self.quality == q)).clicked() {
                            self.quality = q;
                            self.preview.dirty = true;
                        }
                    }
                });
            });
            ui.menu_button("Help", |ui| {
                ui.set_min_width(200.0);
                if ui.button("Keyboard shortcuts").clicked() {
                    self.show_keys = true;
                }
                if ui.button("About Lyricom").clicked() {
                    self.show_about = true;
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary("Export video")).on_hover_text("Open the Render Queue").clicked() {
                    self.focus_tab = Some(Tab::Queue);
                }
                if ui.button("Save").on_hover_text("Ctrl+S").clicked() {
                    self.save();
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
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

    fn modals(&mut self, ctx: &egui::Context) {
        if let Some(after) = self.confirm.clone() {
            let mut choice = None;
            let dirty = self.dirty();
            let rendering = matches!(after, After::Exit) && self.queue.active();
            let m = egui::Modal::new(Id::unique("confirm_unsaved")).show(ctx, |ui| {
                ui.set_width(380.0);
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
                    if self.save() {
                        self.run_after(after);
                    }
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
                ui.set_width(340.0);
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
                ui.set_width(340.0);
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

/// A menu entry with a shortcut hint. Returns true when clicked.
fn item(ui: &mut egui::Ui, text: &str, keys: &str) -> bool {
    ui.add(egui::Button::new(text).shortcut_text(RichText::new(keys).color(SILVER_DIM))).clicked()
}

struct Tabs<'a> {
    st: &'a mut State,
}

impl TabViewer for Tabs<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> Id {
        Id::unique(("lyricom_tab", *tab))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.label().into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        match tab {
            Tab::Project => self.st.panel_project(ui),
            Tab::Lyrics => self.st.panel_lyrics(ui),
            Tab::Viewer => self.st.panel_viewer(ui),
            Tab::Timeline => self.st.panel_timeline(ui),
            Tab::Properties => self.st.panel_properties(ui),
            Tab::Effects => self.st.panel_effects(ui),
            Tab::Cover => self.st.panel_cover(ui),
            Tab::Queue => self.st.panel_queue(ui),
        }
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        match tab {
            Tab::Viewer | Tab::Timeline => [false, false],
            _ => [false, true],
        }
    }
}

fn dock_style(style: &egui::Style) -> egui_dock::Style {
    let mut s = egui_dock::Style::from_egui(style);
    s.dock_area_padding = None;
    s.main_surface_border_stroke = egui::Stroke::NONE;
    s.separator.width = 4.0;
    s.separator.color_idle = BG;
    s.separator.color_hovered = CYAN_DEEP;
    s.separator.color_dragged = CYAN;
    s.tab_bar.bg_fill = BAR;
    s.tab_bar.height = 30.0;
    s.tab_bar.hline_color = EDGE;
    s.tab_bar.corner_radius = egui::CornerRadius::ZERO;
    s.tab.tab_body.bg_fill = PANEL;
    s.tab.tab_body.stroke = egui::Stroke::NONE;
    s.tab.tab_body.corner_radius = egui::CornerRadius::ZERO;
    s.tab.tab_body.inner_margin = egui::Margin::symmetric(12, 8);
    s.tab.hline_below_active_tab_name = true;
    for (st, text, fill) in [
        (&mut s.tab.active, Color32::WHITE, PANEL),
        (&mut s.tab.focused, Color32::WHITE, PANEL),
        (&mut s.tab.inactive, SILVER_DIM, BAR),
        (&mut s.tab.hovered, SILVER, Color32::from_rgb(0x12, 0x17, 0x1b)),
        (&mut s.tab.active_with_kb_focus, Color32::WHITE, PANEL),
        (&mut s.tab.focused_with_kb_focus, Color32::WHITE, PANEL),
        (&mut s.tab.inactive_with_kb_focus, SILVER_DIM, BAR),
    ] {
        st.text_color = text;
        st.bg_fill = fill;
        st.outline_color = EDGE;
        st.corner_radius = egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 };
    }
    s.tab.focused.outline_color = CYAN_DEEP;
    s.buttons.close_tab_color = SILVER_DIM;
    s.buttons.close_tab_active_color = Color32::WHITE;
    s.overlay.selection_color = CYAN.gamma_multiply(0.25);
    s
}

pub struct App {
    dock: DockState<Tab>,
    st: State,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Args) -> App {
        theme::apply(&cc.egui_ctx);
        App { dock: default_dock(), st: State::new(&cc.egui_ctx, &args) }
    }
}

/// Deletes the preview WAVs this process decoded (one per song, tens of MB each).
fn remove_preview_wavs() {
    let prefix = format!("lyricom_preview_{}_", std::process::id());
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && name.ends_with(".wav") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.st.stop_audio();
        remove_preview_wavs();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let st = &mut self.st;
        st.poll();
        if let Some(font) = st.font.clone() {
            st.queue.tick(&font, st.ffmpeg.as_deref());
        }
        st.shortcuts(&ctx);
        st.step_preview();

        if let Some(tab) = st.focus_tab.take() {
            if self.dock.find_tab(&tab).is_none() {
                self.dock.main_surface_mut().push_to_focused_leaf(tab);
            }
            let path = self.dock.find_tab(&tab).expect("the requested tab is open");
            let _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(path.node_path());
        }

        egui::Panel::top("menu")
            .frame(egui::Frame::new().fill(BAR).inner_margin(egui::Margin::symmetric(8, 3)))
            .show(ui, |ui| st.menu_bar(ui, &mut self.dock));
        egui::Panel::bottom("status")
            .exact_size(24.0)
            .frame(egui::Frame::new().fill(BAR).inner_margin(egui::Margin::symmetric(10, 0)))
            .show(ui, |ui| st.status_bar(ui));
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(BG)).show(ui, |ui| {
            DockArea::new(&mut self.dock)
                .style(dock_style(ui.style()))
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_inside(ui, &mut Tabs { st: &mut *st });
        });
        st.modals(&ctx);
        st.after_frame(&ctx);
    }
}

/// Window icon from the bundled PNG.
pub fn icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../../assets/icon/lyricom-256.png")).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}
