//! Colors, fonts and small shared widgets.

use crate::mobile::widgets::{Icon, paint_icon};
use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, Layout, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, TextStyle, Ui, Vec2,
    pos2, vec2,
};
use lyricom::project::Ease;
use std::sync::Arc;

pub(crate) fn ease_points(rect: Rect, ease: Ease) -> Vec<Pos2> {
    let point = |t: f32, v: f32| pos2(rect.left() + t * rect.width(), rect.bottom() - (v + 0.1) * rect.height() / 1.55);
    if ease == Ease::Hold {
        return vec![point(0.0, 0.0), point(1.0, 0.0), point(1.0, 1.0)];
    }
    (0..=48).map(|i| i as f32 / 48.0).map(|t| point(t, ease.sample(t))).collect()
}

/// The accent: selection, the main buttons, the playhead handle.
pub const CYAN: Color32 = Color32::from_rgb(0x22, 0xd3, 0xee);
pub const CYAN_DEEP: Color32 = Color32::from_rgb(0x12, 0x6e, 0x82);
pub const CYAN_DIM: Color32 = Color32::from_rgb(0x0d, 0x34, 0x3d);
/// Keyframes and highlights, shared with the phone app.
pub const YELLOW: Color32 = Color32::from_rgb(0xf5, 0xc5, 0x42);
pub const SILVER: Color32 = Color32::from_rgb(0xe4, 0xe6, 0xea);
pub const SILVER_DIM: Color32 = Color32::from_rgb(0xa1, 0xa5, 0xad);
pub const MUTED: Color32 = Color32::from_rgb(0x6b, 0x70, 0x78);
pub const RED: Color32 = Color32::from_rgb(0xf1, 0x4c, 0x4c);
pub const AMBER: Color32 = Color32::from_rgb(0xf5, 0xb7, 0x4a);
/// Window background, seen in the gaps between panels.
pub const BG: Color32 = Color32::from_rgb(0x0c, 0x0d, 0x0f);
pub const PANEL: Color32 = Color32::from_rgb(0x1b, 0x1c, 0x20);
/// Title bar, panel headers, status bar.
pub const BAR: Color32 = Color32::from_rgb(0x15, 0x16, 0x19);
pub const FIELD: Color32 = Color32::from_rgb(0x26, 0x28, 0x2d);
pub const EDGE: Color32 = Color32::from_rgb(0x30, 0x33, 0x39);
/// Behind the preview and the timeline tracks.
pub const STAGE: Color32 = Color32::from_rgb(0x11, 0x12, 0x14);
/// Text on cyan or yellow.
pub const INK: Color32 = Color32::from_rgb(0x06, 0x16, 0x1a);
/// Width of the label column in property rows.
pub const LABEL_W: f32 = 96.0;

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
    v.text_cursor.stroke = Stroke::new(2.0, CYAN);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, EDGE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, SILVER);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = FIELD;
    v.widgets.inactive.weak_bg_fill = FIELD;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, SILVER);
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_fill = EDGE;
    v.widgets.hovered.weak_bg_fill = EDGE;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, CYAN_DEEP);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = CYAN_DIM;
    v.widgets.active.weak_bg_fill = CYAN_DIM;
    v.widgets.active.bg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.open.weak_bg_fill = EDGE;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = 5.into();
    }
    v.window_corner_radius = 10.into();
    v.menu_corner_radius = 8.into();
    v.slider_trailing_fill = true;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(10.0, 4.0);
        s.spacing.interact_size = Vec2::new(46.0, 24.0);
        s.spacing.combo_width = 140.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.text_styles.insert(TextStyle::Body, FontId::proportional(13.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(16.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
    });
}

/// A collapsible group of controls, like an inspector section.
pub fn section(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.add_space(2.0);
    egui::CollapsingHeader::new(RichText::new(title).strong().color(SILVER).size(12.5)).id_salt(title).default_open(true).show_unindented(
        ui,
        |ui| {
            ui.add_space(2.0);
            body(ui);
            ui.add_space(6.0);
        },
    );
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
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(SILVER_DIM)).wrap());
}

pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(INK).strong()).fill(CYAN)
}

