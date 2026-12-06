//! Auto sync section, shared by the desktop Lyrics tab and the phone Lyrics sheet: Whisper model
//! picker with Download/Delete, language, Start/Cancel with progress, and the result summary.
//! The work runs on background threads (lyricom::autosync); this keeps its state in egui's
//! memory and applies the result as one undoable change.

use crate::State;
use crate::mobile::widgets::{self as mw, Icon, Tone};
use crate::theme::{CYAN, SILVER_DIM, YELLOW, caption, hint, primary};
use eframe::egui::{self, Id, RichText, Ui, vec2};
use lyricom::autosync::{self, Download, LANGUAGES, MODELS, Outcome, Request, Stage};
use lyricom::project::SongClip;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Fetch {
    model: usize,
    state: Arc<Download>,
    rx: Receiver<Result<(), String>>,
}

struct Job {
    cancel: Arc<AtomicBool>,
    stage: Arc<Mutex<Stage>>,
    rx: Receiver<Result<Outcome, String>>,
    /// The lyrics and cue lines as they were at the start; the result only applies to them.
    src: String,
    song: Option<PathBuf>,
    cues: Vec<usize>,
    clip: SongClip,
    offset: f64,
    started: Instant,
}

#[derive(Default)]
struct AutoSync {
    /// Index into MODELS; `None` until first shown (then the first downloaded model).
    model: Option<usize>,
    /// Index into LANGUAGES.
    language: usize,
    installed: Option<Vec<bool>>,
    fetch: Option<Fetch>,
    job: Option<Job>,
    summary: String,
    confirm_delete: bool,
    /// The desktop section is expanded.
    open: bool,
}

type Shared = Arc<Mutex<AutoSync>>;

/// What the user did in the section this frame.
enum Action {
    Model(usize),
    Language(usize),
    Download,
    CancelDownload,
    Delete,
    ConfirmDelete(bool),
    Start,
    Cancel,
}

/// What the section shows this frame.
struct View {
    model: usize,
    language: usize,
    installed: bool,
    english_only: bool,
    /// Download progress 0..1 of the selected model, while downloading.
    fetching: Option<f32>,
    /// Another model is downloading.
    busy_fetch: bool,
    /// Stage text and rough progress while running.
    running: Option<(String, Option<f32>, u64)>,
    /// Why Start is disabled, if it is.
    blocked: Option<&'static str>,
    summary: String,
    confirm_delete: bool,
}

fn model_label(k: usize, installed: bool) -> String {
    let m = MODELS[k];
    let kind = if m.english_only { "English" } else { "multilingual" };
    format!("{} \u{00b7} {kind} \u{00b7} {} MB{}", m.name, m.size_mb(), if installed { " \u{00b7} downloaded" } else { "" })
}

