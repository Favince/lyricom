//! The desktop editor, laid out like a desktop video editor: a title bar with the menus and
//! Export, the asset library on the left, the player in the middle, the inspector on the right,
//! the timeline along the bottom and a status line under it.

mod home;
mod platform;

pub use platform::Desktop;

use crate::mobile::widgets::{Icon, paint_icon};
use crate::preview::Quality;
use crate::theme::{self, *};
use crate::{After, Args, State, Tab};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, UiBuilder, Vec2, pos2, vec2,
};
use std::sync::Arc;

const TITLE_H: f32 = 42.0;
/// Width of the library's icon strip.
const STRIP_W: f32 = 64.0;

/// Starts the desktop app with the command-line options of this process.
pub fn run() -> eframe::Result {
    let args = Args::parse();
    let mut viewport =
        egui::ViewportBuilder::default().with_inner_size([1500.0, 920.0]).with_min_inner_size([1100.0, 640.0]).with_title("Lyricom");
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("Lyricom", options, Box::new(|cc| Ok(Box::new(App::new(cc, args)))))
}

/// What the shell shows, apart from the project.
struct Shell {
    library_tab: Tab,
    project_tab: Tab,
    export_open: bool,
    fullscreen: bool,
    /// Full screen as last sent to the window.
    window_fullscreen: bool,
    show_library: bool,
    show_inspector: bool,
    show_timeline: bool,
    /// Bumped by View > Reset layout so the panels start again at their default sizes.
    layout: u32,
    /// The project name being edited in the title bar.
    renaming: Option<String>,
    logo: Option<egui::TextureHandle>,
    /// The start screen is showing instead of the editor.
    home: bool,
    /// `State::lib.generation` when the start screen came up; a project loaded since leaves it.
    home_gen: u64,
}

impl Shell {
    fn focus(&mut self, tab: Tab) {
        if tab.is_library() {
            self.library_tab = tab;
            self.show_library = true;
        } else if Tab::PROJECT.contains(&tab) {
            self.project_tab = tab;
            self.show_inspector = true;
        } else {
            self.export_open = true;
        }
    }
}

struct App {
    st: State,
    sh: Shell,
}

