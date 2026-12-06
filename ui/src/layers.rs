//! Layer controls shared by the desktop library and the Android editor.

use crate::State;
use crate::theme::{CYAN, EDGE, STAGE, ease_points, hint, primary};
use eframe::egui::{self, DragValue, Shape, Stroke, Ui, vec2};
use lyricom::overlay::{Content, Layer, MAX_LAYERS, Motion};
use lyricom::project::{Ease, MAX_OFFSET_S};

pub(crate) fn ease_selector(ui: &mut Ui, id: &str, ease: &mut Ease) -> bool {
    let before = *ease;
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(ease.label()).show_ui(ui, |ui| {
        for option in Ease::ALL {
            ui.selectable_value(ease, option, option.label());
        }
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 5.0, STAGE);
    let graph = rect.shrink(9.0);
    ui.painter().hline(graph.x_range(), graph.bottom() - graph.height() * 0.1 / 1.55, Stroke::new(1.0, EDGE));
    ui.painter().add(Shape::line(ease_points(graph, *ease), Stroke::new(2.0, CYAN)));
    before != *ease
}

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

impl State {
    pub(crate) fn panel_layers(&mut self, ui: &mut Ui) {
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
        // layer times are video seconds, counted from the same origin the renderer uses
        let origin = self.project.video_start(&self.tl);
        let start_s = ((self.now_t() - origin) / 1000.0).clamp(0.0, MAX_OFFSET_S - 0.05);
        if let Some(content) = add {
            self.project.layers.push(Layer { content, start_s, end_s: (start_s + 3.0).min(MAX_OFFSET_S), ..Layer::default() });
            self.sel_layer = Some(self.project.layers.len() - 1);
            self.discrete = true;
        }
        if self.project.layers.is_empty() {
            hint(ui, "Add text, a photo, a shape, or a sticker at the playhead.");
            return;
        }
        let count = self.project.layers.len();
        let mut index = self.sel_layer.filter(|&i| i < count).unwrap_or(count - 1);
        let short = |layer: &Layer| layer.label().chars().take(30).collect::<String>();
        egui::ComboBox::from_id_salt("layers").width(ui.available_width()).selected_text(short(&self.project.layers[index])).show_ui(
            ui,
            |ui| {
                for (i, layer) in self.project.layers.iter().enumerate().rev() {
                    ui.selectable_value(&mut index, i, short(layer));
                }
            },
        );
        self.sel_layer = Some(index);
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
            self.project.layers.remove(index);
            self.sel_layer = None;
            self.discrete = true;
            return;
        }
        if order != index {
            self.project.layers.swap(index, order);
            index = order;
            self.sel_layer = Some(index);
            self.discrete = true;
        }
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
        ui.add(DragValue::new(&mut layer.start_s).range(0.0..=(layer.end_s - 0.05).max(0.0)).speed(0.02).prefix("Start ").suffix(" s"));
        ui.add(
            DragValue::new(&mut layer.end_s)
                .range((layer.start_s + 0.05).min(MAX_OFFSET_S)..=MAX_OFFSET_S)
                .speed(0.02)
                .prefix("End ")
                .suffix(" s"),
        );
        let layer_start = layer.start_s;
        ui.add(egui::Slider::new(&mut layer.x, 0.0..=1.0).text("Horizontal"));
        ui.add(egui::Slider::new(&mut layer.y, 0.0..=1.0).text("Vertical"));
        let (size_min, size_max) = Layer::SIZE_RANGE;
        ui.add(egui::Slider::new(&mut layer.size, size_min..=size_max).text("Size"));
        ui.add(egui::Slider::new(&mut layer.opacity, 0.0..=1.0).text("Opacity"));
        ui.collapsing("Animation", |ui| {
            motion_picker(ui, "In", &mut layer.enter);
            motion_picker(ui, "Out", &mut layer.exit);
            motion_picker(ui, "Loop", &mut layer.repeat);
            let (min, max) = Layer::TRANSITION_RANGE;
            ui.add(DragValue::new(&mut layer.transition_s).range(min..=max).speed(0.02).prefix("Transition ").suffix(" s"));
            ease_selector(ui, "layer_ease", &mut layer.ease);
        });
        if *layer != old {
            self.preview.dirty = true;
        }
        if ui.add(primary("Go to layer start")).clicked() {
            self.seek(origin + layer_start * 1000.0);
        }
    }
}