pub fn outline(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(CYAN)).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.0, CYAN_DEEP))
}

/// A label with a small on/off switch at the right edge. Returns true when toggled.
pub fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    let p = ui.painter();
    let text = if resp.hovered() { Color32::WHITE } else { SILVER };
    p.with_clip_rect(rect.shrink2(vec2(0.0, 0.0)).with_max_x(rect.right() - 44.0)).text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        text,
    );
    let track = Rect::from_center_size(pos2(rect.right() - 17.0, rect.center().y), vec2(32.0, 18.0));
    let t = ui.ctx().animate_bool(resp.id, *on);
    p.rect_filled(track, 9.0, FIELD.lerp_to_gamma(CYAN, t));
    p.circle_filled(pos2(track.left() + 9.0 + t * 14.0, track.center().y), 6.5, if *on { INK } else { SILVER_DIM });
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// A square icon button with a rounded hover background; `active` paints it in the accent.
pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, enabled: bool, active: bool) -> Response {
    icon_button_sized(ui, icon, tip, enabled, active, 28.0)
}

pub fn icon_button_sized(ui: &mut Ui, icon: Icon, tip: &str, enabled: bool, active: bool, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 6.0, CYAN_DIM);
    } else if enabled && resp.hovered() {
        p.rect_filled(rect, 6.0, if resp.is_pointer_button_down_on() { EDGE } else { FIELD });
    }
    let color = if !enabled {
        MUTED.gamma_multiply(0.7)
    } else if active {
        CYAN
    } else if resp.hovered() {
        Color32::WHITE
    } else {
        SILVER
    };
    paint_icon(p, Rect::from_center_size(rect.center(), Vec2::splat((size * 0.58).round())), icon, color);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Text tabs with an accent underline under the current one. Returns true when one was clicked.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, items: &[(T, &str)], current: &mut T) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (t, label) in items {
            let on = *current == *t;
            let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::PLACEHOLDER);
            let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, HEADER_H), Sense::click());
            let color = if on {
                Color32::WHITE
            } else if resp.hovered() {
                SILVER
            } else {
                SILVER_DIM
            };
            ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
            if on {
                ui.painter().rect_filled(
                    Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - 2.0), pos2(rect.right() - 8.0, rect.bottom())),
                    1.0,
                    CYAN,
                );
            }
            if resp.clicked() && !on {
                *current = *t;
                clicked = true;
            }
        }
    });
    clicked
}

/// Height of a panel header row (titles, tabs, the timeline toolbar).
pub const HEADER_H: f32 = 36.0;

/// A full-width header row with a line under it; `add` lays out left to right inside it.
pub fn header<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, EDGE));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)), add).inner
}

/// A header title.
pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.5).strong().color(Color32::WHITE));
}

/// The scrolling body of a panel, with the usual margins.
pub fn body(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 14, top: 10, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    });
}

/// Small caps above a group of controls.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).strong().color(SILVER_DIM).extra_letter_spacing(0.6));
}

/// A rounded, slightly recessed box.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(BAR)
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The texture rectangle that fills an `aspect` (w / h) box without stretching, cutting the edges.
pub fn cover_uv(size: [usize; 2], aspect: f32) -> Rect {
    let ta = size[0] as f32 / size[1].max(1) as f32;
    if ta > aspect {
        let f = aspect / ta;
        Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
    } else {
        let f = ta / aspect;
        Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
    }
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(20.0, ui.spacing().interact_size.y), Sense::click());
    let hovered = resp.hovered();
    let r = if hovered { 6.0 } else { 5.5 };
    let pts = diamond_pts(rect.center(), r);
    let shape = match mark {
        KeyMark::Here => Shape::convex_polygon(pts, YELLOW, Stroke::new(1.0, YELLOW)),
        KeyMark::Elsewhere => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.4, YELLOW)),
        KeyMark::None => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.2, if hovered { SILVER } else { MUTED })),
    };
    ui.painter().add(shape);
    let tip = match mark {
        KeyMark::Here => "Remove the keyframe at the playhead",
        KeyMark::Elsewhere => "Add a keyframe at the playhead",
        KeyMark::None => "Animate: add a keyframe at the playhead",
    };
    resp.on_hover_text(tip)
}
