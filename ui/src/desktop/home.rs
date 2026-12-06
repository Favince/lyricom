//! The start screen: shown on launch (no project given) and from File > Home. A big New project
//! card with quick actions, then the project library as a searchable grid of cover cards; each
//! card opens on click and has a menu (right-click or the dots): Open, Rename, Duplicate, Delete,
//! Export backup.

use super::{App, TITLE_H, item};
use crate::library::{self, Meta, THUMB_UV, UNDO_FOR};
use crate::mobile::widgets::{Icon, paint_icon};
use crate::theme::*;
use crate::{After, Tab};
use eframe::egui::{self, Align, Align2, Color32, FontId, Id, Layout, Margin, Rect, RichText, Sense, Stroke, UiBuilder, Vec2, pos2, vec2};

const CARD_W: f32 = 196.0;
const GAP: f32 = 18.0;
const MAX_W: f32 = 1240.0;

#[derive(Clone, Copy)]
enum CardAction {
    Open,
    Rename,
    Duplicate,
    Delete,
    Backup,
}

impl App {
    /// Draws the start screen into the whole window.
    pub(super) fn home(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("home_title").exact_size(TITLE_H).frame(egui::Frame::new().fill(BAR).inner_margin(Margin::symmetric(10, 0))).show(
            ui,
            |ui| {
                ui.scope_builder(UiBuilder::new().max_rect(ui.max_rect()).layout(Layout::left_to_right(Align::Center)), |ui| {
                    if let Some(logo) = &self.sh.logo {
                        ui.add(egui::Image::new(egui::load::SizedTexture::new(logo.id(), Vec2::splat(22.0))));
                    }
                    ui.label(RichText::new("Lyricom").strong().size(14.0).color(Color32::WHITE));
                    ui.add_space(8.0);
                    egui::MenuBar::new().ui(ui, |ui| self.home_menus(ui));
                });
            },
        );
        egui::Panel::bottom("home_status")
            .exact_size(24.0)
            .frame(egui::Frame::new().fill(BAR).inner_margin(Margin::symmetric(12, 0)))
            .show(ui, |ui| self.st.status_bar(ui));
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(BG)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("home_scroll").auto_shrink([false, false]).show(ui, |ui| {
                let full = ui.available_width();
                let w = (full - 64.0).min(MAX_W);
                ui.horizontal(|ui| {
                    ui.add_space(((full - w) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        ui.add_space(28.0);
                        self.home_hero(ui, w);
                        ui.add_space(34.0);
                        self.home_grid(ui, w);
                        ui.add_space(40.0);
                    });
                });
            });
        });
        self.undo_toast(&ctx);
    }

    fn home_menus(&mut self, ui: &mut egui::Ui) {
        let st = &mut self.st;
        ui.menu_button("File", |ui| {
            ui.set_min_width(230.0);
            if item(ui, "New project", "Ctrl+N") {
                st.guard(After::New);
            }
            if item(ui, "Open file...", "Ctrl+O") {
                st.guard(After::Open(None));
            }
            ui.separator();
            if ui.add_enabled(!st.lib.busy, egui::Button::new("Back up all projects...")).clicked() {
                st.backup(None);
            }
            if ui.add_enabled(!st.lib.busy, egui::Button::new("Restore backup...")).clicked() {
                st.restore_backup();
            }
            ui.separator();
            if item(ui, "Exit", "Alt+F4") {
                st.guard(After::Exit);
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

    /// The New project card and the quick actions beside it.
    fn home_hero(&mut self, ui: &mut egui::Ui, w: f32) {
        let h = 150.0;
        let tiles = 3.0;
        let tile_w = ((w - 380.0 - GAP * tiles) / tiles).clamp(150.0, 230.0);
        let new_w = w - (tile_w + GAP) * tiles;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let (r, resp) = ui.allocate_exact_size(vec2(new_w, h), Sense::click());
            let p = ui.painter();
            let fill = if resp.is_pointer_button_down_on() {
                CYAN.gamma_multiply(0.8)
            } else if resp.hovered() {
                CYAN.gamma_multiply(0.92)
            } else {
                CYAN
            };
            p.rect_filled(r, 14.0, fill);
            let c = pos2(r.left() + 64.0, r.center().y);
            p.circle_filled(c, 30.0, INK);
            paint_icon(p, Rect::from_center_size(c, Vec2::splat(26.0)), Icon::Plus, CYAN);
            p.text(pos2(r.left() + 116.0, r.center().y - 13.0), Align2::LEFT_CENTER, "New project", FontId::proportional(24.0), INK);
            p.text(
                pos2(r.left() + 116.0, r.center().y + 17.0),
                Align2::LEFT_CENTER,
                "Song + lyrics into a typing video",
                FontId::proportional(14.0),
                INK.gamma_multiply(0.75),
            );
            if resp.on_hover_text("Ctrl+N").clicked() {
                self.st.guard(After::New);
            }

            let idle = !self.st.lib.busy && self.st.picking.is_none();
            let any = self.st.home_has_projects();
            for (icon, label, sub, on, k) in [
                (Icon::Folder, "Open file", "A .lyricom file anywhere", idle, 0),
                (Icon::File, "Restore backup", "Projects from a .zip", idle, 1),
                (Icon::Save, "Back up all", "Every project into one .zip", idle && any, 2),
            ] {
                let (r, resp) = ui.allocate_exact_size(vec2(tile_w, h), if on { Sense::click() } else { Sense::hover() });
                let p = ui.painter();
                p.rect_filled(r, 14.0, if on && resp.hovered() { FIELD } else { PANEL });
                p.rect_stroke(r, 14.0, Stroke::new(1.0, EDGE), egui::StrokeKind::Inside);
                let ink = if on { Color32::WHITE } else { MUTED };
                paint_icon(
                    p,
                    Rect::from_min_size(pos2(r.left() + 20.0, r.top() + 22.0), Vec2::splat(26.0)),
                    icon,
                    if on { CYAN } else { MUTED },
                );
                p.text(pos2(r.left() + 20.0, r.bottom() - 46.0), Align2::LEFT_CENTER, label, FontId::proportional(16.0), ink);
                p.with_clip_rect(r.shrink(8.0)).text(
                    pos2(r.left() + 20.0, r.bottom() - 24.0),
                    Align2::LEFT_CENTER,
                    sub,
                    FontId::proportional(12.5),
                    SILVER_DIM,
                );
                if resp.clicked() {
                    match k {
                        0 => self.st.guard(After::Open(None)),
                        1 => self.st.restore_backup(),
                        _ => self.st.backup(None),
                    }
                }
            }
        });
    }

    fn home_grid(&mut self, ui: &mut egui::Ui, w: f32) {
        let items = self.st.home_items();
        let any = self.st.home_has_projects();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Projects").size(19.0).strong().color(Color32::WHITE));
            if any {
                let n = self.st.lib.store.as_ref().map_or(0, |s| s.list().len());
                ui.label(RichText::new(n.to_string()).size(14.0).color(MUTED));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if any {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.st.lib.home.search)
                            .hint_text("Search projects")
                            .desired_width(260.0)
                            .margin(Margin::symmetric(10, 6)),
                    );
                }
            });
        });
        ui.add_space(14.0);
        if !any {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No projects yet").size(17.0).color(SILVER));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Start one with New project. Everything you make is kept here and saved as you work.").color(SILVER_DIM),
                );
            });
            return;
        }
        if items.is_empty() {
            ui.label(RichText::new("No project matches the search.").color(SILVER_DIM));
            return;
        }
        let cols = (((w + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        let card_w = ((w - GAP * (cols as f32 - 1.0)) / cols as f32).min(CARD_W * 1.25);
        let mut act = None;
        for row in items.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for m in row {
                    let tex = self.st.home_thumb(ui.ctx(), m);
                    if let Some(a) = card(ui, m, tex.as_ref(), card_w) {
                        act = Some((a, m.clone()));
                    }
                }
            });
            ui.add_space(GAP);
        }
        if let Some((a, m)) = act {
            match a {
                CardAction::Open => {
                    if self.st.open_entry(&m.id) {
                        self.sh.focus(Tab::Media);
                    }
                }
                CardAction::Rename => self.st.lib.home.renaming = Some((m.id.clone(), m.title.clone())),
                CardAction::Duplicate => self.st.home_duplicate(&m.id),
                CardAction::Delete => self.st.lib.home.deleting = Some((m.id.clone(), m.name().to_string())),
                CardAction::Backup => self.st.backup(Some(m.id.clone())),
            }
        }
    }

    /// "Deleted X   Undo" at the bottom for a few seconds after a delete.
    fn undo_toast(&mut self, ctx: &egui::Context) {
        let Some((_, title, at)) = &self.st.lib.home.undo else { return };
        if at.elapsed() > UNDO_FOR {
            self.st.lib.home.undo = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let title = title.clone();
        let mut undo = false;
        egui::Area::new(Id::unique("home_undo")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0)).order(egui::Order::Foreground).show(
            ctx,
            |ui| {
                egui::Frame::new()
                    .fill(FIELD)
                    .stroke(Stroke::new(1.0, EDGE))
                    .corner_radius(8.0)
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Deleted {title}")).color(SILVER));
                            ui.add_space(10.0);
                            undo = ui.add(egui::Button::new(RichText::new("Undo").color(CYAN).strong()).frame(false)).clicked();
                        });
                    });
            },
        );
        if undo {
            self.st.home_undo_delete();
        }
    }
}