impl App {
    fn new(cc: &eframe::CreationContext, args: Args) -> App {
        theme::apply(&cc.egui_ctx);
        let platform = Arc::new(Desktop::new(cc.egui_ctx.clone()));
        let logo = image::load_from_memory(include_bytes!("../../../assets/icon/lyricom-256.png")).ok().map(|img| {
            let img = img.resize(64, 64, image::imageops::FilterType::Lanczos3).into_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            cc.egui_ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR)
        });
        let sh = Shell {
            library_tab: Tab::Media,
            project_tab: Tab::Basic,
            export_open: false,
            fullscreen: false,
            window_fullscreen: false,
            show_library: true,
            show_inspector: true,
            show_timeline: true,
            layout: 0,
            renaming: None,
            logo,
            home: args.open.is_none(),
            home_gen: 0,
        };
        let st = State::new(&cc.egui_ctx, platform, &args);
        let mut app = App { st, sh };
        app.sh.home_gen = app.st.lib.generation;
        // the start screen has no project to announce (font / ffmpeg warnings stay)
        if app.sh.home && app.st.status == "New project." {
            app.st.status.clear();
        }
        app
    }

    // ---- title bar ----

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)), |ui| {
            if let Some(logo) = &self.sh.logo {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(logo.id(), Vec2::splat(22.0))));
            }
            ui.label(RichText::new("Lyricom").strong().size(14.0).color(Color32::WHITE));
            ui.add_space(8.0);
            egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
        });

        // the project name, centred; click to rename
        let centre = Rect::from_center_size(rect.center(), vec2(320.0f32.min(rect.width() * 0.3), 28.0));
        ui.scope_builder(UiBuilder::new().max_rect(centre).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)), |ui| {
            match &mut self.sh.renaming {
                Some(buf) => {
                    let r = ui.add(egui::TextEdit::singleline(buf).align(Align2::CENTER_CENTER).desired_width(centre.width()));
                    if !r.has_focus() && !r.lost_focus() {
                        r.request_focus();
                    }
                    if r.lost_focus() {
                        let name = buf.trim().to_string();
                        if name != self.st.project.look.title {
                            self.st.project.look.title = name;
                            self.st.discrete = true;
                        }
                        self.sh.renaming = None;
                    }
                }
                None => {
                    let (r, resp) = ui.allocate_exact_size(centre.size(), Sense::click());
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(r, 6.0, FIELD);
                    }
                    let title = self.st.project.look.title.trim();
                    let name = if title.is_empty() { "Untitled" } else { title };
                    let g = p.layout_no_wrap(name.to_string(), FontId::proportional(13.5), Color32::WHITE);
                    let w = g.size().x.min(r.width() - 30.0);
                    let x = r.center().x - w / 2.0;
                    p.with_clip_rect(r.shrink2(vec2(14.0, 0.0))).galley(pos2(x, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
                    if self.st.dirty() {
                        p.circle_filled(pos2(x + w + 9.0, r.center().y), 3.0, SILVER_DIM);
                    }
                    let tip = if self.st.dirty() { "Unsaved changes. Click to rename." } else { "Click to rename" };
                    if resp.on_hover_text(tip).clicked() {
                        self.sh.renaming = Some(self.st.project.look.title.clone());
                    }
                }
            }
        });

        ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, resp) = ui.allocate_exact_size(vec2(96.0, 30.0), Sense::click());
            let fill = if resp.is_pointer_button_down_on() {
                CYAN.gamma_multiply(0.8)
            } else if resp.hovered() {
                CYAN.gamma_multiply(0.9)
            } else {
                CYAN
            };
            ui.painter().rect_filled(r, 6.0, fill);
            paint_icon(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0, r.center().y), Vec2::splat(16.0)), Icon::Export, INK);
            ui.painter().text(pos2(r.left() + 38.0, r.center().y), Align2::LEFT_CENTER, "Export", FontId::proportional(13.5), INK);
            if resp.on_hover_text("Render the video (Ctrl+M adds it to the queue)").clicked() {
                self.sh.export_open = true;
            }
            if ui.add(egui::Button::new("Save").min_size(vec2(60.0, 30.0))).on_hover_text("Ctrl+S").clicked() {
                self.st.save();
            }
            ui.add(egui::Separator::default().vertical().spacing(8.0));
            if icon_button(ui, Icon::Redo, "Redo (Ctrl+Y)", self.st.can_redo(), false).clicked() {
                self.st.redo();
            }
            if icon_button(ui, Icon::Undo, "Undo (Ctrl+Z)", self.st.can_undo(), false).clicked() {
                self.st.undo();
            }
        });
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.st;
        ui.menu_button("File", |ui| {
            ui.set_min_width(230.0);
            if item(ui, "Home", "") {
                st.guard(After::Home);
            }
            ui.separator();
            if item(ui, "New", "Ctrl+N") {
                st.guard(After::New);
            }
            if item(ui, "Open...", "Ctrl+O") {
                st.guard(After::Open(None));
            }
            ui.add_enabled_ui(!st.prefs.recent.is_empty(), |ui| {
                ui.menu_button("Open Recent", |ui| {
                    for p in st.prefs.recent.clone() {
                        let label = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                            st.guard(After::Open(Some(p)));
                        }
                    }
                    ui.separator();
                    if ui.button("Clear list").clicked() {
                        st.prefs.recent.clear();
                        st.prefs.save();
                    }
                });
            });
            ui.separator();
            if item(ui, "Save", "Ctrl+S") {
                st.save();
            }
            if item(ui, "Save As...", "Ctrl+Shift+S") {
                st.save_as();
            }
            let outside = st.path.as_ref().is_some_and(|p| !st.is_lib_file(p));
            if ui
                .add_enabled(outside, egui::Button::new("Import into library"))
                .on_hover_text("Copies the project and its media into the library")
                .clicked()
            {
                st.import_into_library();
            }
            if ui.add_enabled(st.can_restore_version(), egui::Button::new("Restore version...")).clicked() {
                st.show_versions();
            }
            ui.separator();
            if ui.add_enabled(!st.lib.busy, egui::Button::new("Back up all projects...")).clicked() {
                st.backup(None);
            }
            if ui.add_enabled(!st.lib.busy, egui::Button::new("Restore backup...")).clicked() {
                st.restore_backup();
            }
            ui.separator();
            if item(ui, "Import song...", "") {
                st.import_song();
            }
            if item(ui, "Import lyrics...", "") {
                st.import_lyrics();
            }
            if item(ui, "Add photos...", "") {
                st.add_photos();
            }
            ui.separator();
            if item(ui, "Export...", "") {
                self.sh.export_open = true;
            }
            if item(ui, "Add to Render Queue", "Ctrl+M") {
                st.add_to_queue();
            }
            if item(ui, "Save covers...", "") {
                st.save_covers();
            }
            ui.separator();
            if item(ui, "Exit", "Alt+F4") {
                st.guard(After::Exit);
            }
        });
        ui.menu_button("Edit", |ui| {
            ui.set_min_width(230.0);
            if ui.add_enabled(st.can_undo(), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                st.undo();
            }
            if ui.add_enabled(st.can_redo(), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                st.redo();
            }
            ui.separator();
            let idle = st.tap.is_none();
            if ui.add_enabled(idle, egui::Button::new("Lyrics \u{2192} code")).clicked() {
                st.lyrics_to_code();
            }
            if ui.add_enabled(idle, egui::Button::new("Clear sync times")).clicked() {
                st.clear_times();
            }
            if ui.add_enabled(idle && st.audio_clip().is_some(), egui::Button::new("Tap sync")).clicked() {
                st.start_tap();
            }
        });
        ui.menu_button("View", |ui| {
            ui.set_min_width(230.0);
            ui.checkbox(&mut self.sh.show_library, "Library");
            ui.checkbox(&mut self.sh.show_inspector, "Inspector");
            ui.checkbox(&mut self.sh.show_timeline, "Timeline");
            ui.separator();
            if item(ui, "Full-screen preview", "Esc to leave") {
                self.sh.fullscreen = true;
            }
            ui.menu_button("Preview quality", |ui| {
                for q in Quality::ALL {
                    if ui.add(egui::Button::new(q.label()).selected(st.quality == q)).clicked() {
                        st.quality = q;
                        st.preview.dirty = true;
                    }
                }
            });
            ui.separator();
            if ui.button("Reset layout").clicked() {
                self.sh.layout += 1;
                self.sh.show_library = true;
                self.sh.show_inspector = true;
                self.sh.show_timeline = true;
            }
        });
        ui.menu_button("Help", |ui| {
            ui.set_min_width(200.0);
            if ui.button("Keyboard shortcuts").clicked() {
                st.show_keys = true;
            }
            if ui.button("About Lyricom").clicked() {
                st.show_about = true;
            }
        });
    }

    // ---- library ----

    fn library(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let strip = Rect::from_min_max(full.min, pos2(full.left() + STRIP_W, full.bottom()));
        let p = ui.painter();
        p.rect_filled(strip, egui::CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, BAR);
        p.vline(strip.right() - 0.5, strip.y_range(), egui::Stroke::new(1.0, EDGE));
        let mut y = strip.top() + 6.0;
        let step = ((strip.height() - 12.0) / Tab::LIBRARY.len() as f32).clamp(36.0, 56.0);
        for tab in Tab::LIBRARY {
            let r = Rect::from_min_size(pos2(strip.left() + 6.0, y), vec2(STRIP_W - 12.0, step - 4.0));
            y += step;
            let resp = ui.interact(r, ui.scope_id().with(("library_tab", tab)), Sense::click());
            let on = self.sh.library_tab == tab;
            let p = ui.painter();
            if on {
                p.rect_filled(r, 7.0, CYAN_DIM);
            } else if resp.hovered() {
                p.rect_filled(r, 7.0, FIELD);
            }
            let color = if on {
                CYAN
            } else if resp.hovered() {
                Color32::WHITE
            } else {
                SILVER_DIM
            };
            let icon = match tab {
                Tab::Media => Icon::Image,
                Tab::Lyrics => Icon::Lines,
                Tab::Text => Icon::Text,
                Tab::Layers => Icon::Sliders,
                Tab::Effects => Icon::Sparkle,
                Tab::Camera => Icon::Camera,
                _ => Icon::Cover,
            };
            let icon_size = if step >= 47.0 { 20.0 } else { 14.0 };
            paint_icon(p, Rect::from_center_size(pos2(r.center().x, r.top() + r.height() * 0.34), Vec2::splat(icon_size)), icon, color);
            p.text(pos2(r.center().x, r.bottom() - 8.0), Align2::CENTER_CENTER, tab.label(), FontId::proportional(11.0), color);
            if resp.clicked() {
                self.sh.library_tab = tab;
            }
        }

        let content = Rect::from_min_max(pos2(strip.right(), full.top()), full.max);
        let mut cui = ui.new_child(UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)));
        let tab = self.sh.library_tab;
        header(&mut cui, |ui| title(ui, tab.label()));
        if tab == Tab::Lyrics {
            // the lyrics editor sizes itself to the panel, so it gets no outer scroll area
            egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(&mut cui, |ui| {
                ui.set_width(ui.available_width());
                self.st.panel_lyrics(ui);
            });
            return;
        }
        body(&mut cui, ("library", tab), |ui| match tab {
            Tab::Media => self.st.panel_media(ui),
            Tab::Text => self.st.panel_text(ui),
            Tab::Layers => self.st.panel_layer_list(ui),
            Tab::Effects => self.st.panel_effects(ui),
            Tab::Camera => self.st.panel_camera(ui),
            _ => self.st.panel_cover(ui),
        });
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.sh.export_open {
            return;
        }
        let w = 640.0f32.min(ctx.content_rect().width() - 48.0);
        let mut close = false;
        let frame = egui::Frame::new().fill(PANEL).stroke(egui::Stroke::new(1.0, EDGE)).corner_radius(12.0).inner_margin(20.0);
        let m = egui::Modal::new(Id::unique("export_dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(w);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Export").size(17.0).strong().color(Color32::WHITE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = icon_button(ui, Icon::Close, "Close (Esc)", true, false).clicked();
                });
            });
            ui.add_space(6.0);
            self.st.panel_export(ui);
        });
        if close || (m.should_close() && self.st.picking.is_none()) {
            self.sh.export_open = false;
        }
    }
}

