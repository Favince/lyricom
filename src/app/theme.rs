//! Colors, fonts and small shared widgets.

use eframe::egui::{
    self, Align, Color32, FontFamily, FontId, Layout, Pos2, Response, RichText, Sense, Shape, Stroke, TextStyle, Ui, Vec2, pos2,
};
use std::sync::Arc;

pub const CYAN: Color32 = Color32::from_rgb(0x69, 0xdf, 0xe3);
pub const CYAN_DEEP: Color32 = Color32::from_rgb(0x25, 0x65, 0x72);
pub const CYAN_DIM: Color32 = Color32::from_rgb(0x18, 0x35, 0x40);
pub const SILVER: Color32 = Color32::from_rgb(0xd5, 0xde, 0xe8);
pub const SILVER_DIM: Color32 = Color32::from_rgb(0x9e, 0xad, 0xbc);
pub const MUTED: Color32 = Color32::from_rgb(0x63, 0x70, 0x7d);
pub const RED: Color32 = Color32::from_rgb(0xf1, 0x4c, 0x4c);
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0xb7, 0x4a);
/// Gaps between panels.
pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x15);
pub const PANEL: Color32 = Color32::from_rgb(0x17, 0x1e, 0x28);
/// Menu bar, tab bars, status bar.
pub const BAR: Color32 = Color32::from_rgb(0x12, 0x18, 0x21);
pub const FIELD: Color32 = Color32::from_rgb(0x21, 0x2b, 0x38);
pub const EDGE: Color32 = Color32::from_rgb(0x2b, 0x38, 0x47);
pub const STAGE: Color32 = Color32::from_rgb(0x0f, 0x15, 0x1e);
/// Width of the label column in property rows.
pub const LABEL_W: f32 = 108.0;

fn add_font(fonts: &mut egui::FontDefinitions, name: &str, path: &str, family: FontFamily, first: bool) {
    let Ok(bytes) = std::fs::read(path) else { return };
    fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
    let list = fonts.families.entry(family).or_default();
    if first {
        list.insert(0, name.into());
    } else {
        list.push(name.into());
    }
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    add_font(&mut fonts, "segoe", r"C:\Windows\Fonts\segoeui.ttf", FontFamily::Proportional, true);
    // symbols such as the play and pause glyphs
    add_font(&mut fonts, "symbols", r"C:\Windows\Fonts\seguisym.ttf", FontFamily::Proportional, false);
    add_font(&mut fonts, "symbols", r"C:\Windows\Fonts\seguisym.ttf", FontFamily::Monospace, false);
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, EDGE);
    v.extreme_bg_color = STAGE;
    v.faint_bg_color = BAR;
    v.code_bg_color = STAGE;
    v.override_text_color = Some(SILVER);
    v.hyperlink_color = CYAN;
    v.warn_fg_color = AMBER;
    v.error_fg_color = RED;
    v.selection.bg_fill = CYAN_DEEP;
    v.selection.stroke = Stroke::new(1.0, CYAN);
    v.text_cursor.stroke = Stroke::new(2.0, RED);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, EDGE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, SILVER);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = FIELD;
    v.widgets.inactive.weak_bg_fill = FIELD;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, SILVER);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, EDGE);
    v.widgets.hovered.bg_fill = EDGE;
    v.widgets.hovered.weak_bg_fill = EDGE;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, CYAN_DEEP);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = CYAN_DIM;
    v.widgets.active.weak_bg_fill = CYAN_DIM;
    v.widgets.active.bg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.open.weak_bg_fill = EDGE;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = 4.into();
    }
    v.window_corner_radius = 8.into();
    v.menu_corner_radius = 6.into();
    v.slider_trailing_fill = true;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(7.0, 5.0);
        s.spacing.button_padding = Vec2::new(8.0, 3.0);
        s.spacing.interact_size = Vec2::new(46.0, 22.0);
        s.spacing.combo_width = 140.0;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(16.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
    });
}

/// A collapsible group of controls, like an inspector section.
pub fn section(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong().color(SILVER).size(12.5)).id_salt(title).default_open(true).show(ui, |ui| {
        ui.add_space(2.0);
        body(ui);
        ui.add_space(4.0);
    });
}

/// One property row: a dim label column, then the control(s).
pub fn row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(LABEL_W, ui.spacing().interact_size.y), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(LABEL_W);
            ui.add(egui::Label::new(RichText::new(label).color(SILVER_DIM)).truncate());
        });
        add(ui)
    })
    .inner
}

pub fn text_row(ui: &mut Ui, label: &str, v: &mut String, hint: &str) -> Response {
    row(ui, label, |ui| ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(f32::INFINITY)))
}

pub fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(SILVER_DIM)).wrap());
}

pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::from_rgb(3, 16, 20)).strong()).fill(CYAN)
}

pub fn outline(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(CYAN)).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0, CYAN_DEEP))
}

/// Points of a diamond centred on `c`.
pub fn diamond_pts(c: Pos2, r: f32) -> Vec<Pos2> {
    vec![pos2(c.x, c.y - r), pos2(c.x + r, c.y), pos2(c.x, c.y + r), pos2(c.x - r, c.y)]
}

/// Keyframe state of a value at the playhead.
#[derive(Clone, Copy, PartialEq)]
pub enum KeyMark {
    /// Not animated.
    None,
    /// Animated, but no key at the playhead.
    Elsewhere,
    /// A key sits at the playhead.
    Here,
}

/// The diamond toggle next to an animatable value.
pub fn key_button(ui: &mut Ui, mark: KeyMark) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(18.0, ui.spacing().interact_size.y), Sense::click());
    let hovered = resp.hovered();
    let r = if hovered { 5.5 } else { 5.0 };
    let pts = diamond_pts(rect.center(), r);
    let shape = match mark {
        KeyMark::Here => Shape::convex_polygon(pts, CYAN, Stroke::new(1.0, CYAN)),
        KeyMark::Elsewhere => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.3, CYAN)),
        KeyMark::None => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.0, if hovered { SILVER } else { MUTED })),
    };
    ui.painter().add(shape);
    let tip = match mark {
        KeyMark::Here => "Remove the keyframe at the playhead",
        KeyMark::Elsewhere => "Add a keyframe at the playhead",
        KeyMark::None => "Animate: add a keyframe at the playhead",
    };
    resp.on_hover_text(tip)
}
