//! Layer controls shared by the desktop library / inspector and the Android editor.

use crate::State;
use crate::ease_graph::ease_editor;
#[cfg(feature = "desktop")]
use crate::theme::hint;
use crate::theme::{KeyMark, SILVER_DIM, caption, key_button, primary, section};
use eframe::egui::{self, Align, DragValue, Layout, RichText, Ui};
use lyricom::overlay::{Content, Layer, LayerParam, MAX_LAYERS, Motion};
use lyricom::project::MAX_OFFSET_S;

fn motion_picker(ui: &mut Ui, title: &str, motion: &mut Motion) {
    egui::ComboBox::from_id_salt(title).selected_text(format!("{title} · {}", motion.label())).width(ui.available_width()).show_ui(
        ui,
        |ui| {
            for option in Motion::ALL {
                ui.selectable_value(motion, option, option.label());
            }
        },
    );
}

/// The transform rows in the order they are shown.
pub(crate) const TRANSFORM: [LayerParam; 5] = [LayerParam::X, LayerParam::Y, LayerParam::Size, LayerParam::Rotation, LayerParam::Opacity];

impl State {
    /// Layer-local seconds (what layer key times count) at the playhead, for layer `i`.
    pub(crate) fn layer_local_now(&self, i: usize) -> f64 {
        let origin = self.project.video_start(&self.tl);
        self.project.layers.get(i).map_or(0.0, |l| l.local((self.now_t() - origin) / 1000.0))
    }

    /// Sets a layer value from a control or the preview: a key at the playhead when the value is animated
    /// (pausing playback, so one edit lands in one key), else the base value.
    pub(crate) fn set_layer_value(&mut self, i: usize, p: LayerParam, v: f32) {
        if i >= self.project.layers.len() {
            return;
        }
        if self.playing && self.project.layers[i].animated(p) {
            self.pause_playback();
        }
        let local = self.layer_local_now(i);
        self.project.layers[i].set_value(p, local, v);
        self.preview.dirty = true;
    }

    /// The diamond next to a layer value: adds a key at the playhead or removes the one there.
    pub(crate) fn toggle_layer_key(&mut self, i: usize, p: LayerParam) {
        let local = self.layer_local_now(i);
        if let Some(layer) = self.project.layers.get_mut(i) {
            layer.toggle_key(p, local);
            self.discrete = true;
        }
    }

    /// Keyframe state of a layer value at the playhead.
    pub(crate) fn layer_key_mark(&self, i: usize, p: LayerParam) -> KeyMark {
        let local = self.layer_local_now(i);
        match self.project.layers.get(i).map(|l| l.key_mark(p, local)) {
            Some((_, true)) => KeyMark::Here,
            Some((true, false)) => KeyMark::Elsewhere,
            _ => KeyMark::None,
        }
    }

    /// The "Add layer" menu; a new layer starts at the playhead and is selected.
    #[cfg(feature = "desktop")]
    fn add_layer_menu(&mut self, ui: &mut Ui) {
        let mut add = None;
        ui.add_enabled_ui(self.project.layers.len() < MAX_LAYERS, |ui| {
            ui.menu_button("Add layer", |ui| {
                for content in [Content::Text("Your text".into()), Content::Rectangle, Content::Ellipse, Content::Star, Content::Heart] {
                    if ui.button(content.label()).clicked() {
                        add = Some(content);
                        ui.close();
                    }
                }
                if ui.add_enabled(!self.project.photos.is_empty(), egui::Button::new("Photo")).clicked() {
                    add = Some(Content::Photo(0));
                    ui.close();
                }
                if ui.add_enabled(self.picking.is_none(), egui::Button::new("Import photo asset…")).clicked() {
                    self.add_photos();
                    ui.close();
                }
            });
        });
        if let Some(content) = add {
            self.add_layer(content);
        }
    }

    /// Adds a layer starting at the playhead (3 s long) and selects it.
    pub(crate) fn add_layer(&mut self, content: Content) {
        if self.project.layers.len() >= MAX_LAYERS {
            return;
        }
        // layer times are video seconds, counted from the same origin the renderer uses
        let origin = self.project.video_start(&self.tl);
        let start_s = ((self.now_t() - origin) / 1000.0).clamp(0.0, MAX_OFFSET_S - 0.05);
        self.project.layers.push(Layer { content, start_s, end_s: (start_s + 3.0).min(MAX_OFFSET_S), ..Layer::default() });
        self.sel_layer = Some(self.project.layers.len() - 1);
        self.discrete = true;
    }

    /// Removes layer `index` and drops the layer selection.
    pub(crate) fn delete_layer(&mut self, index: usize) {
        if index >= self.project.layers.len() {
            return;
        }
        self.project.layers.remove(index);
        self.sel_layer = None;
        self.layer_drag = None;
        self.discrete = true;
    }

    /// Swaps layer `index` with layer `to` (one step forward or back) and keeps it selected.
    pub(crate) fn swap_layer(&mut self, index: usize, to: usize) {
        if index == to || index.max(to) >= self.project.layers.len() {
            return;
        }
        self.project.layers.swap(index, to);
        self.sel_layer = Some(to);
        self.discrete = true;
    }

