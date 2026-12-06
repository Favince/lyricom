//! The phone look: colours, line icons and touch-sized widgets (ruler sliders, switches, chips).

use crate::theme::{KeyMark, diamond_pts};
use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, Id, Layout, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, TextStyle, Ui, Vec2, pos2, vec2,
};
use std::f32::consts::PI;
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x1b, 0x1c, 0x1e);
/// Behind the preview.
pub const STAGE: Color32 = Color32::from_rgb(0x12, 0x13, 0x15);
pub const PANEL: Color32 = Color32::from_rgb(0x26, 0x27, 0x2a);
pub const CONTROL: Color32 = Color32::from_rgb(0x34, 0x36, 0x3a);
/// A control while pressed.
pub const PRESSED: Color32 = Color32::from_rgb(0x44, 0x46, 0x4b);
pub const LINE: Color32 = Color32::from_rgb(0x30, 0x32, 0x36);
pub const YELLOW: Color32 = Color32::from_rgb(0xf5, 0xc5, 0x42);
pub const YELLOW_DIM: Color32 = Color32::from_rgb(0x6b, 0x56, 0x1f);
pub const CYAN: Color32 = Color32::from_rgb(0x22, 0xd3, 0xee);
pub const TEXT: Color32 = Color32::from_rgb(0xf3, 0xf4, 0xf6);
pub const DIM: Color32 = Color32::from_rgb(0xa3, 0xa6, 0xad);
pub const FAINT: Color32 = Color32::from_rgb(0x6c, 0x70, 0x77);
/// Text on yellow.
pub const INK: Color32 = Color32::from_rgb(0x1b, 0x1c, 0x1e);
pub const BLUE: Color32 = Color32::from_rgb(0x1f, 0x3f, 0x78);
pub const BLUE_WAVE: Color32 = Color32::from_rgb(0x7e, 0xb2, 0xff);
pub const TEAL: Color32 = Color32::from_rgb(0x2b, 0xb5, 0x96);
pub const VIOLET: Color32 = Color32::from_rgb(0x8b, 0x6c, 0xe0);
pub const RED: Color32 = Color32::from_rgb(0xef, 0x5a, 0x55);

/// Smallest touch target, in points (dp).
pub const TOUCH: f32 = 44.0;

fn add_font(fonts: &mut egui::FontDefinitions, name: &str, path: &str, family: FontFamily) {
    let Ok(bytes) = std::fs::read(path) else { return };
    fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
    fonts.families.entry(family).or_default().insert(0, name.into());
}

/// Dark theme with touch-sized spacing; Android's own fonts when they are there.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    add_font(&mut fonts, "roboto", "/system/fonts/Roboto-Regular.ttf", FontFamily::Proportional);
    add_font(&mut fonts, "droid_mono", "/system/fonts/DroidSansMono.ttf", FontFamily::Monospace);
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::NONE;
    v.extreme_bg_color = CONTROL;
    v.faint_bg_color = PANEL;
    v.code_bg_color = CONTROL;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = CYAN;
    v.warn_fg_color = YELLOW;
    v.error_fg_color = RED;
    v.selection.bg_fill = YELLOW_DIM;
    v.selection.stroke = Stroke::new(1.5, YELLOW);
    v.text_cursor.stroke = Stroke::new(2.0, YELLOW);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = 10.into();
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.5, TEXT);
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, DIM);
    v.widgets.inactive.bg_fill = CONTROL;
    v.widgets.inactive.weak_bg_fill = CONTROL;
    v.widgets.hovered.bg_fill = CONTROL;
    v.widgets.hovered.weak_bg_fill = CONTROL;
    v.widgets.active.bg_fill = PRESSED;
    v.widgets.active.weak_bg_fill = PRESSED;
    v.widgets.open.weak_bg_fill = PRESSED;
    v.window_corner_radius = 16.into();
    v.menu_corner_radius = 12.into();
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 10.0);
        s.spacing.interact_size = vec2(TOUCH, TOUCH);
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(14.0));
        s.interaction.tooltip_delay = f32::INFINITY;
    });
}