/// One project card. Returns what was asked for.
fn card(ui: &mut egui::Ui, m: &Meta, tex: Option<&egui::TextureHandle>, w: f32) -> Option<CardAction> {
    let thumb_h = (w * 4.0 / 3.0).round();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, thumb_h + 70.0), Sense::click());
    let hovered = resp.hovered() || resp.context_menu_opened();
    let p = ui.painter();
    p.rect_filled(rect, 10.0, if hovered { FIELD } else { PANEL });
    let thumb = Rect::from_min_size(rect.min, vec2(w, thumb_h));
    let top = egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
    match tex {
        Some(t) => {
            egui::Image::new(egui::load::SizedTexture::new(t.id(), thumb.size())).uv(THUMB_UV).corner_radius(top).paint_at(ui, thumb);
        }
        None => {
            p.rect_filled(thumb, top, BAR);
            paint_icon(p, Rect::from_center_size(thumb.center(), Vec2::splat(34.0)), Icon::Code, CYAN);
        }
    }
    let p = ui.painter();
    if m.duration_s > 0.0 {
        let g = p.layout_no_wrap(library::minutes(m.duration_s), FontId::proportional(11.5), Color32::WHITE);
        let pill = Rect::from_min_size(pos2(thumb.right() - g.size().x - 22.0, thumb.bottom() - 28.0), vec2(g.size().x + 14.0, 20.0));
        p.rect_filled(pill, 4.0, Color32::from_black_alpha(170));
        p.galley(pos2(pill.left() + 7.0, pill.center().y - g.size().y / 2.0), g, Color32::WHITE);
    }
    let text = Rect::from_min_max(pos2(rect.left() + 12.0, thumb.bottom() + 8.0), pos2(rect.right() - 10.0, rect.bottom()));
    let clip = p.with_clip_rect(text);
    clip.text(pos2(text.left(), text.top() + 10.0), Align2::LEFT_CENTER, m.name(), FontId::proportional(14.5), Color32::WHITE);
    let artist = if m.artist.is_empty() { format!("{} lines", m.lines) } else { m.artist.clone() };
    clip.text(pos2(text.left(), text.top() + 30.0), Align2::LEFT_CENTER, artist, FontId::proportional(12.5), SILVER_DIM);
    clip.text(
        pos2(text.left(), text.top() + 48.0),
        Align2::LEFT_CENTER,
        library::ago(library::now_ms(), m.modified_ms),
        FontId::proportional(11.5),
        MUTED,
    );
    p.rect_stroke(rect, 10.0, Stroke::new(1.0, if hovered { CYAN.gamma_multiply(0.7) } else { EDGE }), egui::StrokeKind::Inside);

    let mut act = None;
    let menu = |ui: &mut egui::Ui, act: &mut Option<CardAction>| {
        ui.set_min_width(170.0);
        for (label, a) in [("Open", CardAction::Open), ("Rename...", CardAction::Rename), ("Duplicate", CardAction::Duplicate)] {
            if ui.button(label).clicked() {
                *act = Some(a);
            }
        }
        if ui.button("Export backup...").clicked() {
            *act = Some(CardAction::Backup);
        }
        ui.separator();
        if ui.button(RichText::new("Delete...").color(RED)).clicked() {
            *act = Some(CardAction::Delete);
        }
    };
    // the dots show on hover; the menu is also on right-click
    let dots = Rect::from_center_size(pos2(thumb.right() - 20.0, thumb.top() + 20.0), vec2(28.0, 24.0));
    let mut dots_clicked = false;
    {
        ui.scope_builder(UiBuilder::new().max_rect(dots), |ui| {
            ui.spacing_mut().button_padding = vec2(6.0, 1.0);
            let r = ui.menu_button(RichText::new("\u{22ef}").size(16.0).color(Color32::WHITE), |ui| menu(ui, &mut act));
            dots_clicked = r.response.clicked();
        });
    }
    resp.context_menu(|ui| menu(ui, &mut act));
    if resp.clicked() && !dots_clicked {
        act = Some(CardAction::Open);
    }
    resp.on_hover_text(match &m.source {
        Some(s) => format!("{}\nFrom {}", m.name(), s.display()),
        None => m.name().to_string(),
    });
    act
}
