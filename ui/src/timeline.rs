//! The Timeline panel: a toolbar, the ruler, then track headers and the audio, lyric, cards,
//! photo and keyframe tracks.

use super::mobile::widgets::{Icon, paint_icon};
use super::theme::*;
use super::{State, fmt_time, sync};
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use lyricom::export;
use lyricom::project::{Ease, MAX_OFFSET_S, Param, PhotoClip, SongClip};

const HEAD_W: f32 = 168.0;
const RULER_H: f32 = 26.0;
const KEY_HIT: f32 = 7.0;
/// Shortest visible range when zoomed in, in ms.
const MIN_VIEW: f64 = 400.0;

const AUDIO_FILL: Color32 = Color32::from_rgb(0x0f, 0x3b, 0x38);
const AUDIO_WAVE: Color32 = Color32::from_rgb(0x34, 0xc6, 0xad);
const LYRIC_FILL: Color32 = Color32::from_rgb(0x24, 0x37, 0x55);
const LYRIC_ACTIVE: Color32 = Color32::from_rgb(0x2c, 0x46, 0x6e);
const LYRIC_TEXT: Color32 = Color32::from_rgb(0xdb, 0xe6, 0xff);
const CARD_FILL: Color32 = Color32::from_rgb(0x3a, 0x2b, 0x55);
const CARD_TEXT: Color32 = Color32::from_rgb(0xdc, 0xcd, 0xff);
const PHOTO_FILL: Color32 = Color32::from_rgb(0x2a, 0x22, 0x40);

#[derive(Clone, Copy)]
enum RowKind {
    Audio,
    Lyrics,
    Photos,
    Cards,
    Layer(usize),
    Track(usize),
}

