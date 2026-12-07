//! Direct manipulation of layers on the player: the selected layer's rotated box with corner (scale) and
//! rotation handles; drag inside to move, click a layer to select it. Shift snaps the rotation to 15Â° and
//! the position to the centre lines.

use crate::State;
use crate::theme::CYAN;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Response, Shape, Stroke, Ui, pos2, vec2};
use lyricom::overlay::LayerParam;
use lyricom::render::{H, LayerBox, W, layer_box};

/// Screen pixels within which a handle catches the pointer.
const HANDLE_HIT: f32 = 10.0;
/// Distance of the rotation handle above the box, in screen pixels.
const ROTATE_GAP: f32 = 26.0;
/// How close (fraction of the frame) a Shift-drag snaps to a centre line.
const SNAP: f32 = 0.03;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Move,
    Scale,
    Rotate,
}

/// A drag on the player that edits a layer; the values are those at the playhead when it started.
#[derive(Clone, Copy)]
pub(crate) struct LayerDrag {
    index: usize,
    mode: Mode,
    /// Where the drag started, in output pixels.
    from: (f32, f32),
    center: (f32, f32),
    x: f32,
    y: f32,
    size: f32,
    rotation: f32,
}

/// Maps between the player image on screen and output pixels (1080 x 1920).
struct Frame(Rect);

impl Frame {
    fn to_screen(&self, (x, y): (f32, f32)) -> Pos2 {
        pos2(self.0.left() + x / W * self.0.width(), self.0.top() + y / H * self.0.height())
    }

    fn to_video(&self, p: Pos2) -> (f32, f32) {
        ((p.x - self.0.left()) / self.0.width() * W, (p.y - self.0.top()) / self.0.height() * H)
    }
}

/// The rotation handle's screen position above the top edge of `b`.
fn rotate_handle(f: &Frame, b: &LayerBox) -> Pos2 {
    let [tl, tr, ..] = b.corners();
    let top = f.to_screen(((tl.0 + tr.0) * 0.5, (tl.1 + tr.1) * 0.5));
    let (s, c) = b.rotation.to_radians().sin_cos();
    // "up" in the box's own frame
    top + vec2(s, -c) * ROTATE_GAP
}

impl State {
    /// Box of layer `i` at the playhead, in output pixels.
    pub(crate) fn layer_box_now(&self, i: usize) -> Option<LayerBox> {
        let font = self.font.as_ref()?;
        let second = (self.now_t() - self.project.video_start(&self.tl)) / 1000.0;
        layer_box(font, &self.media, self.project.layers.get(i)?, second)
    }

    /// The front-most layer under output point `at`.
    pub(crate) fn layer_at(&self, at: (f32, f32)) -> Option<usize> {
        (0..self.project.layers.len()).rev().find(|&i| self.layer_box_now(i).is_some_and(|b| b.contains(at.0, at.1)))
    }