// ---- icons ----

/// Line icons drawn on a 24 x 24 grid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Back,
    Close,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Plus,
    Minus,
    Gear,
    Export,
    Share,
    Undo,
    Redo,
    Prev,
    Next,
    Play,
    Pause,
    Loop,
    Eye,
    EyeOff,
    Diamond,
    Graph,
    Music,
    Lines,
    Image,
    Sparkle,
    Camera,
    Cover,
    Sliders,
    Paste,
    Copy,
    File,
    Code,
    Tap,
    Check,
    Trash,
    Folder,
    Clock,
    Text,
    Fit,
    Fullscreen,
    Magnet,
    Save,
    Volume,
    Mute,
    Pointer,
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = 24;
    (0..=n).map(|k| a0 + (a1 - a0) * k as f32 / n as f32).map(|a| pos2(c.x + r * a.cos(), c.y + r * a.sin())).collect()
}

/// Draws `icon` to fill `r` (square) in `color`.
pub fn paint_icon(p: &Painter, r: Rect, icon: Icon, color: Color32) {
    let u = r.width() / 24.0;
    let o = r.min;
    let at = |x: f32, y: f32| pos2(o.x + x * u, o.y + y * u);
    let mirror = |x: f32, y: f32| pos2(o.x + (24.0 - x) * u, o.y + y * u);
    let s = Stroke::new((2.0 * u).clamp(1.5, 2.6), color);
    let line = |pts: Vec<Pos2>| {
        p.add(Shape::line(pts, s));
    };
    let fill = |pts: Vec<Pos2>| {
        p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
    };
    match icon {
        Icon::Back => {
            line(vec![at(5.0, 12.0), at(19.5, 12.0)]);
            line(vec![at(11.0, 5.5), at(4.5, 12.0), at(11.0, 18.5)]);
        }
        Icon::Close => {
            line(vec![at(6.0, 6.0), at(18.0, 18.0)]);
            line(vec![at(18.0, 6.0), at(6.0, 18.0)]);
        }
        Icon::ChevronDown => line(vec![at(6.0, 9.0), at(12.0, 15.0), at(18.0, 9.0)]),
        Icon::ChevronLeft => line(vec![at(15.0, 5.5), at(8.5, 12.0), at(15.0, 18.5)]),
        Icon::ChevronRight => line(vec![at(9.0, 5.5), at(15.5, 12.0), at(9.0, 18.5)]),
        Icon::Plus => {
            line(vec![at(12.0, 4.5), at(12.0, 19.5)]);
            line(vec![at(4.5, 12.0), at(19.5, 12.0)]);
        }
        Icon::Minus => line(vec![at(5.0, 12.0), at(19.0, 12.0)]),
        Icon::Gear => {
            let c = at(12.0, 12.0);
            p.circle_stroke(c, 3.0 * u, s);
            p.circle_stroke(c, 7.0 * u, s);
            for k in 0..8 {
                let a = k as f32 * PI / 4.0;
                p.line_segment(
                    [pos2(c.x + 7.0 * u * a.cos(), c.y + 7.0 * u * a.sin()), pos2(c.x + 9.8 * u * a.cos(), c.y + 9.8 * u * a.sin())],
                    s,
                );
            }
        }
        Icon::Export => {
            line(vec![at(5.0, 13.0), at(5.0, 19.5), at(19.0, 19.5), at(19.0, 13.0)]);
            line(vec![at(12.0, 15.0), at(12.0, 4.0)]);
            line(vec![at(7.5, 8.5), at(12.0, 4.0), at(16.5, 8.5)]);
        }
        Icon::Share => {
            for (x, y) in [(17.5, 5.5), (6.5, 12.0), (17.5, 18.5)] {
                p.circle_stroke(at(x, y), 2.6 * u, s);
            }
            line(vec![at(8.8, 10.7), at(15.2, 6.8)]);
            line(vec![at(8.8, 13.3), at(15.2, 17.2)]);
        }
        Icon::Undo | Icon::Redo => {
            let f: &dyn Fn(f32, f32) -> Pos2 = if icon == Icon::Undo { &at } else { &mirror };
            let mut body = vec![f(5.0, 9.5), f(14.5, 9.5)];
            let c = (14.5, 14.25);
            for k in 0..=12 {
                let a = -PI / 2.0 + PI * k as f32 / 12.0;
                body.push(f(c.0 + 4.75 * a.cos(), c.1 + 4.75 * a.sin()));
            }
            body.push(f(9.0, 19.0));
            line(body);
            line(vec![f(9.0, 5.5), f(5.0, 9.5), f(9.0, 13.5)]);
        }
        Icon::Prev | Icon::Next => {
            let f: &dyn Fn(f32, f32) -> Pos2 = if icon == Icon::Prev { &at } else { &mirror };
            line(vec![f(6.0, 6.0), f(6.0, 18.0)]);
            let mut pts = vec![f(18.5, 6.0), f(18.5, 18.0), f(8.5, 12.0)];
            if icon == Icon::Next {
                pts.reverse();
            }
            fill(pts);
        }
        Icon::Play => fill(vec![at(7.5, 4.5), at(19.5, 12.0), at(7.5, 19.5)]),
        Icon::Pause => {
            p.rect_filled(Rect::from_min_max(at(6.5, 5.0), at(10.0, 19.0)), u, color);
            p.rect_filled(Rect::from_min_max(at(14.0, 5.0), at(17.5, 19.0)), u, color);
        }
        Icon::Loop => {
            line(arc(at(12.0, 12.0), 7.0 * u, 0.35, 2.0 * PI - 0.35));
            let end = at(12.0 + 7.0 * 0.94, 12.0 - 7.0 * 0.34);
            line(vec![pos2(end.x - 4.0 * u, end.y - 1.0 * u), end, pos2(end.x + 0.8 * u, end.y - 4.2 * u)]);
        }
        Icon::Eye | Icon::EyeOff => {
            let mut pts: Vec<Pos2> = (0..=16).map(|k| k as f32 / 16.0).map(|t| at(2.5 + 19.0 * t, 12.0 - 6.5 * (PI * t).sin())).collect();
            pts.extend((0..=16).map(|k| k as f32 / 16.0).map(|t| at(21.5 - 19.0 * t, 12.0 + 6.5 * (PI * t).sin())));
            p.add(Shape::closed_line(pts, s));
            p.circle_filled(at(12.0, 12.0), 2.8 * u, color);
            if icon == Icon::EyeOff {
                line(vec![at(4.0, 3.5), at(20.0, 20.5)]);
            }
        }
        Icon::Diamond => {
            p.add(Shape::convex_polygon(diamond_pts(at(12.0, 12.0), 7.5 * u), Color32::TRANSPARENT, s));
        }
        Icon::Graph => {
            line(vec![at(4.0, 3.5), at(4.0, 20.0), at(20.5, 20.0)]);
            line((0..=20).map(|k| k as f32 / 20.0).map(|t| at(5.5 + 14.0 * t, 18.5 - 14.0 * (3.0 * t * t - 2.0 * t * t * t))).collect());
        }
        Icon::Music => {
            p.circle_filled(at(8.0, 17.5), 3.0 * u, color);
            p.circle_filled(at(17.0, 15.5), 3.0 * u, color);
            line(vec![at(10.8, 17.5), at(10.8, 6.0), at(19.8, 4.0), at(19.8, 15.5)]);
        }
        Icon::Lines => {
            line(vec![at(4.0, 6.5), at(20.0, 6.5)]);
            line(vec![at(4.0, 12.0), at(15.0, 12.0)]);
            line(vec![at(4.0, 17.5), at(18.0, 17.5)]);
        }
        Icon::Image => {
            p.rect_stroke(Rect::from_min_max(at(3.5, 5.0), at(20.5, 19.0)), 2.0 * u, s, StrokeKind::Middle);
            line(vec![at(4.0, 17.0), at(9.5, 11.5), at(13.5, 15.5), at(16.0, 13.0), at(20.0, 17.0)]);
            p.circle_filled(at(15.5, 9.0), 1.7 * u, color);
        }
        Icon::Sparkle => {
            for (cx, cy, r) in [(10.0, 13.0, 8.0), (18.5, 5.5, 3.5)] {
                let c = at(cx, cy);
                let (a, b) = (r * u, r * u * 0.3);
                fill(vec![pos2(c.x, c.y - a), pos2(c.x + b, c.y), pos2(c.x, c.y + a), pos2(c.x - b, c.y)]);
                fill(vec![pos2(c.x - a, c.y), pos2(c.x, c.y - b), pos2(c.x + a, c.y), pos2(c.x, c.y + b)]);
            }
        }
        Icon::Camera => {
            p.rect_stroke(Rect::from_min_max(at(3.0, 7.5), at(21.0, 19.5)), 2.5 * u, s, StrokeKind::Middle);
            line(vec![at(8.0, 7.5), at(9.8, 4.8), at(14.2, 4.8), at(16.0, 7.5)]);
            p.circle_stroke(at(12.0, 13.5), 3.4 * u, s);
        }
        Icon::Cover => {
            p.rect_stroke(Rect::from_min_max(at(5.0, 3.0), at(19.0, 21.0)), 2.0 * u, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_max(at(8.0, 6.5), at(16.0, 12.0)), u, color);
            line(vec![at(8.0, 15.0), at(16.0, 15.0)]);
            line(vec![at(8.0, 18.0), at(13.0, 18.0)]);
        }
        Icon::Sliders => {
            for (y, k) in [(6.0, 15.0), (12.0, 8.0), (18.0, 13.0)] {
                line(vec![at(4.0, y), at(20.0, y)]);
                p.circle_filled(at(k, y), 2.6 * u, color);
            }
        }
        Icon::Paste => {
            p.rect_stroke(Rect::from_min_max(at(5.5, 5.0), at(18.5, 21.0)), 2.0 * u, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_max(at(9.0, 3.0), at(15.0, 7.0)), u, color);
        }
        Icon::Copy => {
            p.rect_stroke(Rect::from_min_max(at(8.5, 8.5), at(20.0, 20.5)), 2.0 * u, s, StrokeKind::Middle);
            line(vec![at(15.5, 5.5), at(15.5, 3.5), at(4.0, 3.5), at(4.0, 15.5), at(6.0, 15.5)]);
        }
        Icon::File => {
            p.add(Shape::closed_line(vec![at(5.5, 3.0), at(14.0, 3.0), at(18.5, 7.5), at(18.5, 21.0), at(5.5, 21.0)], s));
            line(vec![at(12.0, 9.5), at(12.0, 17.0)]);
            line(vec![at(8.8, 14.0), at(12.0, 17.2), at(15.2, 14.0)]);
        }
        Icon::Code => {
            line(vec![at(8.0, 6.5), at(2.5, 12.0), at(8.0, 17.5)]);
            line(vec![at(16.0, 6.5), at(21.5, 12.0), at(16.0, 17.5)]);
            line(vec![at(14.0, 4.5), at(10.0, 19.5)]);
        }
        Icon::Tap => {
            p.circle_filled(at(12.0, 12.0), 3.2 * u, color);
            p.circle_stroke(at(12.0, 12.0), 7.5 * u, s);
        }
        Icon::Check => line(vec![at(4.5, 12.5), at(9.5, 17.5), at(19.5, 6.5)]),
        Icon::Trash => {
            line(vec![at(4.0, 6.5), at(20.0, 6.5)]);
            line(vec![at(9.0, 6.5), at(9.0, 3.5), at(15.0, 3.5), at(15.0, 6.5)]);
            line(vec![at(6.0, 6.5), at(7.0, 20.5), at(17.0, 20.5), at(18.0, 6.5)]);
        }
        Icon::Folder => {
            p.add(Shape::closed_line(vec![at(3.0, 5.5), at(9.5, 5.5), at(11.5, 8.0), at(21.0, 8.0), at(21.0, 19.0), at(3.0, 19.0)], s));
        }
        Icon::Clock => {
            p.circle_stroke(at(12.0, 12.0), 8.5 * u, s);
            line(vec![at(12.0, 7.0), at(12.0, 12.0), at(15.5, 14.0)]);
        }
        Icon::Text => {
            line(vec![at(4.5, 7.0), at(4.5, 4.5), at(19.5, 4.5), at(19.5, 7.0)]);
            line(vec![at(12.0, 4.5), at(12.0, 19.5)]);
            line(vec![at(9.0, 19.5), at(15.0, 19.5)]);
        }
        Icon::Fit => {
            for (x, y, dx, dy) in [(4.0, 4.0, 1.0, 1.0), (20.0, 4.0, -1.0, 1.0), (4.0, 20.0, 1.0, -1.0), (20.0, 20.0, -1.0, -1.0)] {
                line(vec![at(x, y + 5.0 * dy), at(x, y), at(x + 5.0 * dx, y)]);
            }
            line(vec![at(8.0, 12.0), at(16.0, 12.0)]);
        }
        Icon::Fullscreen => {
            for (x, y, dx, dy) in [(4.0, 4.0, 1.0, 1.0), (20.0, 4.0, -1.0, 1.0), (4.0, 20.0, 1.0, -1.0), (20.0, 20.0, -1.0, -1.0)] {
                line(vec![at(x, y + 5.5 * dy), at(x, y), at(x + 5.5 * dx, y)]);
            }
        }
        Icon::Magnet => {
            let mut pts = vec![at(5.0, 4.0), at(5.0, 12.0)];
            pts.extend(arc(at(12.0, 12.0), 7.0 * u, PI, 0.0));
            pts.push(at(19.0, 4.0));
            line(pts);
            line(vec![at(9.0, 4.0), at(9.0, 12.0)]);
            line(vec![at(15.0, 4.0), at(15.0, 12.0)]);
            line(vec![at(5.0, 8.0), at(9.0, 8.0)]);
            line(vec![at(15.0, 8.0), at(19.0, 8.0)]);
        }
        Icon::Save => {
            p.add(Shape::closed_line(vec![at(4.0, 4.0), at(16.5, 4.0), at(20.0, 7.5), at(20.0, 20.0), at(4.0, 20.0)], s));
            line(vec![at(8.0, 4.0), at(8.0, 9.0), at(15.0, 9.0), at(15.0, 4.0)]);
            p.rect_stroke(Rect::from_min_max(at(7.5, 13.5), at(16.5, 20.0)), u, s, StrokeKind::Middle);
        }
        Icon::Volume | Icon::Mute => {
            p.add(Shape::closed_line(vec![at(3.5, 9.0), at(7.5, 9.0), at(12.5, 4.5), at(12.5, 19.5), at(7.5, 15.0), at(3.5, 15.0)], s));
            if icon == Icon::Volume {
                line(arc(at(12.5, 12.0), 4.0 * u, -0.9, 0.9));
                line(arc(at(12.5, 12.0), 7.5 * u, -0.9, 0.9));
            } else {
                line(vec![at(15.5, 9.0), at(21.0, 15.0)]);
                line(vec![at(21.0, 9.0), at(15.5, 15.0)]);
            }
        }
        Icon::Pointer => {
            p.add(Shape::closed_line(
                vec![at(6.0, 3.5), at(18.0, 14.5), at(12.5, 15.0), at(15.5, 20.5), at(13.0, 21.5), at(10.0, 16.0), at(6.0, 19.5)],
                s,
            ));
        }
    }
}

