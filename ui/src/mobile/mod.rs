//! The phone app, laid out like a mobile motion editor: a home screen with the project library,
//! and an editor with a 9:16 preview, transport, a layered timeline under a fixed playhead, a
//! floating "+" button and bottom sheets of ruler sliders. All editing goes through [`State`].
//! Built on every target so it can be checked on the desktop; only the Android app runs it.

mod editor;
mod home;
mod layers;
mod sheets;
pub(crate) mod widgets;

use crate::{Args, Platform, State};
use eframe::egui::{self, Align2, Color32, FontId, Id, Key, Modifiers, Rect, pos2, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Editor,
}

/// Bottom sheets. Full ones cover the editor; the others replace the timeline under the preview.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sheet {
    Lyrics,
    Layers,
    Project,
    Effects,
    Camera,
    Cover,
    Export,
    Preset,
    Keyframe,
}

impl Sheet {
    fn full(self) -> bool {
        matches!(self, Sheet::Lyrics | Sheet::Project | Sheet::Cover | Sheet::Export)
    }

    fn title(self) -> &'static str {
        match self {
            Sheet::Lyrics => "Lyrics",
            Sheet::Layers => "Layers",
            Sheet::Project => "Project",
            Sheet::Effects => "Effects",
            Sheet::Camera => "Camera",
            Sheet::Cover => "Cover",
            Sheet::Export => "Export",
            Sheet::Preset => "Presets",
            Sheet::Keyframe => "Add keyframe",
        }
    }
}

/// The export started from the Export sheet.
struct ExportRun {
    /// Jobs up to this id existed before; ours is the next one.
    after: u64,
    id: Option<u64>,
    /// Where the finished file ended up (the gallery), once copied.
    gallery: Option<Result<PathBuf, String>>,
}

/// Timeline gesture in progress.
#[derive(Clone, Copy)]
enum TlDrag {
    /// Direction not known yet; `resume` restarts playback afterwards.
    Undecided {
        resume: bool,
    },
    Scrub {
        resume: bool,
    },
    Scroll {
        resume: bool,
    },
    Key(usize, usize),
}

pub struct Mobile {
    st: State,
    screen: Screen,
    sheet: Option<Sheet>,
    add_open: bool,
    /// The easing page of the selected key is showing.
    ease_view: bool,
    /// The intro/outro cards are selected (they are not a `State` selection).
    sel_cards: bool,
    /// Timeline width in ms.
    tl_ms: f64,
    tl_scroll: f32,
    tl_drag: Option<TlDrag>,
    /// The layer being moved, pinched or twisted on the preview.
    layer_touch: Option<usize>,
    logo: Option<egui::TextureHandle>,
    /// The library project whose long-press menu is open.
    menu_for: Option<crate::library::Meta>,
    toast: Option<(String, Instant)>,
    seen_status: String,
    export: Option<ExportRun>,
    /// Photo visibility to restore when the photo layer's eye is turned back on.
    photo_level: f32,
    /// The project being opened from a file, by the project path before the picker.
    opening: Option<Option<PathBuf>>,
    focused: bool,
    /// Keyboard height last frame, in points.
    keyboard: f32,
    keyboard_moved: bool,
}

impl Mobile {
    pub fn new(ctx: &egui::Context, platform: Arc<dyn Platform>) -> Mobile {
        apply(ctx);
        let mut st = State::new(ctx, platform, &Args::default());
        st.status.clear();
        Mobile {
            st,
            screen: Screen::Home,
            sheet: None,
            add_open: false,
            ease_view: false,
            sel_cards: false,
            tl_ms: 8000.0,
            tl_scroll: 0.0,
            tl_drag: None,
            layer_touch: None,
            logo: None,
            menu_for: None,
            toast: None,
            seen_status: String::new(),
            export: None,
            photo_level: 0.35,
            opening: None,
            focused: true,
            keyboard: 0.0,
            keyboard_moved: false,
        }
    }