    /// Draws the selection on the player image `img` and handles pointer input from `resp` (which must sense
    /// clicks and drags over `img`). Returns true when it used the click or drag, so the player should not
    /// also toggle playback.
    pub(crate) fn layer_gizmo(&mut self, ui: &Ui, img: Rect, resp: &Response) -> bool {
        let f = Frame(img);
        let shift = ui.input(|i| i.modifiers.shift);
        let selected = self.sel_layer.filter(|&i| i < self.project.layers.len());
        let sel_box = selected.and_then(|i| self.layer_box_now(i).map(|b| (i, b)));
        let mut used = false;

        // what the pointer would grab: (layer, mode)
        let grab = |st: &State, at: Pos2| -> Option<(usize, Mode)> {
            if let Some((i, b)) = sel_box {
                if rotate_handle(&f, &b).distance(at) <= HANDLE_HIT {
                    return Some((i, Mode::Rotate));
                }
                if b.corners().iter().any(|&c| f.to_screen(c).distance(at) <= HANDLE_HIT) {
                    return Some((i, Mode::Scale));
                }
                let v = f.to_video(at);
                if b.contains(v.0, v.1) {
                    return Some((i, Mode::Move));
                }
            }
            st.layer_at(f.to_video(at)).map(|i| (i, Mode::Move))
        };

        if let Some(hover) = resp.hover_pos()
            && self.layer_drag.is_none()
            && let Some((_, mode)) = grab(self, hover)
        {
            ui.ctx().set_cursor_icon(match mode {
                Mode::Move => CursorIcon::Move,
                Mode::Scale => CursorIcon::ResizeNwSe,
                Mode::Rotate => CursorIcon::Alias,
            });
        }

        if resp.drag_started()
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
            && let Some((index, mode)) = grab(self, press)
            && let Some(b) = self.layer_box_now(index)
        {
            self.pause_playback();
            self.sel_layer = Some(index);
            self.sel_key = None;
            self.sel_line = None;
            self.sel_media = None;
            let local = self.layer_local_now(index);
            let layer = &self.project.layers[index];
            let v = |p| layer.value_at(p, local);
            self.layer_drag = Some(LayerDrag {
                index,
                mode,
                from: f.to_video(press),
                center: (b.cx, b.cy),
                x: v(LayerParam::X),
                y: v(LayerParam::Y),
                size: v(LayerParam::Size),
                rotation: v(LayerParam::Rotation),
            });
        }

        if let Some(d) = self.layer_drag {
            used = true;
            if let Some(at) = resp.interact_pointer_pos() {
                let (x, y) = f.to_video(at);
                match d.mode {
                    Mode::Move => {
                        let snap = |v: f32| if shift && (v - 0.5).abs() < SNAP { 0.5 } else { v };
                        let nx = snap((d.x + (x - d.from.0) / W).clamp(0.0, 1.0));
                        let ny = snap((d.y + (y - d.from.1) / H).clamp(0.0, 1.0));
                        self.set_layer_value(d.index, LayerParam::X, nx);
                        self.set_layer_value(d.index, LayerParam::Y, ny);
                    }
                    Mode::Scale => {
                        let dist = |(px, py): (f32, f32)| (px - d.center.0).hypot(py - d.center.1);
                        let k = dist((x, y)) / dist(d.from).max(1.0);
                        self.set_layer_value(d.index, LayerParam::Size, d.size * k);
                    }
                    Mode::Rotate => {
                        let angle = |(px, py): (f32, f32)| (py - d.center.1).atan2(px - d.center.0).to_degrees();
                        let mut turn = angle((x, y)) - angle(d.from);
                        turn -= 360.0 * (turn / 360.0).round();
                        let mut r = d.rotation + turn;
                        if shift {
                            r = (r / 15.0).round() * 15.0;
                        }
                        self.set_layer_value(d.index, LayerParam::Rotation, r);
                    }
                }
            }
            if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.layer_drag = None;
                self.discrete = true;
            }
        } else if resp.clicked()
            && !resp.double_clicked()
            && let Some(at) = resp.interact_pointer_pos()
        {
            match self.layer_at(f.to_video(at)) {
                Some(i) => {
                    self.sel_layer = Some(i);
                    self.sel_key = None;
                    self.sel_line = None;
                    self.sel_media = None;
                    used = true;
                }
                None if selected.is_some() => {
                    self.sel_layer = None;
                    used = true;
                }
                None => {}
            }
        }

        // the selection, drawn from the current values so it follows a drag at once
        let Some(b) = selected.and_then(|i| self.layer_box_now(i)) else { return used };
        let p = ui.painter().with_clip_rect(img.expand(ROTATE_GAP + 12.0));
        let corners: Vec<Pos2> = b.corners().iter().map(|&c| f.to_screen(c)).collect();
        p.add(Shape::closed_line(corners.clone(), Stroke::new(1.5, CYAN)));
        let knob = rotate_handle(&f, &b);
        let top = corners[0].lerp(corners[1], 0.5);
        p.line_segment([top, knob], Stroke::new(1.2, CYAN));
        p.circle(knob, 5.5, Color32::WHITE, Stroke::new(1.5, CYAN));
        for c in corners {
            p.rect(Rect::from_center_size(c, vec2(9.0, 9.0)), 1.5, Color32::WHITE, Stroke::new(1.5, CYAN), egui::StrokeKind::Middle);
        }
        used
    }
}