/// An icon with a 44 pt round touch area at `rect`; a soft circle shows while pressed.
pub fn icon_at(ui: &Ui, rect: Rect, id: Id, icon: Icon, color: Color32, enabled: bool) -> Response {
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().circle_filled(rect.center(), rect.width().min(rect.height()) * 0.5, PRESSED);
    }
    let size = 24.0f32.min(rect.width() - 8.0);
    paint_icon(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(size)), icon, if enabled { color } else { FAINT });
    resp
}

// ---- buttons ----

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Yellow, for the one main action.
    Primary,
    Secondary,
    Danger,
}

fn tone_colors(tone: Tone, enabled: bool, down: bool) -> (Color32, Color32) {
    let (fill, text) = match tone {
        Tone::Primary => (YELLOW, INK),
        Tone::Secondary => (CONTROL, TEXT),
        Tone::Danger => (Color32::from_rgb(0x4a, 0x24, 0x24), Color32::from_rgb(0xff, 0x9c, 0x96)),
    };
    if !enabled {
        (CONTROL.gamma_multiply(0.6), FAINT)
    } else if down {
        (fill.gamma_multiply(0.8), text)
    } else {
        (fill, text)
    }
}

/// A button `size` big with an optional icon before the text.
pub fn button_sized(ui: &mut Ui, size: Vec2, icon: Option<Icon>, text: &str, tone: Tone, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, ink) = tone_colors(tone, enabled, resp.is_pointer_button_down_on());
    let p = ui.painter();
    p.rect_filled(rect, (size.y * 0.3).min(14.0), fill);
    let font = FontId::proportional(if size.y >= 50.0 { 16.0 } else { 15.0 });
    let galley = p.layout_no_wrap(text.to_string(), font, ink);
    let icon_w = if icon.is_some() { 26.0 } else { 0.0 };
    let w = galley.size().x + icon_w;
    let x0 = rect.center().x - w / 2.0;
    if let Some(i) = icon {
        paint_icon(p, Rect::from_center_size(pos2(x0 + 10.0, rect.center().y), Vec2::splat(20.0)), i, ink);
    }
    p.galley(pos2(x0 + icon_w, rect.center().y - galley.size().y / 2.0), galley, ink);
    resp
}

