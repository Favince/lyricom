//! The Timeline panel: ruler, audio, lyric lines, photos, cards and keyframe tracks.

use super::theme::*;
use super::{State, fmt_time, sync};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, pos2};
use lyricom::export;
use lyricom::project::{Ease, MAX_OFFSET_S, PhotoClip, SongClip};

const HEAD_W: f32 = 148.0;
const RULER_H: f32 = 27.0;
const KEY_HIT: f32 = 7.0;

#[derive(Clone, Copy)]
enum RowKind {
    Audio,
    Lyrics,
    Photos,
    Cards,
    Track(usize),
}

impl RowKind {
    fn height(self) -> f32 {
        match self {
            RowKind::Audio => 52.0,
            RowKind::Lyrics => 38.0,
            RowKind::Photos | RowKind::Cards | RowKind::Track(_) => 24.0,
        }
    }
}

/// A keyframe edit from the context menu, applied after all rows are drawn.
enum KeyEdit {
    Ease(usize, usize, Ease),
    Delete(usize, usize),
}

/// Maps timeline ms to x inside the lanes.
#[derive(Clone, Copy)]
struct Map {
    left: f32,
    width: f32,
    v0: f64,
    vlen: f64,
}

pub(super) struct LyricDrag {
    line: usize,
    origin: f32,
    seconds_per_px: f64,
    start: f64,
    target: f64,
    lo: f64,
    hi: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaClip {
    Audio,
    Photo(usize),
}

#[derive(Clone, Copy)]
enum Trim {
    Move,
    Left,
    Right,
}

#[derive(Clone, Copy)]
pub(super) struct MediaDrag {
    clip: MediaClip,
    trim: Trim,
    origin_x: f32,
    seconds_per_px: f64,
    delta: f64,
}

impl Map {
    fn x(&self, t: f64) -> f32 {
        self.left + ((t - self.v0) / self.vlen) as f32 * self.width
    }

