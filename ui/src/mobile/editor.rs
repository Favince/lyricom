//! The editor screen: top bar, preview, transport, the layered timeline with its fixed playhead,
//! the "+" button and menu, and the lower panel that replaces the timeline while editing.

use super::widgets::*;
use super::{Mobile, Sheet, TlDrag, text_in};
use crate::fmt_time;
use crate::theme::diamond_pts;
use crate::timeline::MediaClip;
use eframe::egui::{self, Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use lyricom::export;
use lyricom::project::{Ease, Param};

const TOP_H: f32 = 56.0;
const TRANSPORT_H: f32 = 52.0;
const HEAD_W: f32 = 52.0;
const PILL_H: f32 = 44.0;
const RULER_H: f32 = 24.0;
const KEY_HIT: f32 = 22.0;

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Audio,
    Lyrics,
    Cards,
    Photos,
    Layer(usize),
    Track(usize),
}

impl Row {
    fn height(self) -> f32 {
        match self {
            Row::Audio => 56.0,
            Row::Lyrics => 48.0,
            Row::Cards | Row::Photos => 40.0,
            Row::Layer(_) | Row::Track(_) => 40.0,
        }
    }
}

/// What the lower panel shows.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Panel {
    Sheet(Sheet),
    Line(usize),
    Key(usize, usize),
    Audio,
    Photo(usize),
    Cards,
}

impl Mobile {
    pub(super) fn panel(&self) -> Option<Panel> {
        if let Some(s) = self.sheet.filter(|s| !s.full()) {
            return Some(Panel::Sheet(s));
        }
        if let Some((t, k)) = self.st.sel_key.filter(|(t, k)| self.st.project.keys.get(*t).is_some_and(|tr| *k < tr.keys.len())) {
            return Some(Panel::Key(t, k));
        }
        if let Some(i) = self.st.sel_line.filter(|&i| i < self.st.tl.lines.len()) {
            return Some(Panel::Line(i));
        }
        match self.st.sel_media {
            Some(MediaClip::Audio) => return Some(Panel::Audio),
            Some(MediaClip::Photo(i)) if i < self.st.project.photos.len() => return Some(Panel::Photo(i)),
            _ => {}
        }
        self.sel_cards.then_some(Panel::Cards)
    }