/// A full-width button, 52 pt tall.
pub fn big_button(ui: &mut Ui, icon: Option<Icon>, text: &str, tone: Tone, enabled: bool) -> Response {
    button_sized(ui, vec2(ui.available_width(), 52.0), icon, text, tone, enabled)
}

/// A button as wide as its text, 44 pt tall.
pub fn pill(ui: &mut Ui, icon: Option<Icon>, text: &str, tone: Tone, enabled: bool) -> Response {
    let w =
        ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(15.0), TEXT).size().x + if icon.is_some() { 26.0 } else { 0.0 };
    button_sized(ui, vec2(w + 32.0, TOUCH), icon, text, tone, enabled)
}

/// Buttons sharing a row evenly. Returns the index of the clicked one.
pub fn button_row(ui: &mut Ui, items: &[(Option<Icon>, &str, Tone, bool)]) -> Option<usize> {
    let n = items.len().max(1) as f32;
    let gap = 8.0;
    let w = (ui.available_width() - gap * (n - 1.0)) / n;
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (k, (icon, text, tone, on)) in items.iter().enumerate() {
            if button_sized(ui, vec2(w, TOUCH), *icon, text, *tone, *on).clicked() {
                clicked = Some(k);
            }
        }
    });
    clicked
}

/// A selectable pill; yellow when selected.
pub fn chip(ui: &mut Ui, text: &str, selected: bool) -> Response {
    // laid out without a colour so it can be painted dark on yellow or light on grey
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(14.5), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 30.0, 40.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let down = resp.is_pointer_button_down_on();
    let (fill, ink) = if selected { (YELLOW, INK) } else { (if down { PRESSED } else { CONTROL }, TEXT) };
    ui.painter().rect_filled(rect, 20.0, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    resp
}

/// A row of chips that wraps; returns the index clicked.
pub fn chips(ui: &mut Ui, labels: &[&str], selected: Option<usize>) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (k, l) in labels.iter().enumerate() {
            if chip(ui, l, selected == Some(k)).clicked() {
                clicked = Some(k);
            }
        }
    });
    clicked
}