/// A menu entry with a shortcut hint. Returns true when clicked.
fn item(ui: &mut egui::Ui, text: &str, keys: &str) -> bool {
    ui.add(egui::Button::new(text).shortcut_text(RichText::new(keys).color(SILVER_DIM))).clicked()
}

/// A panel's frame: the window background around a rounded panel card. `m` is the gap on each
/// side (left, right, top, bottom).
fn frame(m: [i8; 4]) -> egui::Frame {
    egui::Frame::new().fill(BG).inner_margin(Margin { left: m[0], right: m[1], top: m[2], bottom: m[3] })
}

/// The rounded panel card inside a frame.
fn card_ui(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 8.0, PANEL);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add(&mut child);
    ui.allocate_rect(rect, Sense::hover());
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.st.on_exit();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Esc leaves the full-screen preview before it clears the selection
        if self.sh.fullscreen && self.st.confirm.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.sh.fullscreen = false;
        }
        self.st.begin_frame(&ctx);
        if std::mem::take(&mut self.st.lib.want_home) {
            self.sh.home = true;
            self.sh.home_gen = self.st.lib.generation;
            self.sh.fullscreen = false;
            self.sh.export_open = false;
            if self.sh.window_fullscreen {
                self.sh.window_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        } else if self.sh.home && self.st.lib.generation != self.sh.home_gen {
            // New, Open, a card or Recover loaded a project
            self.sh.home = false;
        }
        if self.sh.home {
            self.home(ui);
            self.st.end_frame(&ctx);
            return;
        }
        if let Some(tab) = self.st.focus_tab.take() {
            self.sh.focus(tab);
        }
        if self.sh.fullscreen != self.sh.window_fullscreen {
            self.sh.window_fullscreen = self.sh.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.sh.fullscreen));
        }

        let layout_id = self.sh.layout;
        if self.sh.fullscreen {
            egui::CentralPanel::no_frame().frame(frame([0, 0, 0, 0])).show(ui, |ui| {
                card_ui(ui, |ui| self.st.panel_viewer(ui, &mut self.sh.fullscreen));
            });
        } else {
            let screen = ctx.content_rect();
            egui::Panel::top("title")
                .exact_size(TITLE_H)
                .frame(egui::Frame::new().fill(BAR).inner_margin(Margin::symmetric(10, 0)))
                .show(ui, |ui| self.title_bar(ui));
            egui::Panel::bottom("status")
                .exact_size(24.0)
                .frame(egui::Frame::new().fill(BAR).inner_margin(Margin::symmetric(12, 0)))
                .show(ui, |ui| self.st.status_bar(ui));
            if self.sh.show_timeline {
                egui::Panel::bottom(("timeline", layout_id))
                    .resizable(true)
                    .show_separator_line(false)
                    .default_size((screen.height() * 0.34).max(200.0))
                    .size_range(160.0..=(screen.height() * 0.45).max(200.0))
                    .frame(frame([4, 4, 2, 4]))
                    .show(ui, |ui| card_ui(ui, |ui| self.st.panel_timeline(ui)));
            }
            if self.sh.show_library {
                egui::Panel::left(("library", layout_id))
                    .resizable(true)
                    .show_separator_line(false)
                    .default_size((screen.width() * 0.23).clamp(320.0, 520.0))
                    .size_range(300.0..=(screen.width() * 0.4).max(320.0))
                    .frame(frame([4, 2, 4, 2]))
                    .show(ui, |ui| card_ui(ui, |ui| self.library(ui)));
            }
            if self.sh.show_inspector {
                egui::Panel::right(("inspector", layout_id))
                    .resizable(true)
                    .show_separator_line(false)
                    .default_size((screen.width() * 0.22).clamp(300.0, 480.0))
                    .size_range(280.0..=(screen.width() * 0.4).max(300.0))
                    .frame(frame([2, 4, 4, 2]))
                    .show(ui, |ui| card_ui(ui, |ui| self.st.panel_inspector(ui, &mut self.sh.project_tab)));
            }
            let m = [
                if self.sh.show_library { 2 } else { 4 },
                if self.sh.show_inspector { 2 } else { 4 },
                4,
                if self.sh.show_timeline { 2 } else { 4 },
            ];
            egui::CentralPanel::no_frame().frame(frame(m)).show(ui, |ui| {
                card_ui(ui, |ui| self.st.panel_viewer(ui, &mut self.sh.fullscreen));
            });
        }
        self.export_dialog(&ctx);
        self.st.end_frame(&ctx);
    }
}

/// Window icon from the bundled PNG.
fn icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../../../assets/icon/lyricom-256.png")).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}