    pub(super) fn editor(&mut self, ui: &mut Ui, safe: Rect, back: bool) {
        if back {
            if self.add_open {
                self.add_open = false;
            } else if self.st.tap.is_some() {
                self.st.finish_tap();
            } else if self.sheet.is_some() {
                self.sheet = None;
            } else if self.panel().is_some() || self.st.sel_layer.is_some() {
                self.clear_selection();
            } else {
                self.leave_editor();
                return;
            }
        }
        if let Some(s) = self.sheet.filter(|s| s.full()) {
            self.full_sheet(ui, safe, s);
            return;
        }
        let top = Rect::from_min_size(safe.min, vec2(safe.width(), TOP_H));
        self.top_bar(ui, top);
        let rest = Rect::from_min_max(pos2(safe.left(), top.bottom()), safe.max);
        // the preview fills the width, but the timeline keeps about 40% of the screen
        let lower_min = (safe.height() * 0.42).max(250.0);
        let room = (rest.height() - TRANSPORT_H - lower_min - 12.0).max(120.0);
        let ph = (rest.width() * 16.0 / 9.0).min(room);
        let preview = Rect::from_min_size(rest.min, vec2(rest.width(), ph + 12.0));
        self.preview(ui, preview);
        let transport = Rect::from_min_size(pos2(rest.left(), preview.bottom()), vec2(rest.width(), TRANSPORT_H));
        self.transport(ui, transport);
        let lower = Rect::from_min_max(pos2(rest.left(), transport.bottom()), rest.max);
        match self.panel() {
            Some(panel) => self.lower_panel(ui, lower, panel),
            None => {
                self.timeline(ui, lower);
                self.fab(ui, lower);
            }
        }
        if self.add_open {
            self.add_menu(ui, safe);
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, r: Rect) {
        let id = Id::unique("topbar");
        if icon_at(ui, Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 6.0), Vec2::splat(TOUCH)), id.with(0), Icon::Back, TEXT, true)
            .clicked()
        {
            self.leave_editor();
            return;
        }
        let gear = Rect::from_min_size(pos2(r.right() - 96.0, r.top() + 6.0), Vec2::splat(TOUCH));
        let export = Rect::from_min_size(pos2(r.right() - 50.0, r.top() + 6.0), Vec2::splat(TOUCH));
        let title_r = Rect::from_min_max(pos2(r.left() + 56.0, r.top()), pos2(gear.left() - 4.0, r.bottom()));
        let resp = ui.interact(title_r, id.with(1), Sense::click());
        let look = &self.st.project.look;
        let title = if look.title.trim().is_empty() { "Untitled" } else { look.title.trim() };
        let sub = if self.st.dirty() {
            "Edited".to_string()
        } else if !look.artist.trim().is_empty() {
            look.artist.trim().to_string()
        } else if self.st.path.is_none() {
            "New project".to_string()
        } else {
            "Saved".to_string()
        };
        let p = ui.painter().with_clip_rect(title_r);
        p.text(pos2(title_r.left(), r.center().y - 9.0), Align2::LEFT_CENTER, title, FontId::proportional(17.0), TEXT);
        p.text(pos2(title_r.left(), r.center().y + 12.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), DIM);
        if resp.clicked() {
            self.sheet = Some(Sheet::Project);
        }
        if icon_at(ui, gear, id.with(2), Icon::Gear, TEXT, true).clicked() {
            self.sheet = Some(Sheet::Project);
        }
        if icon_at(ui, export, id.with(3), Icon::Export, YELLOW, true).clicked() {
            self.sheet = Some(Sheet::Export);
        }
    }

    fn preview(&mut self, ui: &mut Ui, area: Rect) {
        ui.painter().rect_filled(area, 0.0, STAGE);
        let h = area.height() - 12.0;
        let img = Rect::from_center_size(area.center(), vec2(h * 9.0 / 16.0, h));
        match &self.st.texture {
            Some(tex) => {
                egui::Image::new(egui::load::SizedTexture::new(tex.id(), img.size())).corner_radius(6.0).paint_at(ui, img);
            }
            None => {
                ui.painter().rect_filled(img, 6.0, Color32::BLACK);
            }
        }
        let resp = ui.interact(img, Id::unique("preview_tap"), Sense::click_and_drag());
        let used = self.preview_layers(ui, img, &resp);
        if resp.clicked() && !used {
            self.st.toggle_play();
        }
    }

    fn transport(&mut self, ui: &mut Ui, r: Rect) {
        ui.painter().rect_filled(r, 0.0, BG);
        let id = Id::unique("transport");
        let slots = 6;
        let w = r.width() / slots as f32;
        let slot = |k: usize| Rect::from_center_size(pos2(r.left() + w * (k as f32 + 0.5), r.center().y), Vec2::splat(TOUCH));
        if icon_at(ui, slot(0), id.with(0), Icon::Undo, TEXT, self.st.can_undo()).clicked() {
            self.st.undo();
            self.layer_touch = None;
        }
        if icon_at(ui, slot(1), id.with(1), Icon::Redo, TEXT, self.st.can_redo()).clicked() {
            self.st.redo();
            self.layer_touch = None;
        }
        let tap_free = self.st.tap.is_none();
        if icon_at(ui, slot(2), id.with(2), Icon::Prev, TEXT, tap_free).clicked() {
            self.jump(false);
        }
        let play = slot(3);
        let presp = ui.interact(play, id.with(3), Sense::click());
        ui.painter().circle_filled(play.center(), 23.0, if presp.is_pointer_button_down_on() { PRESSED } else { CONTROL });
        let icon = if self.st.playing { Icon::Pause } else { Icon::Play };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(play.center() + vec2(if self.st.playing { 0.0 } else { 1.5 }, 0.0), Vec2::splat(22.0)),
            icon,
            TEXT,
        );
        if presp.clicked() {
            self.st.toggle_play();
        }
        if icon_at(ui, slot(4), id.with(4), Icon::Next, TEXT, tap_free).clicked() {
            self.jump(true);
        }
        let loop_c = if self.st.loop_on { YELLOW } else { DIM };
        if icon_at(ui, slot(5), id.with(5), Icon::Loop, loop_c, true).clicked() {
            self.st.loop_on = !self.st.loop_on;
            self.st.status = if self.st.loop_on { "Loop on" } else { "Loop off" }.into();
        }
    }

    /// Jumps the playhead to the previous / next lyric start (or the ends of the video).
    fn jump(&mut self, forward: bool) {
        self.st.jump_line(forward);
    }

    // ---- timeline ----

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Audio, Row::Lyrics, Row::Cards, Row::Photos];
        rows.extend((0..self.st.project.layers.len()).rev().map(Row::Layer));
        rows.extend((0..self.st.project.keys.len()).map(Row::Track));
        rows
    }

    fn timeline(&mut self, ui: &mut Ui, area: Rect) {
        let (start, end) = self.st.editor_span();
        let total = (end - start).max(1000.0);
        let pill_row = Rect::from_min_size(area.min, vec2(area.width(), PILL_H));
        let ruler = Rect::from_min_size(pos2(area.left() + HEAD_W, pill_row.bottom()), vec2(area.width() - HEAD_W, RULER_H));
        let body = Rect::from_min_max(pos2(area.left(), ruler.bottom()), area.max);
        let lanes = Rect::from_min_max(pos2(area.left() + HEAD_W, ruler.top()), area.max);
        let rows = self.rows();
        let rows_h: f32 = rows.iter().map(|r| r.height()).sum::<f32>() + 80.0;
        self.tl_scroll = self.tl_scroll.clamp(0.0, (rows_h - body.height()).max(0.0));
        let max_ms = (total * 1.25).max(3000.0);
        self.tl_ms = self.tl_ms.clamp(1500.0, max_ms);

        // pill row: time and zoom
        let id = Id::unique("timeline");
        let zoom_out = Rect::from_min_size(pos2(area.right() - 96.0, pill_row.top()), Vec2::splat(TOUCH));
        let zoom_in = Rect::from_min_size(pos2(area.right() - 50.0, pill_row.top()), Vec2::splat(TOUCH));
        if icon_at(ui, zoom_out, id.with("zo"), Icon::Minus, DIM, self.tl_ms < max_ms).clicked() {
            self.tl_ms = (self.tl_ms * 1.6).min(max_ms);
        }
        if icon_at(ui, zoom_in, id.with("zi"), Icon::Plus, DIM, self.tl_ms > 1500.0).clicked() {
            self.tl_ms = (self.tl_ms / 1.6).max(1500.0);
        }

        // gestures on the lanes: drag sideways scrubs, up/down scrolls rows, pinch zooms, tap selects
        let resp = ui.interact(lanes, id.with("lanes"), Sense::click_and_drag());
        let ppm = f64::from(lanes.width()) / self.tl_ms;
        let cx = lanes.center().x;
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| area.contains(p)) {
            self.tl_ms = (self.tl_ms / f64::from(zoom)).clamp(1500.0, max_ms);
        }
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin());
            let key = origin.and_then(|o| self.key_at(&rows, body, cx, ppm, o));
            self.tl_drag = Some(match key {
                Some((t, k)) => {
                    self.clear_selection();
                    self.st.sel_key = Some((t, k));
                    self.st.key_drag = Some((t, k));
                    TlDrag::Key(t, k)
                }
                None => {
                    let resume = self.st.playing;
                    self.st.pause_playback();
                    TlDrag::Undecided { resume }
                }
            });
        }
        if resp.dragged()
            && let Some(drag) = self.tl_drag
        {
            let d = resp.drag_delta();
            let drag = match drag {
                TlDrag::Undecided { resume } if d.length() > 0.0 => {
                    if d.x.abs() >= d.y.abs() {
                        TlDrag::Scrub { resume }
                    } else {
                        TlDrag::Scroll { resume }
                    }
                }
                other => other,
            };
            match drag {
                TlDrag::Scrub { .. } => {
                    let t = self.st.now_t() - f64::from(d.x) / ppm;
                    self.st.seek(t);
                }
                TlDrag::Scroll { .. } => self.tl_scroll = (self.tl_scroll - d.y).clamp(0.0, (rows_h - body.height()).max(0.0)),
                TlDrag::Key(t, k) => {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let now = self.st.now_t();
                        let at = (now + f64::from(pos.x - cx) / ppm).clamp(start, end);
                        if let Some(nk) = self.st.project.keys.get_mut(t).and_then(|tr| tr.move_key(k, at)) {
                            self.st.sel_key = Some((t, nk));
                            self.st.key_drag = Some((t, nk));
                            self.st.preview.dirty = true;
                            self.tl_drag = Some(TlDrag::Key(t, nk));
                        }
                    }
                }
                TlDrag::Undecided { .. } => {}
            }
            if !matches!(drag, TlDrag::Key(..)) {
                self.tl_drag = Some(drag);
            }
        }
        if resp.drag_stopped() {
            match self.tl_drag.take() {
                Some(TlDrag::Key(..)) => {
                    self.st.key_drag = None;
                    self.st.discrete = true;
                }
                Some(TlDrag::Undecided { resume } | TlDrag::Scrub { resume } | TlDrag::Scroll { resume }) if resume => self.st.play(),
                _ => {}
            }
        }
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            self.tap_timeline(&rows, ruler, body, cx, ppm, pos);
        }

        // ---- drawing ----
        let now = self.st.now_t();
        let m = Map { cx, now, ppm };
        let p = ui.painter_at(area);
        p.rect_filled(area, 0.0, BG);

        // time pill
        let time = self.clock();
        let total_txt = format!("/ {}", fmt_time(total));
        let tg = p.layout_no_wrap(time, FontId::monospace(15.0), TEXT);
        let dg = p.layout_no_wrap(total_txt, FontId::monospace(12.5), FAINT);
        let pw = tg.size().x + dg.size().x + 36.0;
        let pill = Rect::from_center_size(pos2(cx, pill_row.center().y), vec2(pw, 30.0));
        p.rect_filled(pill, 15.0, CONTROL);
        p.galley(pos2(pill.left() + 14.0, pill.center().y - tg.size().y / 2.0), tg.clone(), TEXT);
        p.galley(pos2(pill.left() + 22.0 + tg.size().x, pill.center().y - dg.size().y / 2.0), dg, FAINT);
        let (zo, zi) = (self.tl_ms < max_ms, self.tl_ms > 1500.0);
        paint_icon(&p, Rect::from_center_size(zoom_out.center(), Vec2::splat(20.0)), Icon::Minus, if zo { DIM } else { FAINT });
        paint_icon(&p, Rect::from_center_size(zoom_in.center(), Vec2::splat(20.0)), Icon::Plus, if zi { DIM } else { FAINT });

        // ruler
        let rp = p.with_clip_rect(ruler);
        let step = nice_step(1.0 / ppm);
        let minor = step / 5.0;
        let v0 = now - f64::from(cx - lanes.left()) / ppm;
        let v1 = now + f64::from(lanes.right() - cx) / ppm;
        let mut t = start + ((v0 - start) / minor).floor() * minor;
        while t <= v1 + minor {
            if t >= start - 1.0 && t <= end + 1.0 {
                let x = m.x(t);
                let k = ((t - start) / minor).round() as i64;
                if k % 5 == 0 {
                    rp.vline(x, (ruler.bottom() - 9.0)..=ruler.bottom(), Stroke::new(1.2, DIM));
                    let s = ((t - start) / 1000.0).max(0.0);
                    let label = if step < 1000.0 {
                        format!("{:.1}s", s)
                    } else {
                        format!("{}:{:02}", (s / 60.0) as u32, (s % 60.0).round() as u32 % 60)
                    };
                    rp.text(pos2(x + 4.0, ruler.top() + 2.0), Align2::LEFT_TOP, label, FontId::proportional(11.0), FAINT);
                } else {
                    rp.vline(x, (ruler.bottom() - 4.0)..=ruler.bottom(), Stroke::new(1.0, FAINT.gamma_multiply(0.7)));
                }
            }
            t += minor;
        }

        // rows
        let bp = p.with_clip_rect(body);
        let mut y = body.top() - self.tl_scroll + 4.0;
        for (ri, row) in rows.iter().copied().enumerate() {
            let h = row.height();
            let lane = Rect::from_min_max(pos2(lanes.left(), y), pos2(lanes.right(), y + h));
            let head = Rect::from_min_max(pos2(area.left(), y), pos2(lanes.left(), y + h));
            y += h;
            if lane.bottom() < body.top() || lane.top() > body.bottom() {
                continue;
            }
            let lp = bp.with_clip_rect(lane.intersect(body));
            match row {
                Row::Audio => self.draw_audio(&lp, lane, &m),
                Row::Lyrics => self.draw_lyrics(&lp, lane, &m, now),
                Row::Cards => self.draw_cards(&lp, lane, &m),
                Row::Photos => self.draw_photos(&lp, lane, &m),
                Row::Layer(i) => self.draw_layer(&lp, lane, &m, i),
                Row::Track(ti) => self.draw_track(&lp, lane, &m, ti),
            }
            // layer header: eye toggles, or a glyph
            let hc = head.intersect(body);
            if hc.height() < 8.0 {
                continue;
            }
            let icon_r = Rect::from_center_size(head.center(), Vec2::splat(TOUCH.min(h)));
            let eye = match row {
                Row::Audio => Some(!self.st.mute_preview),
                Row::Cards => Some(self.st.project.look.intro || self.st.project.look.outro),
                Row::Photos => Some(self.st.value_at(Param::PhotoStrength) > 0.0 || self.st.project.photos.is_empty()),
                Row::Layer(i) => Some(self.st.project.layers[i].visible),
                _ => None,
            };
            match eye {
                Some(on) => {
                    let r = ui.interact(icon_r.intersect(body), id.with(("eye", ri)), Sense::click());
                    bp.circle_filled(icon_r.center(), 17.0, if r.is_pointer_button_down_on() { PRESSED } else { PANEL });
                    paint_icon(
                        &bp,
                        Rect::from_center_size(icon_r.center(), Vec2::splat(20.0)),
                        if on { Icon::Eye } else { Icon::EyeOff },
                        if on { TEXT } else { FAINT },
                    );
                    if r.clicked() {
                        self.toggle_eye(row, on);
                    }
                }
                None => {
                    bp.circle_filled(icon_r.center(), 17.0, PANEL);
                    let icon = if matches!(row, Row::Lyrics) { Icon::Lines } else { Icon::Diamond };
                    paint_icon(
                        &bp,
                        Rect::from_center_size(icon_r.center(), Vec2::splat(18.0)),
                        icon,
                        if matches!(row, Row::Lyrics) { YELLOW } else { DIM },
                    );
                }
            }
        }

        // playhead: fixed in the middle
        p.vline(cx, (ruler.top() + 2.0)..=area.bottom(), Stroke::new(2.0, TEXT));
        p.add(Shape::convex_polygon(
            vec![
                pos2(cx - 6.0, ruler.top()),
                pos2(cx + 6.0, ruler.top()),
                pos2(cx + 6.0, ruler.top() + 6.0),
                pos2(cx, ruler.top() + 12.0),
                pos2(cx - 6.0, ruler.top() + 6.0),
            ],
            YELLOW,
            Stroke::NONE,
        ));
        if rows_h > body.height() + 1.0 {
            let frac = body.height() / rows_h;
            let bar_h = (body.height() * frac).max(24.0);
            let off = self.tl_scroll / (rows_h - body.height()) * (body.height() - bar_h);
            p.rect_filled(Rect::from_min_size(pos2(area.right() - 4.0, body.top() + off), vec2(3.0, bar_h)), 1.5, FAINT);
        }
    }

    /// Which key (track, key) sits under `pos`, if any.
    fn key_at(&self, rows: &[Row], body: Rect, cx: f32, ppm: f64, pos: Pos2) -> Option<(usize, usize)> {
        let (row, _) = row_at(rows, body, self.tl_scroll, pos.y)?;
        let Row::Track(ti) = row else { return None };
        let now = self.st.now_t();
        let keys = &self.st.project.keys.get(ti)?.keys;
        keys.iter()
            .enumerate()
            .map(|(k, key)| (k, (cx + ((key.t - now) * ppm) as f32 - pos.x).abs()))
            .filter(|(_, d)| *d <= KEY_HIT)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| (ti, k))
    }

    fn tap_timeline(&mut self, rows: &[Row], ruler: Rect, body: Rect, cx: f32, ppm: f64, pos: Pos2) {
        let now = self.st.now_t();
        let t = now + f64::from(pos.x - cx) / ppm;
        if pos.y < ruler.bottom() {
            self.st.seek(t);
            return;
        }
        if let Some(k) = self.key_at(rows, body, cx, ppm, pos) {
            self.clear_selection();
            self.st.sel_key = Some(k);
            if let Some(key) = self.st.project.keys.get(k.0).and_then(|tr| tr.keys.get(k.1)) {
                let kt = key.t;
                self.st.seek(kt);
            }
            return;
        }
        let Some((row, _)) = row_at(rows, body, self.tl_scroll, pos.y) else {
            self.clear_selection();
            return;
        };
        self.clear_selection();
        match row {
            Row::Audio => {
                if self.st.audio_clip().is_some() {
                    self.st.sel_media = Some(MediaClip::Audio);
                }
            }
            Row::Lyrics => {
                let tl = &self.st.tl;
                for (n, &i) in tl.cues.iter().enumerate() {
                    let t0 = tl.line_starts[i];
                    let t1 = tl.cues.get(n + 1).map_or(tl.fin_t.max(t0 + 400.0), |&j| tl.line_starts[j]);
                    if (t0..t1).contains(&t) {
                        self.st.sel_line = Some(i);
                        break;
                    }
                }
            }
            Row::Cards => {
                let (s, e) = self.st.span();
                let first = self.st.tl.times.first().copied().unwrap_or(s);
                let look = &self.st.project.look;
                if (look.intro && (s..first).contains(&t)) || (look.outro && (self.st.tl.end_t..e).contains(&t)) {
                    self.sel_cards = true;
                }
            }
            Row::Photos => {
                let origin = self.st.project.video_start(&self.st.tl);
                for i in 0..self.st.project.photos.len() {
                    let c = self.st.project.photo_clip(&self.st.tl, i);
                    if (origin + c.start_s * 1000.0..origin + c.end_s * 1000.0).contains(&t) {
                        self.st.sel_media = Some(MediaClip::Photo(i));
                    }
                }
            }
            Row::Layer(i) => {
                let second = (t - self.st.project.video_start(&self.st.tl)) / 1000.0;
                let layer = &self.st.project.layers[i];
                if (layer.start_s..layer.end_s).contains(&second) {
                    self.st.sel_layer = Some(i);
                    self.sheet = Some(Sheet::Layers);
                }
            }
            Row::Track(_) => {}
        }
    }

    fn toggle_eye(&mut self, row: Row, on: bool) {
        match row {
            Row::Audio => {
                let was = self.st.playing;
                self.st.pause_playback();
                self.st.mute_preview = on;
                if was {
                    self.st.play();
                }
                self.st.status = if on { "Song muted in the preview" } else { "Song on" }.into();
            }
            Row::Cards => {
                let l = &mut self.st.project.look;
                l.intro = !on;
                l.outro = !on;
                self.st.discrete = true;
            }
            Row::Photos => {
                if on {
                    self.photo_level = self.st.value_at(Param::PhotoStrength).max(0.05);
                    self.st.set_value(Param::PhotoStrength, 0.0);
                } else {
                    self.st.set_value(Param::PhotoStrength, self.photo_level);
                }
                self.st.discrete = true;
            }
            Row::Layer(i) => {
                self.st.project.layers[i].visible = !on;
                self.st.discrete = true;
            }
            _ => {}
        }
    }

    fn draw_audio(&self, p: &egui::Painter, lane: Rect, m: &Map) {
        let mid = lane.center().y;
        let (Some(s), Some(clip)) = (self.st.song_info(), self.st.audio_clip()) else {
            let msg = if self.st.analyzing.is_some() {
                "Reading the song\u{2026}"
            } else if self.st.project.song.is_some() {
                "Song not loaded"
            } else {
                "No song yet \u{00b7} tap + to add one"
            };
            p.text(pos2(lane.left() + 12.0, mid), Align2::LEFT_CENTER, msg, FontId::proportional(13.0), FAINT);
            return;
        };
        let origin = self.st.project.video_start(&self.st.tl);
        let r = Rect::from_min_max(
            pos2(m.x(origin + clip.start_s * 1000.0), lane.top() + 5.0),
            pos2(m.x(origin + clip.end_s() * 1000.0), lane.bottom() - 5.0),
        );
        let alpha = if self.st.mute_preview { 0.45 } else { 1.0 };
        p.rect_filled(r, 10.0, BLUE.gamma_multiply(alpha));
        let wave = p.with_clip_rect(r.intersect(lane).shrink(2.0));
        // the name sits in a strip at the top, the waveform below it
        let wave_top = r.top() + 17.0;
        let wave_h = (r.bottom() - 4.0 - wave_top).max(4.0);
        let wave_mid = wave_top + wave_h / 2.0;
        let mut x = lane.left().max(r.left());
        while x < lane.right().min(r.right()) {
            let a = (clip.in_s + (m.t(x) - origin) / 1000.0 - clip.start_s).max(clip.in_s) / export::PEAK_S;
            let b = (clip.in_s + (m.t(x + 2.0) - origin) / 1000.0 - clip.start_s).min(clip.out_s) / export::PEAK_S;
            let (i, j) = ((a.max(0.0) as usize).min(s.peaks.len()), (b.max(0.0).ceil() as usize).min(s.peaks.len()));
            if i < j {
                let peak = s.peaks[i..j].iter().copied().fold(0.0, f32::max);
                let h = (peak * (wave_h * 0.5 - 2.0)).max(0.8);
                wave.vline(x, (wave_mid - h)..=(wave_mid + h), Stroke::new(1.2, BLUE_WAVE.gamma_multiply(alpha)));
            }
            x += 3.0;
        }
        // detected beats (without the hidden ones) as short yellow ticks, hand-placed marks as tall cyan ones
        let a = &self.st.project.audio;
        for b in a.merge_beats(&s.onsets) {
            if !(clip.in_s..clip.out_s).contains(&b) {
                continue;
            }
            let bx = m.x(origin + (clip.start_s + b - clip.in_s) * 1000.0);
            if !lane.x_range().contains(bx) {
                continue;
            }
            if a.beats_manual.iter().any(|&v| (v - b).abs() < 1e-6) {
                wave.vline(bx, (r.top() + 17.0)..=(r.bottom() - 3.0), Stroke::new(2.0, CYAN.gamma_multiply(alpha)));
            } else {
                wave.vline(bx, (r.bottom() - 9.0)..=(r.bottom() - 3.0), Stroke::new(1.2, YELLOW.gamma_multiply(0.9 * alpha)));
            }
        }
        if self.st.sel_media == Some(MediaClip::Audio) {
            p.rect_stroke(r, 10.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Inside);
        }
        let name = self.st.project.song.as_ref().and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let label_x = r.left().max(lane.left()) + 10.0;
        p.with_clip_rect(r.intersect(lane)).text(
            pos2(label_x, r.top() + 9.0),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(11.0),
            TEXT.gamma_multiply(0.8 * alpha),
        );
    }

    fn draw_lyrics(&self, p: &egui::Painter, lane: Rect, m: &Map, now: f64) {
        let tl = &self.st.tl;
        if tl.cues.is_empty() {
            p.text(
                pos2(lane.left() + 12.0, lane.center().y),
                Align2::LEFT_CENTER,
                "No lyrics \u{00b7} tap + to add them",
                FontId::proportional(13.0),
                FAINT,
            );
        }
        for (n, &i) in tl.cues.iter().enumerate() {
            let t0 = tl.line_starts[i];
            let t1 = tl.cues.get(n + 1).map_or(tl.fin_t.max(t0 + 400.0), |&j| tl.line_starts[j]);
            let (x0, x1) = (m.x(t0), m.x(t1));
            if x1 < lane.left() || x0 > lane.right() {
                continue;
            }
            let r = Rect::from_min_max(pos2(x0 + 1.5, lane.top() + 5.0), pos2((x1 - 1.5).max(x0 + 8.0), lane.bottom() - 5.0));
            let selected = self.st.sel_line == Some(i);
            let active = (t0..t1).contains(&now);
            let fill = if selected || active { YELLOW } else { YELLOW.gamma_multiply(0.82) };
            p.rect_filled(r, 9.0, fill);
            if selected {
                p.rect_stroke(r, 9.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Outside);
            }
            let mut tx = r.left().max(lane.left()) + 9.0;
            if let Some(fx) = self.st.project.lines.get(&i) {
                let c = fx.color.map_or(INK, |c| Color32::from_rgb(c[0], c[1], c[2]));
                p.add(Shape::convex_polygon(diamond_pts(pos2(tx + 3.0, r.center().y), 4.5), c, Stroke::new(1.0, INK)));
                tx += 12.0;
            }
            let ln = &tl.lines[i];
            let text: String = tl.text[ln.start..ln.start + ln.len].iter().collect::<String>().trim().to_string();
            p.with_clip_rect(r.shrink(2.0).intersect(lane)).text(
                pos2(tx, r.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::monospace(12.5),
                INK,
            );
        }
    }

    fn draw_cards(&self, p: &egui::Painter, lane: Rect, m: &Map) {
        let (start, end) = self.st.span();
        let tl = &self.st.tl;
        let first = tl.times.first().copied().unwrap_or(start);
        let look = &self.st.project.look;
        if !look.intro && !look.outro {
            p.text(
                pos2(lane.left() + 12.0, lane.center().y),
                Align2::LEFT_CENTER,
                "Intro and outro cards off",
                FontId::proportional(13.0),
                FAINT,
            );
        }
        let card = |a: f64, b: f64, label: &str| {
            let r = Rect::from_min_max(pos2(m.x(a) + 1.5, lane.top() + 5.0), pos2(m.x(b) - 1.5, lane.bottom() - 5.0));
            if r.width() > 2.0 {
                p.rect_filled(r, 9.0, TEAL);
                if self.sel_cards {
                    p.rect_stroke(r, 9.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Outside);
                }
                p.with_clip_rect(r.intersect(lane)).text(
                    pos2(r.left().max(lane.left()) + 9.0, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.5),
                    INK,
                );
            }
        };
        if look.intro && first > start {
            card(start, first, "Intro");
        }
        if look.outro && end > tl.end_t {
            card(tl.end_t, end, "Outro");
        }
    }

    fn draw_photos(&self, p: &egui::Painter, lane: Rect, m: &Map) {
        if self.st.project.photos.is_empty() {
            p.text(pos2(lane.left() + 12.0, lane.center().y), Align2::LEFT_CENTER, "No photos", FontId::proportional(13.0), FAINT);
            return;
        }
        let origin = self.st.project.video_start(&self.st.tl);
        let alpha = if self.st.value_at(Param::PhotoStrength) > 0.0 { 1.0 } else { 0.4 };
        for i in 0..self.st.project.photos.len() {
            let c = self.st.project.photo_clip(&self.st.tl, i);
            let r = Rect::from_min_max(
                pos2(m.x(origin + c.start_s * 1000.0) + 1.5, lane.top() + 5.0),
                pos2(m.x(origin + c.end_s * 1000.0) - 1.5, lane.bottom() - 5.0),
            );
            if r.right() < lane.left() || r.left() > lane.right() || r.width() < 2.0 {
                continue;
            }
            p.rect_filled(r, 9.0, VIOLET.gamma_multiply(alpha));
            if self.st.sel_media == Some(MediaClip::Photo(i)) {
                p.rect_stroke(r, 9.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Outside);
            }
            p.with_clip_rect(r.intersect(lane)).text(
                pos2(r.left().max(lane.left()) + 9.0, r.center().y),
                Align2::LEFT_CENTER,
                format!("Photo {}", i + 1),
                FontId::proportional(12.5),
                TEXT,
            );
        }
    }

    fn draw_layer(&self, p: &egui::Painter, lane: Rect, map: &Map, i: usize) {
        let layer = &self.st.project.layers[i];
        let origin = self.st.project.video_start(&self.st.tl);
        let x = map.x(origin + layer.start_s * 1000.0);
        let end = map.x(origin + layer.end_s * 1000.0).max(x + 3.0);
        let rect = Rect::from_min_max(pos2(x, lane.top() + 5.0), pos2(end, lane.bottom() - 5.0));
        if !rect.intersects(lane) {
            return;
        }
        let alpha = if layer.visible { 1.0 } else { 0.4 };
        p.rect_filled(rect, 8.0, VIOLET.gamma_multiply(alpha));
        if self.st.sel_layer == Some(i) {
            p.rect_stroke(rect, 8.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Inside);
        }
        p.with_clip_rect(rect.intersect(lane)).text(
            pos2(rect.left().max(lane.left()) + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            layer.label(),
            FontId::proportional(12.5),
            TEXT,
        );
    }

    fn draw_track(&self, p: &egui::Painter, lane: Rect, m: &Map, ti: usize) {
        let Some(tr) = self.st.project.keys.get(ti) else { return };
        let mid = lane.center().y;
        p.hline(lane.x_range(), mid, Stroke::new(1.0, LINE));
        if let (Some(a), Some(b)) = (tr.keys.first(), tr.keys.last()) {
            p.hline(m.x(a.t)..=m.x(b.t), mid, Stroke::new(3.0, YELLOW_DIM));
        }
        for (ki, k) in tr.keys.iter().enumerate() {
            let x = m.x(k.t);
            if x < lane.left() - 10.0 || x > lane.right() + 10.0 {
                continue;
            }
            let sel = self.st.sel_key == Some((ti, ki));
            let (fill, r) = if sel { (YELLOW, 8.0) } else { (TEXT, 6.5) };
            let c = pos2(x, mid);
            let shape = match k.ease {
                Ease::Linear => Shape::convex_polygon(diamond_pts(c, r), fill, Stroke::new(1.5, BG)),
                Ease::Hold => Shape::rect_filled(Rect::from_center_size(c, Vec2::splat(r * 1.5)), 2.0, fill),
                _ => Shape::circle_filled(c, r - 1.0, fill),
            };
            p.add(shape);
        }
        let label = tr.param.label();
        let g = p.layout_no_wrap(label.to_string(), FontId::proportional(11.5), DIM);
        let pill = Rect::from_min_size(pos2(lane.left() + 6.0, mid - 10.0), g.size() + vec2(14.0, 0.0)).with_max_y(mid + 10.0);
        p.rect_filled(pill, 10.0, PANEL);
        p.galley(pos2(pill.left() + 7.0, mid - g.size().y / 2.0), g, DIM);
    }

    fn fab(&mut self, ui: &mut Ui, area: Rect) {
        let c = pos2(area.right() - 48.0, area.bottom() - 48.0);
        let r = Rect::from_center_size(c, Vec2::splat(60.0));
        let resp = ui.interact(r, Id::unique("fab"), Sense::click());
        let p = ui.painter();
        p.circle_filled(c + vec2(0.0, 3.0), 30.0, Color32::from_black_alpha(110));
        p.circle_filled(c, 30.0, if resp.is_pointer_button_down_on() { YELLOW.gamma_multiply(0.85) } else { YELLOW });
        paint_icon(p, Rect::from_center_size(c, Vec2::splat(28.0)), Icon::Plus, INK);
        if resp.clicked() {
            self.add_open = true;
        }
    }

    fn add_menu(&mut self, ui: &mut Ui, safe: Rect) {
        let ctx = ui.ctx().clone();
        let full = ctx.content_rect();
        let items = [
            (Icon::Music, "Song"),
            (Icon::Lines, "Lyrics"),
            (Icon::Image, "Photos"),
            (Icon::Sparkle, "Preset"),
            (Icon::Diamond, "Keyframe"),
            (Icon::Sliders, "Effects"),
            (Icon::Camera, "Camera"),
            (Icon::Cover, "Cover"),
            (Icon::Sliders, "Layers"),
        ];
        let mut chosen = None;
        let mut close = false;
        egui::Area::new(Id::unique("add_menu")).order(egui::Order::Foreground).fixed_pos(full.min).show(&ctx, |ui| {
            let (_, bg) = ui.allocate_exact_size(full.size(), Sense::click());
            close = bg.clicked();
            let p = ui.painter();
            p.rect_filled(full, 0.0, Color32::from_black_alpha(150));
            let cols = 3;
            let tile = (safe.width() - 32.0) / cols as f32;
            let h = 64.0 + tile * items.len().div_ceil(cols) as f32 + 16.0;
            let sheet = Rect::from_min_max(pos2(full.left(), safe.bottom() - h), pos2(full.right(), full.bottom()));
            ui.interact(sheet, Id::unique("add_sheet"), Sense::click());
            p.rect_filled(sheet, egui::CornerRadius { nw: 22, ne: 22, sw: 0, se: 0 }, PANEL);
            p.rect_filled(Rect::from_center_size(pos2(sheet.center().x, sheet.top() + 10.0), vec2(40.0, 4.0)), 2.0, FAINT);
            p.text(pos2(safe.left() + 20.0, sheet.top() + 36.0), Align2::LEFT_CENTER, "Add", FontId::proportional(18.0), TEXT);
            for (k, (icon, label)) in items.iter().enumerate() {
                let (cx, cy) = ((k % cols) as f32, (k / cols) as f32);
                let r = Rect::from_min_size(pos2(safe.left() + 16.0 + cx * tile, sheet.top() + 60.0 + cy * tile), Vec2::splat(tile));
                let resp = ui.interact(r, Id::unique(("add_item", k)), Sense::click());
                let ic = Rect::from_center_size(pos2(r.center().x, r.top() + tile * 0.38), Vec2::splat(54.0));
                ui.painter().rect_filled(ic, 16.0, if resp.is_pointer_button_down_on() { PRESSED } else { CONTROL });
                paint_icon(ui.painter(), ic.shrink(15.0), *icon, if k == 0 { YELLOW } else { TEXT });
                ui.painter().text(pos2(r.center().x, ic.bottom() + 16.0), Align2::CENTER_CENTER, *label, FontId::proportional(13.5), TEXT);
                if resp.clicked() {
                    chosen = Some(k);
                }
            }
        });
        if let Some(k) = chosen {
            self.add_open = false;
            self.clear_selection();
            match k {
                0 => self.st.import_song(),
                1 => self.sheet = Some(Sheet::Lyrics),
                2 => self.st.add_photos(),
                3 => self.sheet = Some(Sheet::Preset),
                4 => self.sheet = Some(Sheet::Keyframe),
                5 => self.sheet = Some(Sheet::Effects),
                6 => self.sheet = Some(Sheet::Camera),
                7 => self.sheet = Some(Sheet::Cover),
                _ => self.sheet = Some(Sheet::Layers),
            }
        } else if close {
            self.add_open = false;
        }
    }

    // ---- lower panel ----

    fn lower_panel(&mut self, ui: &mut Ui, area: Rect, panel: Panel) {
        let p = ui.painter();
        // the sheet runs on behind the navigation bar
        let fill = area.with_max_y(ui.ctx().content_rect().bottom());
        p.rect_filled(fill, egui::CornerRadius { nw: 18, ne: 18, sw: 0, se: 0 }, PANEL);
        let rail = Rect::from_min_size(area.min, vec2(58.0, area.height()));
        p.vline(rail.right(), (area.top() + 14.0)..=(area.bottom() - 8.0), Stroke::new(1.0, LINE));
        let id = Id::unique("rail");
        let slot = |k: usize| Rect::from_min_size(pos2(rail.left() + 7.0, area.top() + 10.0 + k as f32 * 52.0), Vec2::splat(TOUCH));
        if icon_at(ui, slot(0), id.with(0), Icon::Back, TEXT, true).clicked() {
            if self.sheet.is_some() {
                self.sheet = None;
            } else {
                self.clear_selection();
            }
            return;
        }
        let key_on = self.sheet == Some(Sheet::Keyframe);
        if icon_at(ui, slot(1), id.with(1), Icon::Diamond, if key_on { YELLOW } else { TEXT }, true).clicked() {
            self.sheet = if key_on { None } else { Some(Sheet::Keyframe) };
            self.ease_view = false;
        }
        let ease_ok = matches!(panel, Panel::Key(..));
        if icon_at(ui, slot(2), id.with(2), Icon::Graph, if self.ease_view && ease_ok { YELLOW } else { TEXT }, ease_ok).clicked() {
            self.ease_view = !self.ease_view;
        }
        let content = Rect::from_min_max(pos2(rail.right() + 14.0, area.top() + 6.0), pos2(area.right() - 14.0, area.bottom()));
        let title = match panel {
            Panel::Sheet(s) => s.title().to_string(),
            Panel::Line(i) => format!("Lyric line {}", i + 1),
            Panel::Key(t, _) => format!("{} key", self.st.project.keys[t].param.label()),
            Panel::Audio => "Song".into(),
            Panel::Photo(i) => format!("Photo {}", i + 1),
            Panel::Cards => "Intro & outro".into(),
        };
        let title_r = Rect::from_min_size(content.min, vec2(content.width(), 40.0));
        ui.painter().text(pos2(title_r.left(), title_r.center().y), Align2::LEFT_CENTER, &title, FontId::proportional(17.0), TEXT);
        let clock = self.clock();
        text_in(ui.painter(), Rect::from_min_max(pos2(title_r.right() - 90.0, title_r.top()), title_r.max), &clock, 13.0, DIM);
        let body = Rect::from_min_max(pos2(content.left(), title_r.bottom() + 2.0), content.max);
        let mut cui = child(ui, body);
        let moved = self.keyboard_moved;
        egui::ScrollArea::vertical().id_salt(("panel", &title)).auto_shrink([false, false]).show(&mut cui, |ui| {
            ui.set_width(ui.available_width());
            match panel {
                Panel::Sheet(s) => self.sheet_body(ui, s),
                Panel::Line(i) => self.line_panel(ui, i),
                Panel::Key(t, k) => self.key_panel(ui, t, k),
                Panel::Audio => self.audio_panel(ui),
                Panel::Photo(i) => self.photo_panel(ui, i),
                Panel::Cards => self.cards_panel(ui),
            }
            ui.add_space(24.0);
            keep_focus_visible(ui, moved);
        });
    }
}

/// Scrolls the focused text field into view when the keyboard opens or resizes.
pub(super) fn keep_focus_visible(ui: &mut Ui, keyboard_moved: bool) {
    if !keyboard_moved {
        return;
    }
    if let Some(id) = ui.ctx().memory(|m| m.focused())
        && let Some(r) = ui.ctx().read_response(id)
        && ui.clip_rect().intersects(r.rect.expand(400.0))
    {
        ui.scroll_to_rect(r.rect.expand(12.0), Some(egui::Align::Center));
    }
}

/// Maps timeline ms to x: the playhead time sits at `cx`.
#[derive(Clone, Copy)]
struct Map {
    cx: f32,
    now: f64,
    ppm: f64,
}

impl Map {
    fn x(&self, t: f64) -> f32 {
        self.cx + ((t - self.now) * self.ppm) as f32
    }

    fn t(&self, x: f32) -> f64 {
        self.now + f64::from(x - self.cx) / self.ppm
    }
}

fn row_at(rows: &[Row], body: Rect, scroll: f32, y: f32) -> Option<(Row, Rect)> {
    let mut top = body.top() - scroll + 4.0;
    for &r in rows {
        let h = r.height();
        if y >= top && y < top + h {
            return Some((r, Rect::from_min_max(pos2(body.left(), top), pos2(body.right(), top + h))));
        }
        top += h;
    }
    None
}

fn nice_step(ms_per_px: f64) -> f64 {
    const STEPS: [f64; 10] = [200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 15_000.0, 30_000.0, 60_000.0, 120_000.0];
    STEPS.into_iter().find(|s| s / ms_per_px >= 64.0).unwrap_or(300_000.0)
}