// ---- rows ----

/// A label with an on/off switch; the whole row is the touch target. Returns true when toggled.
pub fn switch_row(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let p = ui.painter();
    p.text(pos2(rect.left() + 2.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(15.0), TEXT);
    let track = Rect::from_center_size(pos2(rect.right() - 26.0, rect.center().y), vec2(46.0, 26.0));
    let t = ui.ctx().animate_bool(resp.id, *on);
    p.rect_filled(track, 13.0, CONTROL.lerp_to_gamma(YELLOW, t));
    let knob = pos2(track.left() + 13.0 + t * 20.0, track.center().y);
    p.circle_filled(knob, 10.0, if *on { INK } else { DIM });
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// A title row that opens and closes the group under it (open by default).
pub fn group(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with(("group", title));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), TOUCH), Sense::click());
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let p = ui.painter();
    p.text(pos2(rect.left() + 2.0, rect.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.5), DIM);
    let chev = Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), Vec2::splat(18.0));
    paint_icon(p, chev, if open { Icon::ChevronDown } else { Icon::ChevronRight }, DIM);
    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, LINE));
    if open {
        ui.add_space(6.0);
        body(ui);
        ui.add_space(10.0);
    }
}

/// A labelled one-line text field, 48 pt tall.
pub fn field(ui: &mut Ui, label: &str, text: &mut String, hint: &str) -> Response {
    caption(ui, label);
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(RichText::new(hint).color(FAINT))
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(12, 13))
            .font(FontId::proportional(15.5)),
    )
}