    /// Draws one frame into the whole window.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.lifecycle(&ctx);
        self.st.begin_frame(&ctx);
        self.track_export();
        if let Some(before) = self.opening.clone()
            && self.st.picking.is_none()
        {
            self.opening = None;
            if self.st.path != before && self.st.path.is_some() {
                // the phone keeps every project in its library, so an opened file is imported
                if self.st.lib.offer_import {
                    self.st.import_into_library();
                }
                self.enter_editor();
            }
        }
        let back = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::BrowserBack));

        let full = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        let ins = self.st.platform.insets();
        let keyboard = (ins.keyboard / ppp).max(0.0);
        self.keyboard_moved = (keyboard - self.keyboard).abs() > 0.5;
        if self.keyboard_moved {
            ctx.request_repaint();
        }
        self.keyboard = keyboard;
        let bottom = (ins.bottom / ppp).max(keyboard);
        let safe = Rect::from_min_max(
            pos2(full.left() + ins.left / ppp, full.top() + ins.top / ppp),
            pos2(full.right() - ins.right / ppp, full.bottom() - bottom),
        );
        ui.painter().rect_filled(full, 0.0, BG);
        match self.screen {
            Screen::Home => self.home(ui, safe, back),
            Screen::Editor => self.editor(ui, safe, back),
        }
        self.draw_toast(&ctx, safe);
        self.st.library_dialogs(&ctx);
        self.st.after_frame(&ctx);
    }

    /// Pauses and autosaves when the app goes to the background (it loses window focus first).
    fn lifecycle(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.focused && !focused {
            self.on_background();
        }
        self.focused = focused;
    }

    /// Stops sound and saves the open project; for when the app is hidden.
    pub fn on_background(&mut self) {
        self.st.pause_playback();
        self.st.finish_tap();
        if self.screen == Screen::Editor {
            self.autosave();
        }
    }

    /// Saves the project into its library entry when it has changes (the phone has no Save
    /// button: leaving the editor or the app saves). Returns false when that failed.
    fn autosave(&mut self) -> bool {
        if !self.st.dirty() {
            return true;
        }
        let Some(path) = self.st.path.clone().or_else(|| self.st.lib_save_target()) else { return false };
        let status = std::mem::take(&mut self.st.status);
        let ok = self.st.save_to(path);
        if ok {
            self.st.status = status;
        }
        self.seen_status = self.st.status.clone();
        self.st.lib.reload();
        ok
    }

    fn enter_editor(&mut self) {
        self.screen = Screen::Editor;
        self.sheet = None;
        self.add_open = false;
        self.ease_view = false;
        self.sel_cards = false;
        self.tl_ms = 8000.0;
        self.tl_scroll = 0.0;
        self.tl_drag = None;
        self.layer_touch = None;
        self.export = None;
    }

    fn leave_editor(&mut self) {
        self.st.pause_playback();
        self.st.finish_tap();
        let saved = self.autosave();
        self.clear_selection();
        if saved {
            // closes the project, so renaming or deleting it from Home cannot race the editor
            let status = std::mem::take(&mut self.st.status);
            self.st.new_project();
            self.st.status = status;
        }
        self.screen = Screen::Home;
        self.sheet = None;
        self.add_open = false;
        self.st.lib.reload();
    }

    fn clear_selection(&mut self) {
        self.st.sel_line = None;
        self.st.sel_key = None;
        self.st.key_drag = None;
        self.st.sel_media = None;
        self.st.sel_layer = None;
        self.layer_touch = None;
        self.sel_cards = false;
        self.ease_view = false;
    }

    /// Copies a finished export into the gallery once.
    fn track_export(&mut self) {
        let Some(run) = &mut self.export else { return };
        if run.id.is_none() {
            run.id = self.st.queue.jobs.iter().map(|j| j.id).filter(|&id| id > run.after).min();
        }
        let Some(job) = run.id.and_then(|id| self.st.queue.jobs.iter().find(|j| j.id == id)) else { return };
        if run.gallery.is_none() && matches!(job.status, crate::queue::Status::Done { .. }) {
            run.gallery = Some(if job.out.is_dir() { Ok(job.out.clone()) } else { self.st.platform.save_to_gallery(&job.out) });
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context, safe: Rect) {
        if self.st.status != self.seen_status {
            self.seen_status = self.st.status.clone();
            if !self.seen_status.trim().is_empty() {
                self.toast = Some((self.seen_status.clone(), Instant::now()));
            }
        }
        let Some((text, at)) = &self.toast else { return };
        let age = at.elapsed().as_secs_f32();
        if age > 3.5 {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        let alpha = (3.5 - age).clamp(0.0, 0.3) / 0.3;
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("toast")));
        let max_w = safe.width() - 48.0;
        let galley = painter.layout(text.clone(), FontId::proportional(14.0), TEXT.gamma_multiply(alpha), max_w - 32.0);
        let size = galley.size() + vec2(32.0, 22.0);
        let bottom = if self.screen == Screen::Editor && self.sheet.is_none() { safe.bottom() - 100.0 } else { safe.bottom() - 24.0 };
        let rect = Rect::from_center_size(pos2(safe.center().x, bottom - size.y / 2.0), size);
        painter.rect_filled(rect.translate(vec2(0.0, 2.0)), 14.0, Color32::from_black_alpha((90.0 * alpha) as u8));
        painter.rect_filled(rect, 14.0, Color32::from_rgb(0x3a, 0x3c, 0x41).gamma_multiply(alpha));
        painter.galley(rect.min + vec2(16.0, 11.0), galley, TEXT);
    }

    /// Time label for the playhead: mm:ss.cc from the start of the video.
    fn clock(&self) -> String {
        crate::fmt_time(self.st.now_t() - self.st.editor_span().0)
    }
}

impl eframe::App for Mobile {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.on_background();
        self.st.on_exit();
    }
}

/// Paints `text` centred in `rect`, cut off at its edges.
fn text_in(p: &egui::Painter, rect: Rect, text: &str, size: f32, color: Color32) {
    p.with_clip_rect(rect).text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(size), color);
}