    /// Forward / Backward / Delete for layer `index`. Returns its index afterwards, None when deleted.
    #[cfg(feature = "desktop")]
    fn arrange_layer(&mut self, ui: &mut Ui, index: usize) -> Option<usize> {
        let count = self.project.layers.len();
        let mut order = index;
        let mut delete = false;
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(index + 1 < count, egui::Button::new("Forward")).clicked() {
                order += 1;
            }
            if ui.add_enabled(index > 0, egui::Button::new("Backward")).clicked() {
                order -= 1;
            }
            delete = ui.button("Delete").clicked();
        });
        if delete {
            self.delete_layer(index);
            return None;
        }
        self.swap_layer(index, order);
        Some(order)
    }

    /// The desktop library's Layers tab: add layers and pick one; its properties show in the inspector.
    #[cfg(feature = "desktop")]
    pub(crate) fn panel_layer_list(&mut self, ui: &mut Ui) {
        self.add_layer_menu(ui);
        if self.project.layers.is_empty() {
            hint(ui, "Add text, a photo, a shape, or a sticker at the playhead.");
            return;
        }
        ui.add_space(4.0);
        for i in (0..self.project.layers.len()).rev() {
            let layer = &self.project.layers[i];
            let mut text = RichText::new(layer.label().chars().take(40).collect::<String>());
            if !layer.visible {
                text = text.color(SILVER_DIM).italics();
            }
            let on = self.sel_layer == Some(i);
            if ui.add_sized([ui.available_width(), 26.0], egui::Button::selectable(on, text)).clicked() {
                self.sel_layer = if on { None } else { Some(i) };
                self.sel_key = None;
                self.sel_line = None;
                self.sel_media = None;
            }
        }
        ui.add_space(6.0);
        if let Some(i) = self.sel_layer.filter(|&i| i < self.project.layers.len()) {
            self.arrange_layer(ui, i);
        }
        hint(ui, "Top of the list is in front. Click a layer here or in the player to edit it in the inspector.");
    }

    /// Slider and diamond for one keyframeable layer value.
    fn layer_param_row(&mut self, ui: &mut Ui, i: usize, p: LayerParam) {
        let mark = self.layer_key_mark(i, p);
        let mut v = self.project.layers[i].value_at(p, self.layer_local_now(i));
        ui.horizontal(|ui| {
            ui.label(RichText::new(p.label()).color(SILVER_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if key_button(ui, mark).clicked() {
                    self.toggle_layer_key(i, p);
                }
            });
        });
        let (lo, hi) = p.range();
        let slider = egui::Slider::new(&mut v, lo..=hi).clamping(egui::SliderClamping::Edits);
        let slider = if p == LayerParam::Rotation { slider.fixed_decimals(0).suffix("°") } else { slider.fixed_decimals(2) };
        let r = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 72.0).max(40.0);
                ui.add(slider)
            })
            .inner;
        if r.changed() {
            self.set_layer_value(i, p, v);
        }
    }

    /// Everything about layer `index`: content, timing, transform (keyframeable) and animation.
    pub(crate) fn layer_properties(&mut self, ui: &mut Ui, index: usize) {
        if index >= self.project.layers.len() {
            return;
        }
        let origin = self.project.video_start(&self.tl);
        let layer = &mut self.project.layers[index];
        let old = layer.clone();
        ui.checkbox(&mut layer.visible, "Visible");
        match &mut layer.content {
            Content::Text(text) => {
                ui.add(
                    egui::TextEdit::multiline(text).hint_text("Layer text").char_limit(1000).desired_rows(2).desired_width(f32::INFINITY),
                );
            }
            Content::Photo(photo) => {
                let label =
                    |i: usize| self.project.photos.get(i).and_then(|p| p.file_name()).map(|n| n.to_string_lossy()).unwrap_or_default();
                egui::ComboBox::from_id_salt("layer_photo").width(ui.available_width()).selected_text(label(*photo)).show_ui(ui, |ui| {
                    for i in 0..self.project.photos.len() {
                        ui.selectable_value(photo, i, label(i));
                    }
                });
            }
            _ => {}
        }
        if !matches!(layer.content, Content::Photo(_)) {
            ui.horizontal(|ui| {
                ui.label("Color");
                ui.color_edit_button_srgb(&mut layer.color);
            });
        }
        let mut start_s = layer.start_s;
        if ui
            .add(DragValue::new(&mut start_s).range(0.0..=(layer.end_s - 0.05).max(0.0)).speed(0.02).prefix("Start ").suffix(" s"))
            .changed()
        {
            layer.set_start(start_s);
        }
        ui.add(
            DragValue::new(&mut layer.end_s)
                .range((layer.start_s + 0.05).min(MAX_OFFSET_S)..=MAX_OFFSET_S)
                .speed(0.02)
                .prefix("End ")
                .suffix(" s"),
        );
        let layer_start = layer.start_s;
        if *layer != old {
            self.preview.dirty = true;
        }
        ui.add_space(6.0);
        caption(ui, "TRANSFORM");
        for p in TRANSFORM {
            self.layer_param_row(ui, index, p);
        }
        let layer = &mut self.project.layers[index];
        let old = layer.clone();
        section(ui, "Animation", |ui| {
            motion_picker(ui, "In", &mut layer.enter);
            motion_picker(ui, "Out", &mut layer.exit);
            motion_picker(ui, "Loop", &mut layer.repeat);
            let (min, max) = Layer::TRANSITION_RANGE;
            ui.add(DragValue::new(&mut layer.transition_s).range(min..=max).speed(0.02).prefix("Transition ").suffix(" s"));
            ease_editor(ui, "layer_ease", &mut layer.ease);
        });
        if *layer != old {
            self.preview.dirty = true;
        }
        if ui.add(primary("Go to layer start")).clicked() {
            self.seek(origin + layer_start * 1000.0);
        }
    }
}
