//! The phone's Layers sheet (add, pick, arrange and edit layers with ruler sliders and chips) and the
//! layers on the preview: tap one to select it, drag to move, pinch to resize, twist two fingers to rotate.

use super::widgets::*;
use super::{Mobile, Sheet};
use crate::State;
use crate::ease_graph::ease_graph;
use crate::layers::TRANSFORM;
use crate::theme::KeyMark;
use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use lyricom::overlay::{Content, LayerParam, MAX_LAYERS, Motion};
use lyricom::project::{Ease, MAX_OFFSET_S};
use lyricom::render::{H, LayerBox, W};

const SWATCHES: [[u8; 3]; 8] =
    [[255, 255, 255], [245, 197, 66], [34, 211, 238], [255, 92, 92], [139, 108, 224], [72, 216, 150], [255, 140, 200], [20, 20, 22]];

/// Extra reach around the selected layer's box for a finger, in screen points.
const SLOP: f32 = 14.0;

fn motion_chips(ui: &mut Ui, title: &str, motion: &mut Motion) -> bool {
    caption(ui, title);
    let labels: Vec<&str> = Motion::ALL.iter().map(|m| m.label()).collect();
    match chips(ui, &labels, Motion::ALL.iter().position(|m| *m == *motion)) {
        Some(k) if Motion::ALL[k] != *motion => {
            *motion = Motion::ALL[k];
            true
        }
        _ => false,
    }
}

impl Mobile {
    /// Selects layer `i` and nothing else.
    fn pick_layer(&mut self, i: usize) {
        self.st.sel_layer = Some(i);
        self.st.sel_key = None;
        self.st.key_drag = None;
        self.st.sel_line = None;
        self.st.sel_media = None;
        self.sel_cards = false;
        self.ease_view = false;
    }