/// Small grey text above a control.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(DIM));
}

/// Wrapped grey help text.
pub fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(FAINT)).wrap());
}

// ---- ruler slider ----

/// What a ruler row did this frame.
#[derive(Default)]
pub struct Scrub {
    pub changed: bool,
    /// The keyframe diamond was tapped.
    pub key: bool,
}

fn tick_step(span: f32) -> f32 {
    let raw = span / 40.0;
    let mag = 10f32.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag)
}

/// The ruler scrub slider: a strip of tick marks that moves under a fixed yellow marker as you drag
/// it sideways, the value in a box on the right, and a keyframe diamond when `key` is given.
/// A mostly vertical drag scrolls the sheet instead.
pub fn ruler(ui: &mut Ui, label: &str, v: &mut f32, range: (f32, f32), fmt: &dyn Fn(f32) -> String, key: Option<KeyMark>) -> Scrub {
    let (lo, hi) = range;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), Sense::hover());
    let id = ui.scope_id().with(("ruler", label));
    let mut out = Scrub::default();
    let top = rect.top() + 24.0;
    let key_w = if key.is_some() { TOUCH } else { 0.0 };
    let val_w = 74.0;
    let strip = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right() - key_w - val_w - 8.0, top + 42.0));
    let val = Rect::from_min_size(pos2(strip.right() + 8.0, top), vec2(val_w, 42.0));
    let span = (hi - lo).max(1e-6);
    let ppu = strip.width() * 1.6 / span;

    let resp = ui.interact(strip, id, Sense::drag());
    if resp.drag_started() {
        ui.data_mut(|d| d.remove::<bool>(id));
    }
    if resp.dragged() {
        let d = resp.drag_delta();
        let axis = ui.data(|m| m.get_temp::<bool>(id));
        let horizontal = match axis {
            Some(a) => a,
            None if d.length() > 0.0 => {
                let a = d.x.abs() >= d.y.abs();
                ui.data_mut(|m| m.insert_temp(id, a));
                a
            }
            None => true,
        };
        if horizontal {
            let nv = (*v - d.x / ppu).clamp(lo, hi);
            if nv != *v {
                *v = nv;
                out.changed = true;
            }
        } else {
            ui.scroll_with_delta(vec2(0.0, d.y));
        }
    }
    let active = resp.dragged();

    let p = ui.painter();
    p.text(
        pos2(rect.left() + 2.0, rect.top() + 10.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        if active { TEXT } else { DIM },
    );
    // recessed on a sheet, still visible on the page background thanks to the outline
    p.rect_filled(strip, 10.0, Color32::from_rgb(0x1f, 0x20, 0x23));
    p.rect_stroke(strip, 10.0, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let cx = strip.center().x;
    let step = tick_step(span);
    let clip = p.with_clip_rect(strip.shrink2(vec2(4.0, 0.0)));
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    let vis = (strip.width() / 2.0 / ppu / step).ceil() as i64 + 1;
    let at = (*v / step).round() as i64;
    for k in first.max(at - vis)..=last.min(at + vis) {
        let t = k as f32 * step;
        let x = cx + (t - *v) * ppu;
        let d = ((x - cx).abs() / (strip.width() / 2.0)).min(1.0);
        let major = k.rem_euclid(5) == 0;
        let h = if major { 20.0 } else { 10.0 };
        let c = (if major { DIM } else { FAINT }).gamma_multiply(1.0 - d * 0.75);
        clip.vline(x, (strip.center().y - h / 2.0)..=(strip.center().y + h / 2.0), Stroke::new(if major { 1.6 } else { 1.2 }, c));
    }
    p.vline(cx, (strip.top() + 6.0)..=(strip.bottom() - 6.0), Stroke::new(2.5, YELLOW));
    p.add(Shape::convex_polygon(
        vec![pos2(cx - 5.0, strip.top() + 3.0), pos2(cx + 5.0, strip.top() + 3.0), pos2(cx, strip.top() + 9.0)],
        YELLOW,
        Stroke::NONE,
    ));

    p.rect_filled(val, 10.0, CONTROL);
    p.text(val.center(), Align2::CENTER_CENTER, fmt(*v), FontId::proportional(15.0), if active { YELLOW } else { TEXT });

    if let Some(mark) = key {
        let kr = Rect::from_min_size(pos2(val.right(), top - 1.0), vec2(TOUCH, TOUCH));
        let kresp = ui.interact(kr, id.with("key"), Sense::click());
        let c = kr.center();
        let pts = diamond_pts(c, 8.0);
        let shape = match mark {
            KeyMark::Here => Shape::convex_polygon(pts, YELLOW, Stroke::new(1.0, YELLOW)),
            KeyMark::Elsewhere => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(2.0, YELLOW)),
            KeyMark::None => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.6, FAINT)),
        };
        ui.painter().add(shape);
        out.key = kresp.clicked();
    }
    out
}

