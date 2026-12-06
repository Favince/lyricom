//! Home: logo, New project, the recovery banner and the project library as a grid of cards
//! (tap opens, long-press or the dots open a menu), with search, backup and restore.

use super::Mobile;
use super::widgets::*;
use crate::PickKind;
use crate::library::{self, Meta, THUMB_UV};
use eframe::egui::{self, Align2, FontId, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

impl Mobile {
    pub(super) fn home(&mut self, ui: &mut Ui, safe: Rect, back: bool) {
        if back {
            if self.menu_for.is_some() {
                self.menu_for = None;
            } else {
                self.st.platform.leave();
            }
        }
        if self.logo.is_none() {
            self.logo = logo(ui.ctx());
        }
        let items = self.st.home_items();
        let any = self.st.home_has_projects();
        let mut ui = child(ui, safe.shrink2(vec2(20.0, 0.0)));
        egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(&mut ui, |ui| {
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                if let Some(tex) = &self.logo {
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), r.size())).corner_radius(12.0).paint_at(ui, r);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(3.0);
                    ui.label(egui::RichText::new("Lyricom").size(26.0).strong().color(TEXT));
                    ui.label(egui::RichText::new("Lyric videos in code style").size(13.5).color(DIM));
                });
            });
            ui.add_space(22.0);

            if let Some(r) = self.st.lib.recovery.clone() {
                match recover_banner(ui, &r) {
                    Some(true) => {
                        self.st.recover();
                        self.st.status.clear();
                        self.enter_editor();
                    }
                    Some(false) => self.st.dismiss_recovery(),
                    None => {}
                }
                ui.add_space(14.0);
            }

            // the big New project card
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 112.0), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, 20.0, if resp.is_pointer_button_down_on() { YELLOW.gamma_multiply(0.85) } else { YELLOW });
            let plus = egui::Rect::from_center_size(pos2(r.left() + 52.0, r.center().y), Vec2::splat(52.0));
            p.circle_filled(plus.center(), 26.0, INK);
            paint_icon(p, plus.shrink(13.0), Icon::Plus, YELLOW);
            p.text(pos2(r.left() + 96.0, r.center().y - 11.0), Align2::LEFT_CENTER, "New project", FontId::proportional(21.0), INK);
            p.text(
                pos2(r.left() + 96.0, r.center().y + 14.0),
                Align2::LEFT_CENTER,
                "Song + lyrics into a typing video",
                FontId::proportional(13.5),
                INK.gamma_multiply(0.8),
            );
            if resp.clicked() {
                self.st.new_project();
                self.st.status.clear();
                self.enter_editor();
            }
            ui.add_space(12.0);
            let idle = self.st.picking.is_none() && !self.st.lib.busy;
            match button_row(
                ui,
                &[
                    (Some(Icon::Folder), "Open file", Tone::Secondary, idle),
                    (Some(Icon::Save), "Back up", Tone::Secondary, idle && any),
                    (Some(Icon::File), "Restore", Tone::Secondary, idle),
                ],
            ) {
                Some(0) => {
                    self.opening = Some(self.st.path.clone());
                    self.st.request(crate::Pending::Open, PickKind::OpenProject { dir: None });
                }
                Some(1) => self.st.backup(None),
                Some(2) => self.st.restore_backup(),
                _ => {}
            }

            ui.add_space(24.0);
            ui.label(egui::RichText::new("Projects").size(15.0).strong().color(TEXT));
            ui.add_space(6.0);
            if any {
                ui.add(
                    egui::TextEdit::singleline(&mut self.st.lib.home.search)
                        .hint_text(egui::RichText::new("Search by title or artist").color(FAINT))
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(12, 13))
                        .font(FontId::proportional(15.5)),
                );
                ui.add_space(8.0);
            }
            if !any {
                note(ui, "Your projects appear here. They are saved on this phone as you work.");
            } else if items.is_empty() {
                note(ui, "No project matches the search.");
            }
            let gap = 12.0;
            let w = ((ui.available_width() - gap) / 2.0).floor();
            let mut open = None;
            for row in items.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for m in row {
                        let tex = self.st.home_thumb(ui.ctx(), m);
                        let (tap, menu) = card(ui, m, tex.as_ref(), w);
                        if tap {
                            open = Some(m.id.clone());
                        }
                        if menu {
                            self.menu_for = Some(m.clone());
                        }
                    }
                });
                ui.add_space(gap);
            }
            if let Some(id) = open
                && self.st.open_entry(&id)
            {
                self.st.status.clear();
                self.enter_editor();
            }
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(format!("Lyricom {}", env!("CARGO_PKG_VERSION"))).size(12.0).color(FAINT));
            });
            ui.add_space(70.0);
        });
        self.card_menu(ui.ctx());
        self.undo_bar(ui.ctx(), safe);
    }

    /// The long-press menu of a project card.
    fn card_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = self.menu_for.clone() else { return };
        let mut pick = None;
        let resp = egui::Modal::new(egui::Id::unique("card_menu")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).min(360.0));
            ui.label(egui::RichText::new(m.name()).size(18.0).strong().color(TEXT));
            ui.add_space(8.0);
            let items = [
                (Icon::ChevronRight, "Open", Tone::Primary),
                (Icon::Text, "Rename", Tone::Secondary),
                (Icon::Copy, "Duplicate", Tone::Secondary),
                (Icon::Clock, "Versions\u{2026}", Tone::Secondary),
                (Icon::Share, "Share project file", Tone::Secondary),
                (Icon::Trash, "Delete", Tone::Danger),
            ];
            for (i, (icon, text, tone)) in items.into_iter().enumerate() {
                if big_button(ui, Some(icon), text, tone, true).clicked() {
                    pick = Some(i);
                }
                ui.add_space(6.0);
            }
            if big_button(ui, None, "Cancel", Tone::Secondary, true).clicked() {
                pick = Some(99);
            }
        });
        if pick.is_none() && !resp.should_close() {
            return;
        }
        self.menu_for = None;
        match pick {
            Some(0 | 3) => {
                if self.st.open_entry(&m.id) {
                    self.st.status.clear();
                    self.enter_editor();
                    if pick == Some(3) {
                        self.st.show_versions();
                    }
                }
            }
            Some(1) => self.st.lib.home.renaming = Some((m.id.clone(), m.title.clone())),
            Some(2) => self.st.home_duplicate(&m.id),
            Some(4) => self.st.share_entry(&m.id),
            Some(5) => self.st.lib.home.deleting = Some((m.id.clone(), m.name().to_string())),
            _ => {}
        }
    }

    /// "Deleted X  Undo" for a few seconds after a delete.
    fn undo_bar(&mut self, ctx: &egui::Context, safe: Rect) {
        let Some((_, title, at)) = &self.st.lib.home.undo else { return };
        if at.elapsed() > library::UNDO_FOR {
            self.st.lib.home.undo = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let text = format!("Deleted {title}");
        let rect = Rect::from_min_max(pos2(safe.left() + 16.0, safe.bottom() - 76.0), pos2(safe.right() - 16.0, safe.bottom() - 20.0));
        let mut undo = false;
        egui::Area::new(egui::Id::unique("undo_bar")).order(egui::Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 14.0, egui::Color32::from_rgb(0x3a, 0x3c, 0x41));
            p.with_clip_rect(r.shrink2(vec2(16.0, 0.0))).text(
                pos2(r.left() + 18.0, r.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(14.5),
                TEXT,
            );
            let b = Rect::from_center_size(pos2(r.right() - 52.0, r.center().y), vec2(84.0, 40.0));
            let resp = ui.interact(b, egui::Id::unique("undo_btn"), Sense::click());
            ui.painter().text(b.center(), Align2::CENTER_CENTER, "Undo", FontId::proportional(15.0), YELLOW);
            undo = resp.clicked();
        });
        if undo {
            self.st.home_undo_delete();
        }
    }
}