    pub(super) fn layers_sheet(&mut self, ui: &mut Ui) {
        let room = self.st.project.layers.len() < MAX_LAYERS;
        caption(ui, "Add at the playhead");
        let mut add = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let items = [
                (Some(Icon::Text), "Text", Content::Text("Your text".into())),
                (None, "Rectangle", Content::Rectangle),
                (None, "Ellipse", Content::Ellipse),
                (None, "Star", Content::Star),
                (None, "Heart", Content::Heart),
            ];
            for (icon, label, content) in items {
                if pill(ui, icon, label, Tone::Secondary, room).clicked() {
                    add = Some(content);
                }
            }
            if pill(ui, Some(Icon::Image), "Photo", Tone::Secondary, room && !self.st.project.photos.is_empty()).clicked() {
                add = Some(Content::Photo(0));
            }
            if pill(ui, Some(Icon::Plus), "Import photo", Tone::Secondary, self.st.picking.is_none()).clicked() {
                self.st.add_photos();
            }
        });
        if let Some(content) = add {
            let label = content.label();
            self.st.add_layer(content);
            self.pick_layer(self.st.project.layers.len() - 1);
            self.st.status = format!("{label} layer added at {}", self.clock());
        }
        let count = self.st.project.layers.len();
        if count == 0 {
            note(ui, "Add text, a shape, a sticker or a photo. It starts at the playhead and shows for 3 s.");
            return;
        }

        ui.add_space(6.0);
        caption(ui, "Layers, front first");
        let labels: Vec<String> = (0..count)
            .rev()
            .map(|i| {
                let l = &self.st.project.layers[i];
                let name: String = l.label().chars().take(18).collect();
                if l.visible { name } else { format!("{name} (hidden)") }
            })
            .collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let sel = self.st.sel_layer.filter(|&i| i < count);
        if let Some(k) = chips(ui, &refs, sel.map(|i| count - 1 - i)) {
            self.pick_layer(count - 1 - k);
        }
        let Some(i) = self.st.sel_layer.filter(|&i| i < count) else {
            note(ui, "Pick a layer above, or tap one on the preview.");
            return;
        };
        ui.add_space(4.0);
        match button_row(
            ui,
            &[
                (None, "Forward", Tone::Secondary, i + 1 < count),
                (None, "Backward", Tone::Secondary, i > 0),
                (Some(Icon::Trash), "Delete", Tone::Danger, true),
            ],
        ) {
            Some(0) => self.st.swap_layer(i, i + 1),
            Some(1) => self.st.swap_layer(i, i - 1),
            Some(2) => {
                self.st.delete_layer(i);
                self.st.status = "Layer deleted".into();
                return;
            }
            _ => {}
        }
        let Some(i) = self.st.sel_layer.filter(|&i| i < count) else { return };

        let (span_start, span_end) = self.st.span();
        let origin = self.st.project.video_start(&self.st.tl);
        let photos: Vec<String> = (0..self.st.project.photos.len()).map(|k| format!("Photo {}", k + 1)).collect();
        let layer = &mut self.st.project.layers[i];
        let before = layer.clone();
        let mut discrete = switch_row(ui, "Visible", &mut layer.visible);
        let mut go_start = false;
        group(ui, "Content", |ui| {
            match &mut layer.content {
                Content::Text(text) => {
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .id_salt(("m_layer_text", i))
                            .hint_text(egui::RichText::new("Layer text").color(FAINT))
                            .char_limit(1000)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::same(12)),
                    );
                }
                Content::Photo(photo) => {
                    let refs: Vec<&str> = photos.iter().map(String::as_str).collect();
                    if let Some(k) = chips(ui, &refs, Some(*photo)) {
                        *photo = k;
                        discrete = true;
                    }
                }
                _ => {}
            }
            if !matches!(layer.content, Content::Photo(_)) {
                ui.add_space(4.0);
                caption(ui, "Colour");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for c in SWATCHES {
                        let (r, resp) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
                        ui.painter().circle(r.center(), 15.0, Color32::from_rgb(c[0], c[1], c[2]), Stroke::new(1.0, LINE));
                        if layer.color == c {
                            ui.painter().circle_stroke(r.center(), 19.0, Stroke::new(2.5, TEXT));
                        }
                        if resp.clicked() {
                            layer.color = c;
                            discrete = true;
                        }
                    }
                    // any other colour
                    ui.color_edit_button_srgb(&mut layer.color);
                });
            }
        });
        group(ui, "Timing", |ui| {
            let span_s = ((span_end - span_start) / 1000.0).max(layer.end_s + 1.0).min(MAX_OFFSET_S) as f32;
            let (mut a, mut b) = (layer.start_s as f32, layer.end_s as f32);
            if ruler(ui, "Start", &mut a, (0.0, (layer.end_s - 0.05).max(0.0) as f32), &secs, None).changed {
                layer.set_start(f64::from(a).clamp(0.0, (layer.end_s - 0.05).max(0.0)));
            }
            if ruler(ui, "End", &mut b, ((layer.start_s + 0.05) as f32, span_s), &secs, None).changed {
                layer.end_s = f64::from(b).clamp(layer.start_s + 0.05, MAX_OFFSET_S);
            }
            go_start = big_button(ui, Some(Icon::Clock), "Go to layer start", Tone::Secondary, true).clicked();
        });
        let start_s = layer.start_s;
        if *layer != before {
            self.st.preview.dirty = true;
        }
        if go_start {
            self.st.seek(origin + start_s * 1000.0);
        }

        group(ui, "Transform", |ui| {
            for p in TRANSFORM {
                let mut v = self.st.project.layers[i].value_at(p, self.st.layer_local_now(i));
                let deg = |v: f32| format!("{v:.0}\u{00b0}");
                let fmt: &dyn Fn(f32) -> String = if p == LayerParam::Rotation { &deg } else { &f2 };
                let out = ruler(ui, p.label(), &mut v, p.range(), fmt, Some(self.st.layer_key_mark(i, p)));
                if out.changed {
                    self.st.set_layer_value(i, p, v);
                }
                if out.key {
                    self.st.toggle_layer_key(i, p);
                    let added = self.st.layer_key_mark(i, p) == KeyMark::Here;
                    self.st.status = format!("{} key {} at {}", p.label(), if added { "added" } else { "removed" }, self.clock());
                }
            }
            note(
                ui,
                "Tap \u{25c6} to key a value at the playhead; once a value has keys, changing it adds one there. \
                 On the preview: drag to move, pinch to resize, twist two fingers to rotate.",
            );
        });

        let layer = &mut self.st.project.layers[i];
        let before = layer.clone();
        group(ui, "Animation", |ui| {
            discrete |= motion_chips(ui, "In", &mut layer.enter);
            discrete |= motion_chips(ui, "Out", &mut layer.exit);
            discrete |= motion_chips(ui, "Loop", &mut layer.repeat);
            ui.add_space(4.0);
            let (lo, hi) = lyricom::overlay::Layer::TRANSITION_RANGE;
            let mut t = layer.transition_s as f32;
            if ruler(ui, "Transition time", &mut t, (lo as f32, hi as f32), &secs, None).changed {
                layer.transition_s = f64::from(t).clamp(lo, hi);
            }
            caption(ui, "Easing");
            let mut labels: Vec<&str> = Ease::ALL.iter().map(|e| e.label()).collect();
            labels.push("Custom");
            let custom = matches!(layer.ease, Ease::Custom(..));
            let on = if custom { Some(Ease::ALL.len()) } else { Ease::ALL.iter().position(|e| *e == layer.ease) };
            match chips(ui, &labels, on) {
                Some(k) if k < Ease::ALL.len() => {
                    layer.ease = Ease::ALL[k];
                    discrete = true;
                }
                Some(_) if !custom => {
                    layer.ease = Ease::custom(layer.ease.handles());
                    discrete = true;
                }
                _ => {}
            }
            ui.add_space(4.0);
            ease_graph(ui, "m_layer_ease", &mut layer.ease, TOUCH);
            let [x1, y1, x2, y2] = layer.ease.handles();
            note(ui, &format!("Drag the yellow handles to shape your own curve  \u{00b7}  {x1:.2}, {y1:.2}, {x2:.2}, {y2:.2}"));
        });
        if *layer != before {
            self.st.preview.dirty = true;
        }
        self.st.discrete |= discrete;
    }

    /// Layers on the preview image `img`: `resp` must sense clicks and drags over it. A tap selects the
    /// front-most layer (and opens the Layers sheet) or clears the selection; one finger moves the layer,
    /// two fingers pinch its size and twist its rotation. Returns true when it used the input, so the
    /// preview does not also toggle playback.
    pub(super) fn preview_layers(&mut self, ui: &Ui, img: Rect, resp: &Response) -> bool {
        let to_video = |p: Pos2| ((p.x - img.left()) / img.width() * W, (p.y - img.top()) / img.height() * H);
        let to_screen = |(x, y): (f32, f32)| pos2(img.left() + x / W * img.width(), img.top() + y / H * img.height());
        let count = self.st.project.layers.len();
        let selected = self.st.sel_layer.filter(|&i| i < count);
        // the selected layer (with some room for a fingertip) first, then the front-most under the finger
        let grab = |st: &State, at: Pos2| -> Option<usize> {
            let v = to_video(at);
            if let Some(i) = selected
                && let Some(b) = st.layer_box_now(i)
            {
                let slop = SLOP / img.width() * W;
                if (LayerBox { w: b.w + 2.0 * slop, h: b.h + 2.0 * slop, ..b }).contains(v.0, v.1) {
                    return Some(i);
                }
            }
            st.layer_at(v)
        };
        let multi = ui.input(|i| i.multi_touch());
        let mut used = false;
        let mut started = false;

        if self.layer_touch.is_none()
            && (resp.drag_started() || (multi.is_some() && resp.is_pointer_button_down_on()))
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
            // two fingers anywhere on the preview work on the selected layer
            && let Some(i) = grab(&self.st, press).or(selected.filter(|_| multi.is_some()))
        {
            self.st.pause_playback();
            self.pick_layer(i);
            self.layer_touch = Some(i);
            started = true;
        }

        if let Some(i) = self.layer_touch.filter(|&i| i < count) {
            used = true;
            let now = |st: &State, p: LayerParam| st.project.layers[i].value_at(p, st.layer_local_now(i));
            let mut shift = Vec2::ZERO;
            if let Some(m) = multi {
                if m.zoom_delta.is_finite() && m.zoom_delta > 0.0 && m.zoom_delta != 1.0 {
                    let size = now(&self.st, LayerParam::Size) * m.zoom_delta;
                    self.st.set_layer_value(i, LayerParam::Size, size);
                }
                if m.rotation_delta.is_finite() && m.rotation_delta != 0.0 {
                    let turn = now(&self.st, LayerParam::Rotation) + m.rotation_delta.to_degrees();
                    self.st.set_layer_value(i, LayerParam::Rotation, turn);
                }
                shift = m.translation_delta;
            } else if started {
                // the finger already travelled a little before the drag was recognised
                let press = ui.input(|i| i.pointer.press_origin());
                if let (Some(a), Some(b)) = (press, resp.interact_pointer_pos()) {
                    shift = b - a;
                }
            } else if resp.dragged() {
                shift = resp.drag_delta();
            }
            if shift != Vec2::ZERO && shift.x.is_finite() && shift.y.is_finite() {
                let x = now(&self.st, LayerParam::X) + shift.x / img.width();
                let y = now(&self.st, LayerParam::Y) + shift.y / img.height();
                self.st.set_layer_value(i, LayerParam::X, x);
                self.st.set_layer_value(i, LayerParam::Y, y);
            }
            if !ui.input(|i| i.pointer.any_down() || i.any_touches()) {
                self.layer_touch = None;
                self.st.discrete = true;
            }
        } else if self.layer_touch.is_some() {
            self.layer_touch = None;
        } else if resp.clicked()
            && let Some(at) = resp.interact_pointer_pos()
        {
            match grab(&self.st, at) {
                Some(i) => {
                    self.pick_layer(i);
                    self.sheet = Some(Sheet::Layers);
                    used = true;
                }
                None if selected.is_some() => {
                    self.st.sel_layer = None;
                    used = true;
                }
                None => {}
            }
        }

        // the selection, drawn from the current values so it follows the fingers
        if let Some(b) = self.st.sel_layer.filter(|&i| i < count).and_then(|i| self.st.layer_box_now(i)) {
            let p = ui.painter().with_clip_rect(img.expand(8.0));
            let corners: Vec<Pos2> = b.corners().iter().map(|&c| to_screen(c)).collect();
            p.add(Shape::closed_line(corners.clone(), Stroke::new(2.0, CYAN)));
            for c in corners {
                p.circle(c, 5.0, Color32::WHITE, Stroke::new(1.5, CYAN));
            }
        }
        used
    }
}