impl RowKind {
    fn height(self) -> f32 {
        match self {
            RowKind::Audio => 58.0,
            RowKind::Lyrics => 40.0,
            RowKind::Photos => 46.0,
            RowKind::Cards | RowKind::Layer(_) => 30.0,
            RowKind::Track(_) => 28.0,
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
    Layer(usize),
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
        Ease::Hold => Shape::rect_filled(Rect::from_center_size(c, Vec2::splat(r * 1.6)), 1.0, fill),
        _ => Shape::circle_filled(c, r - 0.5, fill),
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
        self.timeline_toolbar(ui, start, total);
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
                let new_len = (vlen / zoom as f64).clamp(MIN_VIEW, total);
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
        rows.extend((0..self.project.layers.len()).rev().map(RowKind::Layer));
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
            body_p.rect_filled(lane, 0.0, STAGE);
            body_p.hline(lane.x_range(), lane.bottom() - 0.5, Stroke::new(1.0, BG));
            self.track_header(ui, &body_p, head, body, row, ri);
            let lp = body_p.with_clip_rect(lane.intersect(body));
            let resp = ui.interact(lane.intersect(body), ui.scope_id().with(("tl_row", ri)), Sense::click_and_drag());

            if matches!(row, RowKind::Audio | RowKind::Photos | RowKind::Layer(_)) {
                let pointer = if resp.drag_started() { ui.input(|i| i.pointer.press_origin()) } else { resp.interact_pointer_pos() };
                let hit = match row {
                    RowKind::Audio => self.draw_audio(&lp, lane, &map, pointer),
                    RowKind::Photos => {
                        let thumbs: Vec<_> = (0..self.project.photos.len()).map(|i| self.photo_thumb(i)).collect();
                        self.draw_photos(&lp, lane, &map, pointer, &thumbs)
                    }
                    RowKind::Layer(i) => self.draw_layer(&lp, lane, &map, pointer, i),
                    _ => None,
                };
                if self.edit_media_gesture(row, &resp, hit, pointer, &map) {
                    continue;
                }
            }
            match row {
                RowKind::Audio | RowKind::Photos | RowKind::Layer(_) => {}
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
        painter.rect_filled(ruler, 0.0, PANEL);
        painter.hline(full.x_range(), ruler.bottom() - 0.5, Stroke::new(1.0, EDGE));
        painter.text(pos2(full.left() + 12.0, ruler.center().y), Align2::LEFT_CENTER, fmt_time(now - start), FontId::monospace(12.0), CYAN);
        let rp = painter.with_clip_rect(Rect::from_min_max(pos2(lanes_left, ruler.top()), ruler.max));
        let step = nice_step(vlen / lanes_w as f64);
        let minor = step / 5.0;
        let mut t = start + ((v0 - start) / minor).floor() * minor;
        while t <= v0 + vlen + minor {
            let x = map.x(t);
            let k = ((t - start) / minor).round() as i64;
            if k % 5 == 0 {
                rp.vline(x, (ruler.bottom() - 9.0)..=ruler.bottom(), Stroke::new(1.0, MUTED));
                let s = ((t - start) / 1000.0).max(0.0);
                let label = if step < 1000.0 {
                    format!("{}:{:04.1}", (s / 60.0) as u32, s % 60.0)
                } else {
                    format!("{}:{:02}", (s / 60.0) as u32, (s % 60.0).round() as u32 % 60)
                };
                rp.text(pos2(x + 4.0, ruler.top() + 4.0), Align2::LEFT_TOP, label, FontId::proportional(10.5), SILVER_DIM);
            } else {
                rp.vline(x, (ruler.bottom() - 4.0)..=ruler.bottom(), Stroke::new(1.0, EDGE));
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

        // playhead: a white line with a cyan handle on the ruler
        let px = map.x(now);
        if px >= lanes_left - 1.0 && px <= full.right() {
            painter.with_clip_rect(Rect::from_min_max(pos2(lanes_left - 7.0, full.top()), full.max)).vline(
                px,
                (ruler.top() + 12.0)..=full.bottom(),
                Stroke::new(1.5, Color32::WHITE),
            );
            let top = ruler.top() + 3.0;
            painter.add(Shape::convex_polygon(
                vec![
                    pos2(px - 6.0, top),
                    pos2(px + 6.0, top),
                    pos2(px + 6.0, top + 10.0),
                    pos2(px, top + 16.0),
                    pos2(px - 6.0, top + 10.0),
                ],
                CYAN,
                Stroke::new(1.0, Color32::WHITE),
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

    /// Tools on the left (select, snap, add keyframe, delete), zoom on the right.
    fn timeline_toolbar(&mut self, ui: &mut Ui, start: f64, total: f64) {
        header(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            icon_button(ui, Icon::Pointer, "Select: click a clip, line or keyframe", true, true);
            ui.add(egui::Separator::default().vertical().spacing(10.0));
            if icon_button(ui, Icon::Magnet, "Snap dragged lyric clips to beats", true, self.snap_beats).clicked() {
                self.snap_beats = !self.snap_beats;
            }
            let param = self.sel_key.and_then(|(t, _)| self.project.keys.get(t)).map(|tr| tr.param).or(self.last_param);
            let can_add = param.is_some_and(|p| self.key_mark(p) != KeyMark::Here);
            let tip = match param {
                Some(p) if can_add => format!("Add a {} keyframe at the playhead", p.label()),
                Some(p) => format!("{} already has a keyframe at the playhead", p.label()),
                None => "Add a keyframe: first change a value in Effects, Camera or the Animation tab".into(),
            };
            if icon_button(ui, Icon::Diamond, &tip, can_add, false).clicked()
                && let Some(p) = param
            {
                self.toggle_key(p);
            }
            let photo = match self.sel_media {
                Some(MediaClip::Photo(i)) => Some(i),
                _ => None,
            };
            let can_delete = self.sel_key.is_some() || photo.is_some();
            if icon_button(ui, Icon::Trash, "Delete the selected keyframe or photo", can_delete, false).clicked() {
                if let Some((t, k)) = self.sel_key {
                    self.remove_key(t, k);
                } else if let Some(i) = photo {
                    self.remove_photo(i);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if icon_button(ui, Icon::Fit, "Fit the whole video", self.tl_view.is_some(), false).clicked() {
                    self.tl_view = None;
                }
                ui.add(egui::Separator::default().vertical().spacing(10.0));
                let (v0, len) = self.tl_view.unwrap_or((start, total));
                let max_z = (total / MIN_VIEW).max(1.0).ln();
                let zoom_in = icon_button(ui, Icon::Plus, "Zoom in (Ctrl + wheel)", len > MIN_VIEW + 1.0, false).clicked();
                let mut z = if max_z > 0.0 { ((total / len).ln() / max_z) as f32 } else { 0.0 };
                ui.spacing_mut().slider_width = 110.0;
                let slider = ui.add(egui::Slider::new(&mut z, 0.0..=1.0).show_value(false)).on_hover_text("Zoom");
                let zoom_out = icon_button(ui, Icon::Minus, "Zoom out", self.tl_view.is_some(), false).clicked();
                let next = if zoom_in || zoom_out {
                    Some((len * if zoom_in { 0.5 } else { 2.0 }).clamp(MIN_VIEW, total))
                } else if slider.changed() {
                    Some((total * (-(z as f64) * max_z).exp()).clamp(MIN_VIEW, total))
                } else {
                    None
                };
                if let Some(next) = next {
                    let anchor = self.now_t().clamp(v0, v0 + len);
                    self.tl_view = Some((anchor - (anchor - v0) * next / len, next));
                }
            });
        });
    }

    /// The left end of a track: an icon, the name, and a show / mute toggle where it applies.
    fn track_header(&mut self, ui: &mut Ui, p: &egui::Painter, head: Rect, body: Rect, row: RowKind, ri: usize) {
        p.rect_filled(head, 0.0, PANEL);
        p.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, BG));
        let track_param = match row {
            RowKind::Track(i) => self.project.keys.get(i).map(|tr| tr.param),
            _ => None,
        };
        let (icon, name, color) = match row {
            RowKind::Audio => (Icon::Music, "Audio".to_string(), AUDIO_WAVE),
            RowKind::Lyrics => (Icon::Lines, format!("Lyrics  \u{00b7}  {}", self.tl.cues.len()), LYRIC_TEXT),
            RowKind::Cards => (Icon::Cover, "Cards".to_string(), CARD_TEXT),
            RowKind::Photos => (Icon::Image, format!("Photos  \u{00b7}  {}", self.project.photos.len()), CARD_TEXT),
            RowKind::Layer(i) => (Icon::Sliders, self.project.layers[i].content.label().to_string(), CARD_TEXT),
            RowKind::Track(_) => (Icon::Diamond, track_param.map_or_else(String::new, |p| p.label().to_string()), YELLOW),
        };
        let indent = if matches!(row, RowKind::Track(_)) { 22.0 } else { 12.0 };
        let isz = if matches!(row, RowKind::Track(_)) { 12.0 } else { 15.0 };
        paint_icon(p, Rect::from_center_size(pos2(head.left() + indent + 7.0, head.center().y), Vec2::splat(isz)), icon, color);
        let picked = track_param.is_some() && track_param == self.last_param;
        let text_col = if picked { Color32::WHITE } else { SILVER };
        p.with_clip_rect(Rect::from_min_max(head.min, pos2(head.right() - 32.0, head.bottom()))).text(
            pos2(head.left() + indent + 22.0, head.center().y),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(12.0),
            text_col,
        );
        if let Some(param) = track_param {
            let resp = ui.interact(head.intersect(body), ui.scope_id().with(("tl_head", ri)), Sense::click());
            if resp.on_hover_text("Pick this value for the add-keyframe button").clicked() {
                self.last_param = Some(param);
            }
        }

        let photos_on = self.value_at(Param::PhotoStrength) > 0.0;
        let toggle = match row {
            RowKind::Audio => {
                Some((if self.mute_preview { Icon::Mute } else { Icon::Volume }, !self.mute_preview, "Play the song in the preview"))
            }
            RowKind::Cards => {
                let on = self.project.look.intro || self.project.look.outro;
                Some((if on { Icon::Eye } else { Icon::EyeOff }, on, "Show the intro and outro cards"))
            }
            RowKind::Photos if !self.project.photos.is_empty() => {
                Some((if photos_on { Icon::Eye } else { Icon::EyeOff }, photos_on, "Show the photos"))
            }
            RowKind::Layer(i) => {
                let on = self.project.layers[i].visible;
                Some((if on { Icon::Eye } else { Icon::EyeOff }, on, "Show the layer"))
            }
            _ => None,
        };
        let Some((icon, on, tip)) = toggle else { return };
        let tr = Rect::from_center_size(pos2(head.right() - 18.0, head.center().y), Vec2::splat(24.0));
        if !body.contains_rect(tr) {
            return;
        }
        let resp = ui.interact(tr, ui.scope_id().with(("tl_toggle", ri)), Sense::click());
        if resp.hovered() {
            p.rect_filled(tr, 5.0, FIELD);
        }
        paint_icon(p, tr.shrink(5.0), icon, if on { SILVER } else { MUTED });
        if !resp.on_hover_text(tip).clicked() {
            return;
        }
        match row {
            RowKind::Audio => {
                let was = self.playing;
                self.pause_playback();
                self.mute_preview = !self.mute_preview;
                if was {
                    self.play();
                }
            }
            RowKind::Cards => {
                let l = &mut self.project.look;
                l.intro = !on;
                l.outro = !on;
                self.discrete = true;
            }
            RowKind::Photos => {
                if on {
                    self.hidden_photos = Some(self.value_at(Param::PhotoStrength));
                    self.set_value(Param::PhotoStrength, 0.0);
                } else {
                    let level = self.hidden_photos.take().unwrap_or(0.35).max(0.05);
                    self.set_value(Param::PhotoStrength, level);
                }
                self.discrete = true;
            }
            RowKind::Layer(i) => {
                self.project.layers[i].visible = !on;
                self.discrete = true;
            }
            _ => {}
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
            && match (row, drag.clip) {
                (RowKind::Audio, MediaClip::Audio) | (RowKind::Photos, MediaClip::Photo(_)) => true,
                (RowKind::Layer(i), MediaClip::Layer(j)) => i == j,
                _ => false,
            }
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
                    MediaClip::Layer(i) => {
                        let layer = &mut self.project.layers[i];
                        let left = matches!(drag.trim, Trim::Left);
                        let clip = Self::dragged_interval(PhotoClip { start_s: layer.start_s, end_s: layer.end_s }, drag);
                        if left {
                            // a left trim cuts the layer; its keys stay put in video time
                            layer.set_start(clip.start_s);
                        } else {
                            layer.start_s = clip.start_s;
                        }
                        layer.end_s = clip.end_s;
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
        Self::dragged_interval(self.project.photo_clip(&self.tl, i), d)
    }

    fn dragged_interval(mut c: PhotoClip, d: MediaDrag) -> PhotoClip {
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

    fn draw_layer(&self, p: &egui::Painter, lane: Rect, map: &Map, pointer: Option<Pos2>, i: usize) -> Option<(MediaClip, Trim)> {
        let layer = self.project.layers.get(i)?;
        let target = MediaClip::Layer(i);
        let mut clip = PhotoClip { start_s: layer.start_s, end_s: layer.end_s };
        if let Some(drag) = self.media_drag.filter(|d| d.clip == target) {
            clip = Self::dragged_interval(clip, drag);
        }
        let r = clip_rect(lane, map, self.project.video_start(&self.tl), clip.start_s, clip.end_s);
        if !r.intersects(lane) {
            return None;
        }
        p.rect_filled(r, 5.0, if layer.visible { CARD_FILL } else { PHOTO_FILL });
        if self.sel_layer == Some(i) {
            p.rect_stroke(r, 5.0, Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
            paint_trim_handles(p, r, CYAN);
        }
        p.with_clip_rect(r.intersect(lane).shrink(2.0)).text(
            pos2(r.left().max(lane.left()) + 9.0, r.center().y),
            Align2::LEFT_CENTER,
            layer.label(),
            FontId::proportional(11.0),
            CARD_TEXT,
        );
        // the layer's keyframes (any value), riding on the clip
        let origin = self.project.video_start(&self.tl);
        let kp = p.with_clip_rect(r.intersect(lane));
        for k in layer.keys.iter().flat_map(|tr| &tr.keys) {
            let c = pos2(map.x(origin + (clip.start_s + k.t) * 1000.0), r.bottom() - 6.0);
            kp.add(Shape::convex_polygon(diamond_pts(c, 4.0), YELLOW, Stroke::new(1.0, INK)));
        }
        pointer.filter(|pos| r.contains(*pos)).map(|pos| (target, trim_hit(r, pos)))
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
        let alpha = if self.mute_preview { 0.5 } else { 1.0 };
        p.rect_filled(rect, 5.0, AUDIO_FILL.gamma_multiply(alpha));
        let wave = p.with_clip_rect(rect.intersect(lane).shrink(1.0));
        let col = AUDIO_WAVE.gamma_multiply(0.85 * alpha);
        let name = self.project.song.as_ref().and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        wave.text(
            pos2(rect.left().max(lane.left()) + 7.0, rect.top() + 8.0),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(10.5),
            AUDIO_WAVE.gamma_multiply(alpha),
        );
        let mid = mid + 5.0;
        let mut x = lane.left().max(rect.left());
        let to_source = |x| clip.in_s + (map.t(x) - origin) / 1000.0 - clip.start_s;
        while x < lane.right().min(rect.right()) {
            let a = to_source(x).max(clip.in_s) / export::PEAK_S;
            let b = to_source(x + 2.0).min(clip.out_s) / export::PEAK_S;
            let i = (a as usize).min(s.peaks.len());
            let j = (b.ceil() as usize).min(s.peaks.len());
            if i < j {
                let peak = s.peaks[i..j].iter().copied().fold(0.0, f32::max);
                let h = (peak * (lane.height() * 0.5 - 12.0)).max(0.5);
                wave.vline(x, (mid - h)..=(mid + h), Stroke::new(1.0, col));
            }
            x += 2.0;
        }
        // detected beats (without the hidden ones) as short yellow ticks, hand-placed marks as tall cyan ones
        let a = &self.project.audio;
        let detected = a.merge_beats(&s.onsets);
        let manual = |b: f64| a.beats_manual.iter().any(|&m| (m - b).abs() < 1e-6);
        for b in detected {
            if !(clip.in_s..clip.out_s).contains(&b) {
                continue;
            }
            let x = map.x(origin + (clip.start_s + b - clip.in_s) * 1000.0);
            if !lane.x_range().contains(x) {
                continue;
            }
            if manual(b) {
                wave.vline(x, (rect.top() + 14.0)..=(rect.bottom() - 2.0), Stroke::new(1.5, CYAN.gamma_multiply(alpha)));
                wave.add(egui::Shape::convex_polygon(
                    vec![pos2(x - 3.5, rect.bottom() - 2.0), pos2(x + 3.5, rect.bottom() - 2.0), pos2(x, rect.bottom() - 7.0)],
                    CYAN.gamma_multiply(alpha),
                    Stroke::NONE,
                ));
            } else {
                wave.vline(x, (rect.bottom() - 7.0)..=(rect.bottom() - 2.0), Stroke::new(1.0, YELLOW.gamma_multiply(0.75 * alpha)));
            }
        }
        if selected {
            p.rect_stroke(rect, 5.0, Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
            paint_trim_handles(p, rect, CYAN);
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
            p.rect_filled(r, CornerRadius::same(5), if active || selected { LYRIC_ACTIVE } else { LYRIC_FILL });
            if selected {
                p.rect_stroke(r, CornerRadius::same(5), Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
            }
            let mut tx = r.left().max(lane.left()) + 7.0;
            if let Some(fx) = fx {
                let c = fx.color.map_or(YELLOW, |c| Color32::from_rgb(c[0], c[1], c[2]));
                p.circle_filled(pos2(tx + 2.5, r.center().y), 3.0, c);
                tx += 9.0;
            }
            let ln = &tl.lines[i];
            let text: String = tl.text[ln.start..ln.start + ln.len].iter().collect::<String>().trim().to_string();
            p.with_clip_rect(r.shrink(2.0).intersect(lane)).text(
                pos2(tx, r.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::monospace(11.5),
                if selected { Color32::WHITE } else { LYRIC_TEXT },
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
            p.text(badge.center(), Align2::CENTER_CENTER, label, FontId::monospace(11.0), INK);
        }
        hit
    }

    fn draw_photos(
        &self,
        p: &egui::Painter,
        lane: Rect,
        map: &Map,
        pointer: Option<Pos2>,
        thumbs: &[Option<(egui::TextureId, [usize; 2])>],
    ) -> Option<(MediaClip, Trim)> {
        let origin = self.project.video_start(&self.tl);
        let alpha = if self.value_at(Param::PhotoStrength) > 0.0 { 1.0 } else { 0.4 };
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
            p.rect_filled(r, 5.0, PHOTO_FILL);
            // a film strip of the photo across the clip
            if let Some(Some((id, size))) = thumbs.get(i) {
                let strip = p.with_clip_rect(r.shrink(1.0).intersect(lane));
                let tw = (r.height() * (size[0] as f32 / size[1].max(1) as f32).clamp(0.6, 1.8)).max(8.0);
                let mut x = r.left() + 1.0;
                while x < r.right().min(lane.right()) {
                    if x + tw > lane.left() {
                        let cell = Rect::from_min_size(pos2(x, r.top() + 1.0), vec2(tw, r.height() - 2.0));
                        strip.image(*id, cell, cover_uv(*size, cell.width() / cell.height()), Color32::WHITE.gamma_multiply(alpha));
                    }
                    x += tw + 1.0;
                }
            }
            if selected {
                p.rect_stroke(r, 5.0, Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
                paint_trim_handles(p, r, CYAN);
            } else {
                p.rect_stroke(r, 5.0, Stroke::new(1.0, Color32::from_black_alpha(160)), egui::StrokeKind::Inside);
            }
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let lp = p.with_clip_rect(r.shrink(2.0).intersect(lane));
            let g = lp.layout_no_wrap(name, FontId::proportional(10.5), SILVER);
            let tag = Rect::from_min_size(pos2(r.left().max(lane.left()) + 4.0, r.top() + 4.0), g.size() + vec2(8.0, 2.0));
            lp.rect_filled(tag, 3.0, Color32::from_black_alpha(170));
            lp.galley(tag.min + vec2(4.0, 1.0), g, SILVER);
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
                p.rect_filled(r, 5.0, CARD_FILL);
                p.with_clip_rect(r.shrink(1.0).intersect(lane)).text(
                    pos2(r.left().max(lane.left()) + 7.0, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(11.0),
                    CARD_TEXT,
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
            p.line(pts, Stroke::new(2.0, YELLOW.gamma_multiply(0.3)));
        }
        for (ki, k) in keys.iter().enumerate() {
            let x = map.x(k.t);
            if x < lane.left() - 8.0 || x > lane.right() + 8.0 {
                continue;
            }
            let sel = self.sel_key == Some((ti, ki));
            let fill = if sel { YELLOW } else { YELLOW.gamma_multiply(0.8) };
            p.add(key_shape(pos2(x, mid), k.ease, fill, Stroke::new(1.5, if sel { Color32::WHITE } else { fill })));
            if sel {
                p.circle_stroke(pos2(x, mid), 8.5, Stroke::new(1.5, CYAN));
            }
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