/// Two decimals.
pub fn f2(v: f32) -> String {
    format!("{v:.2}")
}

/// Seconds with two decimals.
pub fn secs(v: f32) -> String {
    format!("{v:.2}s")
}

/// A sheet's title bar: back/close on the left, the title, and an optional action on the right.
/// Returns (left tapped, right tapped).
pub fn header(ui: &mut Ui, rect: Rect, left: Icon, title: &str, right: Option<(Icon, Color32)>) -> (bool, bool) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, BG);
    let back = icon_at(
        ui,
        Rect::from_min_size(pos2(rect.left() + 6.0, rect.center().y - 22.0), Vec2::splat(TOUCH)),
        ui.scope_id().with("hdr_l"),
        left,
        TEXT,
        true,
    );
    ui.painter().text(pos2(rect.left() + 60.0, rect.center().y), Align2::LEFT_CENTER, title, FontId::proportional(18.0), TEXT);
    let right_clicked = right.is_some_and(|(icon, c)| {
        icon_at(
            ui,
            Rect::from_min_size(pos2(rect.right() - 50.0, rect.center().y - 22.0), Vec2::splat(TOUCH)),
            ui.scope_id().with("hdr_r"),
            icon,
            c,
            true,
        )
        .clicked()
    });
    (back.clicked(), right_clicked)
}

/// A child `Ui` laid out top-down inside `rect`, not taking space in `ui`.
pub fn child(ui: &mut Ui, rect: Rect) -> Ui {
    ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)))
}