/// A project card: the cover thumbnail, title, artist and duration, modified time. Returns
/// (tapped, menu asked for by long-press, right-click or the dots).
fn card(ui: &mut Ui, m: &Meta, tex: Option<&egui::TextureHandle>, w: f32) -> (bool, bool) {
    let thumb_h = w * 4.0 / 3.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, thumb_h + 62.0), Sense::click());
    let p = ui.painter();
    let pressed = resp.is_pointer_button_down_on();
    p.rect_filled(rect, 16.0, if pressed { CONTROL } else { PANEL });
    let thumb = Rect::from_min_size(rect.min, vec2(w, thumb_h));
    match tex {
        Some(t) => {
            egui::Image::new(egui::load::SizedTexture::new(t.id(), thumb.size()))
                .uv(THUMB_UV)
                .corner_radius(egui::CornerRadius { nw: 16, ne: 16, sw: 0, se: 0 })
                .paint_at(ui, thumb);
        }
        None => {
            p.rect_filled(thumb, egui::CornerRadius { nw: 16, ne: 16, sw: 0, se: 0 }, STAGE);
            paint_icon(p, Rect::from_center_size(thumb.center(), Vec2::splat(30.0)), Icon::Code, CYAN);
        }
    }
    // the menu dots
    let dots = Rect::from_center_size(pos2(thumb.right() - 22.0, thumb.top() + 22.0), Vec2::splat(32.0));
    let dots_resp = ui.interact(dots, ui.scope_id().with(("dots", &m.id)), Sense::click());
    let p = ui.painter();
    p.circle_filled(dots.center(), 15.0, egui::Color32::from_black_alpha(150));
    for dx in [-6.0, 0.0, 6.0] {
        p.circle_filled(dots.center() + vec2(dx, 0.0), 2.0, TEXT);
    }
    if m.duration_s > 0.0 {
        let label = library::minutes(m.duration_s);
        let g = p.layout_no_wrap(label, FontId::proportional(11.5), TEXT);
        let pill = Rect::from_min_size(pos2(thumb.left() + 8.0, thumb.bottom() - 8.0 - 20.0), vec2(g.size().x + 14.0, 20.0));
        p.rect_filled(pill, 10.0, egui::Color32::from_black_alpha(160));
        p.galley(pos2(pill.left() + 7.0, pill.center().y - g.size().y / 2.0), g, TEXT);
    }
    let text = Rect::from_min_max(pos2(rect.left() + 12.0, thumb.bottom()), pos2(rect.right() - 10.0, rect.bottom()));
    let clip = p.with_clip_rect(text);
    clip.text(pos2(text.left(), text.top() + 18.0), Align2::LEFT_CENTER, m.name(), FontId::proportional(15.0), TEXT);
    let artist = if m.artist.is_empty() { format!("{} lines", m.lines) } else { m.artist.clone() };
    clip.text(pos2(text.left(), text.top() + 36.0), Align2::LEFT_CENTER, artist, FontId::proportional(12.0), DIM);
    clip.text(
        pos2(text.left(), text.top() + 52.0),
        Align2::LEFT_CENTER,
        library::ago(library::now_ms(), m.modified_ms),
        FontId::proportional(11.5),
        FAINT,
    );
    p.rect_stroke(rect, 16.0, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let menu = dots_resp.clicked() || resp.long_touched() || resp.secondary_clicked();
    (resp.clicked() && !dots_resp.clicked() && !menu, menu)
}