    fn t(&self, x: f32) -> f64 {
        self.v0 + ((x - self.left) / self.width) as f64 * self.vlen
    }
}

fn clip_rect(lane: Rect, map: &Map, origin: f64, start: f64, end: f64) -> Rect {
    let x = map.x(origin + start * 1000.0);
    Rect::from_min_max(pos2(x, lane.top() + 3.0), pos2(map.x(origin + end * 1000.0).max(x + 3.0), lane.bottom() - 3.0))
}

fn trim_hit(rect: Rect, pointer: Pos2) -> Trim {
    let handle = (rect.width() * 0.25).min(7.0);
    if pointer.x - rect.left() <= handle {
        Trim::Left
    } else if rect.right() - pointer.x <= handle {
        Trim::Right
    } else {
        Trim::Move
    }
}

fn paint_trim_handles(p: &egui::Painter, r: Rect, color: Color32) {
    let handle = (r.width() * 0.24).min(4.0);
    for x in [r.left() + handle, r.right() - handle] {
        p.vline(x, (r.top() + 4.0)..=(r.bottom() - 4.0), Stroke::new(1.5, color));
    }
}

/// A key shape that hints at its ease: diamond (linear), circle (ease), square (hold).
fn key_shape(c: Pos2, ease: Ease, fill: Color32, stroke: Stroke) -> Shape {
    let r = 5.0;
    match ease {
        Ease::Linear => Shape::convex_polygon(diamond_pts(c, r + 0.5), fill, stroke),
        Ease::Ease => Shape::circle_filled(c, r - 0.5, fill),
        Ease::Hold => Shape::rect_filled(Rect::from_center_size(c, Vec2::splat(r * 1.6)), 1.0, fill),
    }
}

fn nice_step(ms_per_px: f64) -> f64 {
    const STEPS: [f64; 11] = [100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 15_000.0, 30_000.0, 60_000.0, 120_000.0];
    STEPS.into_iter().find(|s| s / ms_per_px >= 70.0).unwrap_or(300_000.0)
}

impl State {
    pub fn panel_timeline(&mut self, ui: &mut Ui) {
        let (start, end) = self.editor_span();
        let total = (end - start).max(1000.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(fmt_time(self.now_t() - start)).monospace().strong().color(CYAN));
            ui.label(egui::RichText::new(format!("/ {}", fmt_time(total))).monospace().color(SILVER_DIM));
            ui.separator();
            if ui
                .add(egui::Button::new("Snap to beats").selected(self.snap_beats))
                .on_hover_text("Snap dragged lyric clips to nearby beat markers")
                .clicked()
            {
                self.snap_beats = !self.snap_beats;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Fit").on_hover_text("Show the entire timeline").clicked() {
                    self.tl_view = None;
                }
                let zoom_in = ui.button("+").on_hover_text("Zoom in").clicked();
                let zoom_out = ui.button("−").on_hover_text("Zoom out").clicked();
                if zoom_in || zoom_out {
                    let (v0, len) = self.tl_view.unwrap_or((start, total));
                    let anchor = self.now_t().clamp(v0, v0 + len);
                    let next = (len * if zoom_in { 0.5 } else { 2.0 }).clamp(400.0, total);
                    self.tl_view = Some((anchor - (anchor - v0) * next / len, next));
                }
            });
        });
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        if full.width() < HEAD_W + 40.0 || full.height() < RULER_H + 20.0 {
            return;
        }
        let lanes_left = full.left() + HEAD_W;
        let lanes_w = full.right() - lanes_left - 6.0;

        // zoom and scroll
        let (mut v0, mut vlen) = self.tl_view.unwrap_or((start, total));
        let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| full.contains(*p));
        if let Some(hp) = hover.filter(|_| self.lyric_drag.is_none() && self.media_drag.is_none()) {
            let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta()));
            let map = Map { left: lanes_left, width: lanes_w, v0, vlen };
            if zoom != 1.0 {
                let anchor = map.t(hp.x.max(lanes_left));
                let new_len = (vlen / zoom as f64).clamp(400.0, total);
                v0 = anchor - (anchor - v0) * new_len / vlen;
                vlen = new_len;
                self.tl_view = Some((v0, vlen));
            } else if hp.x < lanes_left && scroll.y != 0.0 {
                // wheel over the layer names scrolls the rows
                self.tl_vscroll -= scroll.y;
            } else if scroll != Vec2::ZERO {
                let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                v0 -= dx as f64 * vlen / lanes_w as f64;
                self.tl_view = Some((v0, vlen));
            }
        }
        if vlen >= total - 1.0 {
            // fully zoomed out: always fit, so a longer song still fits
            self.tl_view = None;
            v0 = start;
            vlen = total;
        } else {
            v0 = v0.clamp(start, end - vlen);
            self.tl_view = Some((v0, vlen));
        }
        let map = Map { left: lanes_left, width: lanes_w, v0, vlen };

        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, STAGE);

        // rows
        let mut rows = vec![RowKind::Audio, RowKind::Lyrics, RowKind::Photos, RowKind::Cards];
        rows.extend((0..self.project.keys.len()).map(RowKind::Track));
        let rows_h: f32 = rows.iter().map(|r| r.height()).sum();
        let body = Rect::from_min_max(pos2(full.left(), full.top() + RULER_H), full.max);
        self.tl_vscroll = self.tl_vscroll.clamp(0.0, (rows_h - body.height()).max(0.0));
        let body_p = painter.with_clip_rect(body);
        let mut y = body.top() - self.tl_vscroll;
        let now = self.now_t();
        let mut seek_to: Option<(f64, bool, bool)> = None; // (t, started, stopped)
        // key edits from the context menu wait until the rows are drawn: deleting a track's
        // last key removes the track, which would shift the rows still to come
        let mut key_edit: Option<KeyEdit> = None;

        for (ri, row) in rows.iter().copied().enumerate() {
            let h = row.height();
            let head = Rect::from_min_size(pos2(full.left(), y), Vec2::new(HEAD_W, h));
            let lane = Rect::from_min_max(pos2(lanes_left, y), pos2(full.right(), y + h));
            y += h;
            if lane.bottom() < body.top() || lane.top() > body.bottom() {
                continue;
            }
            let bg = if ri % 2 == 0 { STAGE } else { BAR };
            body_p.rect_filled(lane, 0.0, bg);
            body_p.rect_filled(head, 0.0, PANEL);
            body_p.hline(full.x_range(), lane.bottom() - 0.5, Stroke::new(1.0, EDGE));
            let name = match row {
                RowKind::Audio => "Audio".to_string(),
                RowKind::Lyrics => format!("Lyrics  ·  {}", self.tl.cues.len()),
                RowKind::Photos => "Photos".into(),
                RowKind::Cards => "Cards".into(),
                RowKind::Track(i) => self.project.keys.get(i).map_or_else(String::new, |tr| tr.param.label().to_string()),
            };
            let (name_col, ind) = match row {
                RowKind::Track(_) => (SILVER, 16.0),
                RowKind::Audio | RowKind::Lyrics => (SILVER, 10.0),
                _ => (SILVER_DIM, 10.0),
            };
            if let RowKind::Track(_) = row {
                body_p.add(Shape::convex_polygon(diamond_pts(pos2(head.left() + 8.0, head.center().y), 3.5), CYAN_DEEP, Stroke::NONE));
            }
            body_p.with_clip_rect(head.shrink2(Vec2::new(4.0, 0.0))).text(
                pos2(head.left() + ind, head.center().y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(12.0),
                name_col,
            );
            let lp = body_p.with_clip_rect(lane.intersect(body));
            let resp = ui.interact(lane.intersect(body), ui.scope_id().with(("tl_row", ri)), Sense::click_and_drag());

            if matches!(row, RowKind::Audio | RowKind::Photos) {
                let pointer = if resp.drag_started() { ui.input(|i| i.pointer.press_origin()) } else { resp.interact_pointer_pos() };
                let hit = if matches!(row, RowKind::Audio) {
                    self.draw_audio(&lp, lane, &map, pointer)
                } else {
                    self.draw_photos(&lp, lane, &map, pointer)
                };
                if self.edit_media_gesture(row, &resp, hit, pointer, &map) {
                    continue;
                }
            }
            match row {
                RowKind::Audio | RowKind::Photos => {}
                RowKind::Lyrics => {
                    let click_pos = if resp.drag_started() { ui.input(|i| i.pointer.press_origin()) } else { resp.interact_pointer_pos() };
                    let hit = self.draw_lyrics(&lp, lane, &map, click_pos);
                    if resp.drag_started()
                        && let Some((i, origin)) = hit.zip(click_pos)
                        && let Some((time, lo, hi)) = self.cue_bounds(i)
                    {
                        self.pause_playback();
                        self.sel_line = Some(i);
                        self.sel_key = None;
                        self.sel_media = None;
                        self.lyric_drag = Some(LyricDrag {
                            line: i,
                            origin: origin.x,
                            seconds_per_px: vlen / lanes_w as f64 / 1000.0,
                            start: time,
                            target: time,
                            lo,
                            hi,
                        });
                    }
                    if let Some(drag) = &mut self.lyric_drag {
                        if let Some(p) = resp.interact_pointer_pos() {
                            let raw = drag.start + f64::from(p.x - drag.origin) * drag.seconds_per_px;
                            let snap = self
                                .snap_beats
                                .then(|| {
                                    let zero = if self.tl.timed { 0.0 } else { self.project.offset_s };
                                    sync::near_beat(&self.beats, (raw - zero) * 1000.0, drag.seconds_per_px * 8000.0)
                                        .map(|t| t / 1000.0 + zero)
                                        .filter(|&s| (drag.lo..=drag.hi).contains(&s))
                                })
                                .flatten();
                            drag.target = snap.unwrap_or(raw).clamp(drag.lo, drag.hi);
                        }
                        if resp.drag_stopped() {
                            let drag = self.lyric_drag.take().unwrap();
                            self.move_cue(drag.line, drag.target, true);
                        }
                        continue;
                    }
                    if resp.clicked()
                        && let Some(i) = hit
                    {
                        self.sel_line = Some(i);
                        self.sel_key = None;
                        self.sel_media = None;
                        if resp.double_clicked() {
                            seek_to = Some((self.tl.line_starts[i], false, false));
                        }
                        continue;
                    }
                }
                RowKind::Cards => self.draw_cards(&lp, lane, &map, start, self.span().1),
                RowKind::Track(ti) => {
                    if self.track_row(ui, &lp, lane, &map, ti, &resp, &mut key_edit) {
                        continue;
                    }
                }
            }
            // empty space scrubs
            if let Some(p) = resp.interact_pointer_pos()
                && (resp.clicked() || resp.dragged() || resp.drag_started())
            {
                seek_to = Some((map.t(p.x), resp.drag_started(), false));
            }
            if resp.drag_stopped() || resp.clicked() {
                seek_to = Some((seek_to.map_or(now, |s| s.0), false, true));
            }
        }
        if !ui.input(|input| input.pointer.primary_down()) {
            self.lyric_drag = None;
            self.media_drag = None;
        }

        match key_edit {
            Some(KeyEdit::Ease(ti, ki, e)) => {
                if let Some(k) = self.project.keys.get_mut(ti).and_then(|tr| tr.keys.get_mut(ki)) {
                    k.ease = e;
                    self.discrete = true;
                }
            }
            Some(KeyEdit::Delete(ti, ki)) => self.remove_key(ti, ki),
            None => {}
        }

        // ruler (drawn last so it sits over rows)
        let ruler = Rect::from_min_max(full.min, pos2(full.right(), full.top() + RULER_H));
        painter.rect_filled(ruler, 0.0, BAR);
        painter.hline(full.x_range(), ruler.bottom() - 0.5, Stroke::new(1.0, EDGE));
        painter.text(pos2(full.left() + 10.0, ruler.center().y), Align2::LEFT_CENTER, "TRACK", FontId::proportional(11.0), SILVER_DIM);
        let rp = painter.with_clip_rect(Rect::from_min_max(pos2(lanes_left, ruler.top()), ruler.max));
        let step = nice_step(vlen / lanes_w as f64);
        let minor = step / 5.0;
        let mut t = start + ((v0 - start) / minor).floor() * minor;
        while t <= v0 + vlen + minor {
            let x = map.x(t);
            let k = ((t - start) / minor).round() as i64;
            if k % 5 == 0 {
                rp.vline(x, ruler.y_range(), Stroke::new(1.0, MUTED));
                let s = ((t - start) / 1000.0).max(0.0);
                let label = if step < 1000.0 {
                    format!("{}:{:04.1}", (s / 60.0) as u32, s % 60.0)
                } else {
                    format!("{}:{:02}", (s / 60.0) as u32, (s % 60.0).round() as u32 % 60)
                };
                rp.text(pos2(x + 4.0, ruler.top() + 3.0), Align2::LEFT_TOP, label, FontId::proportional(10.5), SILVER_DIM);
                body_p.with_clip_rect(Rect::from_min_max(pos2(lanes_left, body.top()), body.max)).vline(
                    x,
                    body.y_range(),
                    Stroke::new(1.0, EDGE.gamma_multiply(0.48)),
                );
            } else {
                rp.vline(x, (ruler.bottom() - 5.0)..=ruler.bottom(), Stroke::new(1.0, Color32::from_rgb(0x2a, 0x33, 0x3a)));
            }
            t += minor;
        }
        let rresp = ui.interact(
            Rect::from_min_max(pos2(lanes_left, ruler.top()), ruler.max),
            ui.scope_id().with("tl_ruler"),
            Sense::click_and_drag(),
        );
        if let Some(p) = rresp.interact_pointer_pos()
            && (rresp.clicked() || rresp.dragged() || rresp.drag_started())
        {
            seek_to = Some((map.t(p.x), rresp.drag_started(), rresp.clicked()));
        }
        if rresp.drag_stopped() {
            seek_to = Some((seek_to.map_or(now, |s| s.0), false, true));
        }

        // header separator
        painter.vline(lanes_left - 0.5, full.y_range(), Stroke::new(1.0, EDGE));

        // playhead
        let px = map.x(now);
        if px >= lanes_left - 1.0 && px <= full.right() {
            painter.vline(px, (ruler.top() + 6.0)..=full.bottom(), Stroke::new(1.5, RED));
            let top = ruler.top() + 4.0;
            painter.add(Shape::convex_polygon(
                vec![pos2(px - 5.0, top), pos2(px + 5.0, top), pos2(px + 5.0, top + 8.0), pos2(px, top + 13.0), pos2(px - 5.0, top + 8.0)],
                RED,
                Stroke::NONE,
            ));
        }

        // scroll hint when rows are hidden
        if rows_h > body.height() + 1.0 {
            let frac = body.height() / rows_h;
            let bar_h = (body.height() * frac).max(16.0);
            let off = self.tl_vscroll / (rows_h - body.height()) * (body.height() - bar_h);
            let bar = Rect::from_min_size(pos2(full.right() - 4.0, body.top() + off), Vec2::new(3.0, bar_h));
            painter.rect_filled(bar, 1.5, MUTED);
        }

        if let Some((t, started, stopped)) = seek_to {
            if started && self.playing {
                self.resume_after_scrub = true;
                self.pause_playback();
            }
            if (t - self.now_t()).abs() > 0.5 || started {
                self.seek(t);
            }
            if stopped && self.resume_after_scrub {
                self.resume_after_scrub = false;
                self.play();
            }
        }
    }

    fn edit_media_gesture(
        &mut self,
        row: RowKind,
        resp: &egui::Response,
        hit: Option<(MediaClip, Trim)>,
        pointer: Option<Pos2>,
        map: &Map,
    ) -> bool {
        if resp.drag_started()
            && let Some(((clip, trim), p)) = hit.zip(pointer)
        {
            self.pause_playback();
            self.select_media(clip);
            self.media_drag =
                Some(MediaDrag { clip, trim, origin_x: p.x, seconds_per_px: map.vlen / f64::from(map.width) / 1000.0, delta: 0.0 });
        }
        if let Some(drag) = &mut self.media_drag
            && matches!((row, drag.clip), (RowKind::Audio, MediaClip::Audio) | (RowKind::Photos, MediaClip::Photo(_)))
        {
            if let Some(p) = resp.interact_pointer_pos() {
                drag.delta = f64::from(p.x - drag.origin_x) * drag.seconds_per_px;
            }
            if resp.drag_stopped() {
                let drag = self.media_drag.take().unwrap();
                match drag.clip {
                    MediaClip::Audio => {
                        if let Some(c) = self.dragged_audio(drag) {
                            self.set_audio_clip(c, true);
                        }
                    }
                    MediaClip::Photo(i) => {
                        let clip = self.dragged_photo(i, drag);
                        self.project.photo_clips.insert(i, clip);
                        self.discrete = true;
                    }
                }
            }
            return true;
        }
        if resp.clicked()
            && let Some((clip, _)) = hit
        {
            self.select_media(clip);
            return true;
        }
        false
    }

    fn dragged_audio(&self, d: MediaDrag) -> Option<SongClip> {
        let mut c = self.audio_clip()?;
        let duration = self.song_info()?.duration_s.min(MAX_OFFSET_S);
        let min_span = (c.out_s - c.in_s).min(0.05);
        match d.trim {
            Trim::Move => c.start_s = (c.start_s + d.delta).clamp(0.0, MAX_OFFSET_S),
            Trim::Left => {
                let delta = d.delta.clamp(-c.in_s.min(c.start_s), c.out_s - c.in_s - min_span);
                c.in_s += delta;
                c.start_s += delta;
            }
            Trim::Right => c.out_s = (c.out_s + d.delta).clamp((c.in_s + min_span).min(c.out_s), duration.max(c.out_s)),
        }
        Some(c)
    }

    fn dragged_photo(&self, i: usize, d: MediaDrag) -> PhotoClip {
        let mut c = self.project.photo_clip(&self.tl, i);
        c.start_s = c.start_s.clamp(0.0, MAX_OFFSET_S - 0.05);
        c.end_s = c.end_s.clamp(c.start_s + 0.05, MAX_OFFSET_S);
        match d.trim {
            Trim::Move => {
                let delta = d.delta.clamp(-c.start_s, MAX_OFFSET_S - c.end_s);
                c.start_s += delta;
                c.end_s += delta;
            }
            Trim::Left => c.start_s = (c.start_s + d.delta).clamp(0.0, c.end_s - 0.05),
            Trim::Right => c.end_s = (c.end_s + d.delta).clamp(c.start_s + 0.05, MAX_OFFSET_S),
        }
        c
    }

    fn draw_audio(&self, p: &egui::Painter, lane: Rect, map: &Map, pointer: Option<Pos2>) -> Option<(MediaClip, Trim)> {
        let mid = lane.center().y;
        let clip = self.media_drag.filter(|d| d.clip == MediaClip::Audio).and_then(|d| self.dragged_audio(d)).or_else(|| self.audio_clip());
        let Some((s, clip)) = self.song_info().zip(clip) else {
            let msg = if self.analyzing.is_some() {
                "Analyzing waveform…"
            } else if self.song_info().is_some() {
                "Audio trim is outside the source"
            } else {
                "Import a song to show its waveform"
            };
            p.text(pos2(lane.left() + 10.0, mid), Align2::LEFT_CENTER, msg, FontId::proportional(11.5), SILVER_DIM);
            return None;
        };
        let origin = self.project.video_start(&self.tl);
        let rect = clip_rect(lane, map, origin, clip.start_s, clip.end_s());
        if !rect.intersects(lane) {
            return None;
        }
        let selected = self.sel_media == Some(MediaClip::Audio);
        let stroke = if selected { CYAN } else { CYAN_DEEP };
        p.rect(rect, 4.0, CYAN_DIM, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
        let wave = p.with_clip_rect(rect.intersect(lane).shrink(1.0));
        let col = CYAN.gamma_multiply(0.55);
        let mut x = lane.left().max(rect.left());
        let to_source = |x| clip.in_s + (map.t(x) - origin) / 1000.0 - clip.start_s;
        while x < lane.right().min(rect.right()) {
            let a = to_source(x).max(clip.in_s) / export::PEAK_S;
            let b = to_source(x + 2.0).min(clip.out_s) / export::PEAK_S;
            let i = (a as usize).min(s.peaks.len());
            let j = (b.ceil() as usize).min(s.peaks.len());
            if i < j {
                let peak = s.peaks[i..j].iter().copied().fold(0.0, f32::max);
                let h = (peak * (lane.height() * 0.5 - 6.0)).max(0.5);
                wave.vline(x, (mid - h)..=(mid + h), Stroke::new(1.0, col));
            }
            x += 2.0;
        }
        for &b in &s.onsets {
            if !(clip.in_s..clip.out_s).contains(&b) {
                continue;
            }
            let x = map.x(origin + (clip.start_s + b - clip.in_s) * 1000.0);
            if lane.x_range().contains(x) {
                p.vline(x, (lane.bottom() - 8.0)..=(lane.bottom() - 3.0), Stroke::new(1.0, AMBER.gamma_multiply(0.8)));
            }
        }
        if selected {
            paint_trim_handles(p, rect, stroke);
        }
        pointer.filter(|&pos| rect.contains(pos)).map(|pos| (MediaClip::Audio, trim_hit(rect, pos)))
    }

    /// Draws lyric clips and returns the cue under the pointer.
    fn draw_lyrics(&self, p: &egui::Painter, lane: Rect, map: &Map, pointer: Option<Pos2>) -> Option<usize> {
        let tl = &self.tl;
        let now = self.now_t();
        let mut hit = None;
        for (n, &i) in tl.cues.iter().enumerate() {
            let t0 = tl.line_starts[i];
            let t1 = tl.cues.get(n + 1).map_or(tl.fin_t.max(t0 + 400.0), |&j| tl.line_starts[j]);
            let (x0, x1) = (map.x(t0), map.x(t1));
            if x1 < lane.left() || x0 > lane.right() {
                continue;
            }
            let r = Rect::from_min_max(pos2(x0 + 1.0, lane.top() + 4.0), pos2((x1 - 1.0).max(x0 + 7.0), lane.bottom() - 4.0));
            let selected = self.sel_line == Some(i);
            let fx = self.project.lines.get(&i);
            let active = (t0..t1).contains(&now);
            let fill = if selected {
                CYAN_DEEP
            } else if active {
                Color32::from_rgb(29, 64, 76)
            } else {
                CYAN_DIM
            };
            p.rect(
                r,
                CornerRadius::same(3),
                fill,
                Stroke::new(1.0, if selected || active { CYAN } else { CYAN_DEEP }),
                egui::StrokeKind::Inside,
            );
            let mut tx = r.left() + 6.0;
            if let Some(fx) = fx {
                let c = fx.color.map_or(AMBER, |c| Color32::from_rgb(c[0], c[1], c[2]));
                p.rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 }, c);
                tx += 2.0;
            }
            let ln = &tl.lines[i];
            let text: String = tl.text[ln.start..ln.start + ln.len].iter().collect::<String>().trim().to_string();
            p.with_clip_rect(r.shrink(1.0).intersect(lane)).text(
                pos2(tx, r.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::monospace(11.0),
                if selected { Color32::WHITE } else { SILVER },
            );
            if pointer.is_some_and(|c| r.contains(c)) {
                hit = Some(i);
            }
        }
        if let Some(drag) = &self.lyric_drag {
            let x = map.x(self.song_t(drag.target));
            p.vline(x, lane.y_range(), Stroke::new(2.0, AMBER));
            let label = fmt_time(drag.target * 1000.0);
            let label_x = (x + 7.0).min(lane.right() - 65.0).max(lane.left() + 6.0);
            let badge = Rect::from_min_size(pos2(label_x - 3.0, lane.top() + 8.0), Vec2::new(64.0, 21.0));
            p.rect_filled(badge, 4.0, AMBER);
            p.text(badge.center(), Align2::CENTER_CENTER, label, FontId::monospace(11.0), BG);
        }
        hit
    }

    fn draw_photos(&self, p: &egui::Painter, lane: Rect, map: &Map, pointer: Option<Pos2>) -> Option<(MediaClip, Trim)> {
        let origin = self.project.video_start(&self.tl);
        let mut hit = None;
        for (i, path) in self.project.photos.iter().enumerate() {
            let target = MediaClip::Photo(i);
            let clip = self
                .media_drag
                .filter(|d| d.clip == target)
                .map_or_else(|| self.project.photo_clip(&self.tl, i), |d| self.dragged_photo(i, d));
            let r = clip_rect(lane, map, origin, clip.start_s, clip.end_s);
            if !r.intersects(lane) {
                continue;
            }
            let selected = self.sel_media == Some(target);
            p.rect(
                r,
                3.0,
                Color32::from_rgb(52, 42, 76),
                Stroke::new(1.0, if selected { SILVER } else { MUTED }),
                egui::StrokeKind::Inside,
            );
            if selected {
                paint_trim_handles(p, r, SILVER);
            }
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            p.with_clip_rect(r.intersect(lane)).text(
                pos2(r.left() + 9.0, r.center().y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(11.0),
                SILVER,
            );
            if let Some(pos) = pointer.filter(|pos| r.contains(*pos)) {
                hit = Some((target, trim_hit(r, pos)));
            }
        }
        hit
    }

    fn draw_cards(&self, p: &egui::Painter, lane: Rect, map: &Map, start: f64, end: f64) {
        let tl = &self.tl;
        let first = tl.times.first().copied().unwrap_or(start);
        let look = &self.project.look;
        let card = |a: f64, b: f64, label: &str| {
            let r = Rect::from_min_max(pos2(map.x(a) + 1.0, lane.top() + 3.0), pos2(map.x(b) - 1.0, lane.bottom() - 3.0));
            if r.width() > 1.0 {
                p.rect_filled(r, 3.0, Color32::from_rgb(0x2a, 0x22, 0x14));
                p.with_clip_rect(r.intersect(lane)).text(
                    pos2(r.left() + 5.0, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(10.5),
                    AMBER,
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

    /// Draws and edits one keyframe track. Returns true when the pointer interacted with a key.
    #[allow(clippy::too_many_arguments)]
    fn track_row(
        &mut self,
        ui: &Ui,
        p: &egui::Painter,
        lane: Rect,
        map: &Map,
        ti: usize,
        resp: &egui::Response,
        key_edit: &mut Option<KeyEdit>,
    ) -> bool {
        let mid = lane.center().y;
        let Some(keys) = self.project.keys.get(ti).map(|tr| tr.keys.clone()) else { return false };
        // value curve hint: a faint line between keys
        if keys.len() > 1 {
            let pts: Vec<Pos2> = keys.iter().map(|k| pos2(map.x(k.t), mid)).collect();
            p.line(pts, Stroke::new(1.0, Color32::from_rgb(0x1f, 0x3d, 0x46)));
        }
        for (ki, k) in keys.iter().enumerate() {
            let x = map.x(k.t);
            if x < lane.left() - 8.0 || x > lane.right() + 8.0 {
                continue;
            }
            let sel = self.sel_key == Some((ti, ki));
            let fill = if sel { CYAN } else { SILVER_DIM };
            p.add(key_shape(pos2(x, mid), k.ease, fill, Stroke::new(1.0, if sel { Color32::WHITE } else { fill })));
        }

        let hit = |pos: Pos2| {
            keys.iter()
                .enumerate()
                .filter(|(_, k)| (map.x(k.t) - pos.x).abs() <= KEY_HIT)
                .min_by(|a, b| (map.x(a.1.t) - pos.x).abs().total_cmp(&(map.x(b.1.t) - pos.x).abs()))
        };
        let mut used = false;
        if resp.drag_started()
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some((ki, _)) = hit(pos)
        {
            self.key_drag = Some((ti, ki));
            self.sel_key = Some((ti, ki));
            self.sel_line = None;
            self.sel_media = None;
            used = true;
        }
        if let Some((dt, dk)) = self.key_drag.filter(|(t, _)| *t == ti) {
            used = true;
            if resp.dragged()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let t = map.t(pos.x).max(0.0);
                if let Some(nk) = self.project.keys.get_mut(dt).and_then(|tr| tr.move_key(dk, t)) {
                    self.key_drag = Some((dt, nk));
                    self.sel_key = Some((dt, nk));
                }
            }
            if resp.drag_stopped() {
                self.key_drag = None;
            }
        }
        if (resp.clicked() || resp.secondary_clicked())
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some((ki, _)) = hit(pos)
        {
            self.sel_key = Some((ti, ki));
            self.sel_line = None;
            self.sel_media = None;
            used = true;
        }
        if let Some(pos) = resp.hover_pos()
            && hit(pos).is_some()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        resp.context_menu(|ui| {
            let Some((sti, ski)) = self.sel_key.filter(|(t, _)| *t == ti) else {
                ui.label(egui::RichText::new("Right-click a keyframe").color(SILVER_DIM));
                return;
            };
            ui.set_min_width(140.0);
            let key = self.project.keys.get(sti).and_then(|tr| tr.keys.get(ski)).copied();
            for e in Ease::ALL {
                if ui.add(egui::Button::new(e.label()).selected(key.map(|k| k.ease) == Some(e))).clicked() {
                    *key_edit = Some(KeyEdit::Ease(sti, ski, e));
                }
            }
            ui.separator();
            if ui.button("Go to keyframe").clicked()
                && let Some(k) = key
            {
                self.seek(k.t);
            }
            if ui.button("Delete").clicked() {
                *key_edit = Some(KeyEdit::Delete(sti, ski));
            }
        });
        used || resp.context_menu_opened()
    }
}