impl State {
    fn autosync(&self) -> Shared {
        self.ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(Id::unique("lyricom_autosync")).clone())
    }

    pub(crate) fn cancel_project_autosync(&self) {
        if let Ok(mut a) = self.autosync().lock() {
            if let Some(job) = a.job.take() {
                job.cancel.store(true, Ordering::Relaxed);
            }
            a.summary.clear();
        }
    }

    /// Picks up finished downloads and runs; call every frame the section is shown.
    fn autosync_poll(&mut self, a: &mut AutoSync) {
        if let Some(f) = &a.fetch
            && let Ok(res) = f.rx.try_recv()
        {
            let name = MODELS[f.model].name;
            a.summary = match res {
                Ok(()) => format!("Downloaded Whisper {name}."),
                Err(e) => e,
            };
            a.fetch = None;
            a.installed = None;
        }
        let Some(job) = &a.job else { return };
        let Ok(res) = job.rx.try_recv() else { return };
        let job = a.job.take().expect("checked above");
        a.summary = match res {
            _ if job.cancel.load(Ordering::Relaxed) => "Auto sync cancelled.".into(),
            Err(e) => e,
            Ok(_) if self.project.src != job.src => {
                "The lyrics changed while listening, so nothing was written. Run Auto sync again.".into()
            }
            Ok(_) if self.project.song != job.song || self.audio_clip() != Some(job.clip) || self.project.offset_s != job.offset => {
                "The song timing changed while listening. Run Auto sync again.".into()
            }
            Ok(o) => {
                let to_stamp = |t: f64| job.offset + job.clip.start_s + t;
                self.project.src = autosync::write_stamps(&job.src, &job.cues, &o.lines.times, to_stamp);
                self.discrete = true;
                let (n, total) = (o.lines.matched_count(), o.lines.times.len());
                let lang = o.language.as_deref().map(|l| format!(" Language: {l}.")).unwrap_or_default();
                let s = format!(
                    "Synced {n}/{total} lines, {} estimated. {:.0} s of audio in {:.0} s.{lang} Press Play to check.",
                    total - n,
                    o.audio_s,
                    job.started.elapsed().as_secs_f64()
                );
                self.status = s.clone();
                s
            }
        };
    }

    fn autosync_view(&mut self, a: &mut AutoSync) -> View {
        let data = self.platform.data_dir();
        let installed =
            a.installed.get_or_insert_with(|| MODELS.iter().map(|m| data.as_deref().is_some_and(|d| m.installed(d))).collect()).clone();
        let model = *a.model.get_or_insert_with(|| installed.iter().position(|&i| i).unwrap_or(0));
        let running = a.job.as_ref().map(|j| {
            let stage = j.stage.lock().map(|s| s.clone()).unwrap_or(Stage::Loading);
            let frac = match stage {
                Stage::Transcribing { window, of } => Some((window as f32 - 0.5) / of as f32),
                _ => None,
            };
            (stage.label(), frac, j.started.elapsed().as_secs())
        });
        let blocked = if data.is_none() {
            Some("No folder to keep models in.")
        } else if !installed[model] {
            Some("Download the model first.")
        } else if self.song_info().is_none() {
            Some("Add a song first.")
        } else if self.audio_clip().is_none() {
            Some("The audio clip has no playable trim range.")
        } else if self.tl.cues.is_empty() {
            Some("Paste some lyrics first.")
        } else if self.tap.is_some() {
            Some("Finish Tap sync first.")
        } else {
            None
        };
        View {
            model,
            language: a.language,
            installed: installed[model],
            english_only: MODELS[model].english_only,
            fetching: a
                .fetch
                .as_ref()
                .filter(|f| f.model == model)
                .map(|f| (f.state.done.load(Ordering::Relaxed) as f64 / MODELS[model].bytes as f64).min(1.0) as f32),
            busy_fetch: a.fetch.as_ref().is_some_and(|f| f.model != model),
            running,
            blocked,
            summary: a.summary.clone(),
            confirm_delete: a.confirm_delete,
        }
    }

    fn autosync_act(&mut self, a: &mut AutoSync, action: Action) {
        let data = self.platform.data_dir();
        match action {
            Action::Model(k) => {
                a.model = Some(k);
                a.confirm_delete = false;
            }
            Action::Language(k) => a.language = k,
            Action::Download => {
                let (Some(data), Some(k)) = (data, a.model) else { return };
                let state = Arc::new(Download::default());
                let (tx, rx) = channel();
                let (st, ctx) = (state.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let res = autosync::download(MODELS[k], &data, &st);
                    let _ = tx.send(res);
                    ctx.request_repaint();
                });
                a.fetch = Some(Fetch { model: k, state, rx });
                a.summary.clear();
            }
            Action::CancelDownload => {
                if let Some(f) = &a.fetch {
                    f.state.cancel.store(true, Ordering::Relaxed);
                }
            }
            Action::Delete => a.confirm_delete = true,
            Action::ConfirmDelete(yes) => {
                a.confirm_delete = false;
                if yes && let (Some(data), Some(k)) = (data, a.model) {
                    a.summary = match MODELS[k].delete(&data) {
                        Ok(()) => format!("Deleted Whisper {}.", MODELS[k].name),
                        Err(e) => e,
                    };
                    a.installed = None;
                }
            }
            Action::Start => {
                let (Some(data), Some(k), Some(song), Some(clip)) = (data, a.model, self.song_info(), self.audio_clip()) else { return };
                let spec = MODELS[k];
                let req = Request {
                    wav: song.wav.clone(),
                    in_s: clip.in_s,
                    out_s: clip.out_s,
                    model_dir: spec.dir(&data),
                    english_only: spec.english_only,
                    language: if spec.english_only { None } else { LANGUAGES[a.language].0.map(str::to_owned) },
                    src: self.project.src.clone(),
                    cues: self.tl.cues.clone(),
                };
                let cancel = Arc::new(AtomicBool::new(false));
                let stage = Arc::new(Mutex::new(Stage::Decoding));
                let (tx, rx) = channel();
                let (c, s, ctx) = (cancel.clone(), stage.clone(), self.ctx.clone());
                let job_req = req.clone();
                std::thread::spawn(move || {
                    let progress = |st: Stage| {
                        if let Ok(mut g) = s.lock() {
                            *g = st;
                        }
                        ctx.request_repaint();
                    };
                    let res = autosync::run(&job_req, &progress, &c);
                    let _ = tx.send(res);
                    ctx.request_repaint();
                });
                a.job = Some(Job {
                    cancel,
                    stage,
                    rx,
                    src: req.src,
                    song: self.project.song.clone(),
                    cues: req.cues,
                    clip,
                    offset: self.project.offset_s,
                    started: Instant::now(),
                });
                a.summary.clear();
            }
            Action::Cancel => {
                if let Some(j) = &a.job {
                    j.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// Runs one frame of the section: poll, build the view, draw it with `draw`, act on the result.
    fn autosync_frame(&mut self, ui: &mut Ui, draw: impl FnOnce(&mut Ui, &View) -> Option<Action>) {
        let shared = self.autosync();
        let Ok(mut a) = shared.lock() else { return };
        self.autosync_poll(&mut a);
        let view = self.autosync_view(&mut a);
        if view.running.is_some() || view.fetching.is_some() || a.fetch.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        if let Some(action) = draw(ui, &view) {
            self.autosync_act(&mut a, action);
        }
    }

    /// Extra height the desktop section needs below the lyric editor.
    pub(crate) fn autosync_height(&self) -> f32 {
        let open = self.autosync().lock().is_ok_and(|a| a.open);
        if open { 196.0 } else { 26.0 }
    }

    /// The desktop Lyrics tab's Auto sync section (collapsible).
    pub(crate) fn panel_autosync(&mut self, ui: &mut Ui) {
        let shared = self.autosync();
        let open = {
            let Ok(mut a) = shared.lock() else { return };
            let text = format!("{} Auto sync from the audio (offline)", if a.open { "\u{25be}" } else { "\u{25b8}" });
            if ui.add(egui::Button::new(RichText::new(text).color(SILVER_DIM)).frame(false)).clicked() {
                a.open = !a.open;
            }
            a.open || a.job.is_some()
        };
        if !open {
            return;
        }
        self.autosync_frame(ui, |ui, v| {
            let mut act = None;
            caption(ui, "MODEL");
            ui.horizontal(|ui| {
                let w = ui.available_width() - 92.0;
                egui::ComboBox::from_id_salt("autosync_model").width(w).selected_text(model_label(v.model, v.installed)).show_ui(
                    ui,
                    |ui| {
                        for k in 0..MODELS.len() {
                            if ui.selectable_label(k == v.model, model_label(k, false)).clicked() {
                                act = Some(Action::Model(k));
                            }
                        }
                    },
                );
                let idle = v.running.is_none();
                if v.fetching.is_some() {
                    if ui.add_sized([84.0, 22.0], egui::Button::new("Cancel")).clicked() {
                        act = Some(Action::CancelDownload);
                    }
                } else if v.installed {
                    if ui.add_enabled(idle, egui::Button::new("Delete").min_size(vec2(84.0, 22.0))).clicked() {
                        act = Some(Action::Delete);
                    }
                } else if ui
                    .add_enabled(
                        !v.busy_fetch,
                        egui::Button::new(format!("Get {} MB", MODELS[v.model].size_mb())).min_size(vec2(84.0, 22.0)),
                    )
                    .on_hover_text(format!("Download from huggingface.co/{}", MODELS[v.model].repo()))
                    .clicked()
                {
                    act = Some(Action::Download);
                }
            });
            if let Some(f) = v.fetching {
                ui.add(egui::ProgressBar::new(f).desired_height(6.0).fill(CYAN));
            }
            if v.confirm_delete {
                ui.horizontal(|ui| {
                    hint(ui, &format!("Delete {} ({} MB)?", MODELS[v.model].name, MODELS[v.model].size_mb()));
                    if ui.button("Delete").clicked() {
                        act = Some(Action::ConfirmDelete(true));
                    }
                    if ui.button("Keep").clicked() {
                        act = Some(Action::ConfirmDelete(false));
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Language").color(SILVER_DIM));
                ui.add_enabled_ui(!v.english_only && v.running.is_none(), |ui| {
                    let shown = if v.english_only { "English" } else { LANGUAGES[v.language].1 };
                    egui::ComboBox::from_id_salt("autosync_lang").width(ui.available_width()).selected_text(shown).show_ui(ui, |ui| {
                        for (k, (_, name)) in LANGUAGES.iter().enumerate() {
                            if ui.selectable_label(k == v.language, *name).clicked() {
                                act = Some(Action::Language(k));
                            }
                        }
                    });
                });
            });
            if let Some((stage, frac, secs)) = &v.running {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                    hint(ui, &format!("{stage}  \u{00b7}  {secs} s"));
                });
                ui.add(egui::ProgressBar::new(frac.unwrap_or(0.0)).desired_height(6.0).fill(CYAN));
                if ui.add_sized([ui.available_width(), 26.0], egui::Button::new("Cancel auto sync")).clicked() {
                    act = Some(Action::Cancel);
                }
            } else {
                let start = ui
                    .add_enabled(v.blocked.is_none(), primary("Auto sync").min_size(vec2(ui.available_width(), 26.0)))
                    .on_hover_text("Listen to the song with Whisper on this computer and time every line");
                if start.clicked() {
                    act = Some(Action::Start);
                }
            }
            let line = if !v.summary.is_empty() {
                v.summary.as_str()
            } else if v.running.is_some() {
                "Runs offline on the CPU. Tap sync stays available as the manual fallback."
            } else {
                v.blocked.unwrap_or("Runs offline on the CPU; tiny is quickest, small hears best.")
            };
            hint(ui, line);
            act
        });
    }

    /// The phone Lyrics sheet's Auto sync group body.
    pub(crate) fn phone_autosync(&mut self, ui: &mut Ui) {
        self.autosync_frame(ui, |ui, v| {
            let mut act = None;
            mw::caption(ui, "Model");
            let labels: Vec<String> = MODELS.iter().map(|m| format!("{} \u{00b7} {} MB", m.name, m.size_mb())).collect();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            // always drawn so the sheet does not jump when a run starts; taps wait until it ends
            if let Some(k) = mw::chips(ui, &refs, Some(v.model))
                && v.running.is_none()
            {
                act = Some(Action::Model(k));
            }
            ui.add_space(6.0);
            mw::note(ui, &model_label(v.model, v.installed));
            ui.add_space(4.0);
            if let Some(f) = v.fetching {
                progress(ui, f);
                mw::note(ui, &format!("Downloading\u{2026} {:.0}%", f * 100.0));
                if mw::big_button(ui, Some(Icon::Close), "Cancel download", Tone::Secondary, true).clicked() {
                    act = Some(Action::CancelDownload);
                }
            } else if v.confirm_delete {
                match mw::button_row(
                    ui,
                    &[(Some(Icon::Close), "Delete model", Tone::Danger, true), (Some(Icon::Check), "Keep", Tone::Secondary, true)],
                ) {
                    Some(0) => act = Some(Action::ConfirmDelete(true)),
                    Some(1) => act = Some(Action::ConfirmDelete(false)),
                    _ => {}
                }
            } else if v.installed {
                if mw::big_button(ui, Some(Icon::Close), "Delete model", Tone::Secondary, v.running.is_none()).clicked() {
                    act = Some(Action::Delete);
                }
            } else {
                let text = format!("Download {} MB", MODELS[v.model].size_mb());
                if mw::big_button(ui, None, &text, Tone::Secondary, !v.busy_fetch).clicked() {
                    act = Some(Action::Download);
                }
            }
            ui.add_space(8.0);
            mw::caption(ui, "Language");
            if v.english_only {
                mw::note(ui, "English-only model.");
            } else {
                let names: Vec<&str> = LANGUAGES.iter().map(|l| l.1).collect();
                if let Some(k) = mw::chips(ui, &names, Some(v.language))
                    && v.running.is_none()
                {
                    act = Some(Action::Language(k));
                }
            }
            ui.add_space(8.0);
            if let Some((stage, frac, secs)) = &v.running {
                progress(ui, frac.unwrap_or(0.0));
                mw::note(ui, &format!("{stage} \u{00b7} {secs} s"));
                if mw::big_button(ui, Some(Icon::Close), "Cancel auto sync", Tone::Secondary, true).clicked() {
                    act = Some(Action::Cancel);
                }
            } else if mw::big_button(ui, Some(Icon::Check), "Auto sync", Tone::Primary, v.blocked.is_none()).clicked() {
                act = Some(Action::Start);
            }
            let line = if !v.summary.is_empty() {
                v.summary.as_str()
            } else {
                v.blocked.unwrap_or("Listens to the song offline and times every line. Tap sync above is the manual fallback.")
            };
            mw::note(ui, line);
            act
        });
    }
}

fn progress(ui: &mut Ui, frac: f32) {
    ui.add(egui::ProgressBar::new(frac.clamp(0.0, 1.0)).desired_height(8.0).fill(YELLOW));
}