/// The yellow-edged "Recover unsaved work" banner. Some(true): recover; Some(false): dismiss.
fn recover_banner(ui: &mut Ui, r: &library::Recovery) -> Option<bool> {
    let mut out = None;
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.5, YELLOW)).corner_radius(16.0).inner_margin(14.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Recover unsaved work").size(16.0).strong().color(YELLOW));
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(format!(
                "Lyricom closed before {} was saved. Autosaved {}.",
                r.title,
                library::ago(library::now_ms(), r.autosaved_ms)
            ))
            .size(13.5)
            .color(DIM),
        );
        ui.add_space(10.0);
        match button_row(ui, &[(Some(Icon::Check), "Recover", Tone::Primary, true), (None, "Dismiss", Tone::Secondary, true)]) {
            Some(0) => out = Some(true),
            Some(1) => out = Some(false),
            _ => {}
        }
    });
    out
}

/// The app icon for the home screen.
fn logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let pix = tiny_skia::Pixmap::decode_png(include_bytes!("../../../assets/icon/lyricom-128.png")).ok()?;
    let img = egui::ColorImage::from_rgba_premultiplied([pix.width() as usize, pix.height() as usize], pix.data());
    Some(ctx.load_texture("logo", img, egui::TextureOptions::LINEAR))
}
