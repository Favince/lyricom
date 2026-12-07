//! The easing editor: preset chips, the curve in a square with two draggable Bézier handles, and the
//! handles as numbers. Shared by the keyframe inspector and the layer Animation section.

use crate::theme::{CYAN, EDGE, MUTED, SILVER_DIM, STAGE, YELLOW};
use eframe::egui::{self, Color32, CursorIcon, DragValue, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use lyricom::project::Ease;

/// Largest side of the graph square.
const GRAPH_MAX: f32 = 240.0;

/// Edits `ease`. Dragging a handle or typing a number turns it into `Ease::Custom` (starting from the
/// preset's own handles). Returns true when it changed.
pub(crate) fn ease_editor(ui: &mut Ui, id: &str, ease: &mut Ease) -> bool {
    let before = *ease;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let chip = |ui: &mut Ui, label: &str, on: bool| {
            ui.add(egui::Button::new(RichText::new(label).size(11.5)).selected(on).corner_radius(10.0))
        };
        for e in Ease::ALL {
            if chip(ui, e.label(), *ease == e).clicked() {
                *ease = e;
            }
        }
        let custom = matches!(*ease, Ease::Custom(..));
        if chip(ui, "Custom", custom).on_hover_text("Drag the yellow handles to shape your own curve").clicked() && !custom {
            *ease = Ease::custom(ease.handles());
        }
    });
    ui.add_space(4.0);
    ease_graph(ui, id, ease, 20.0);

    let mut nums = ease.handles();
    let mut typed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (ylo, yhi) = Ease::CUSTOM_Y;
        for (k, name) in ["x1", "y1", "x2", "y2"].iter().enumerate() {
            let range = if k % 2 == 0 { 0.0..=1.0 } else { ylo..=yhi };
            let r = ui.add(DragValue::new(&mut nums[k]).range(range).speed(0.01).fixed_decimals(2).prefix(format!("{name} ")));
            typed |= r.changed();
        }
    });
    if typed {
        *ease = Ease::custom(nums);
    }
    before != *ease
}

/// The curve in a square with its two Bézier handles; `handle` is the side of a handle's touch area in
/// points (20 with a mouse, bigger for fingers). Dragging a handle turns `ease` into `Ease::Custom`.
/// Returns true when it changed.
pub(crate) fn ease_graph(ui: &mut Ui, id: &str, ease: &mut Ease, handle: f32) -> bool {
    let before = *ease;
    let side = ui.available_width().min(GRAPH_MAX);
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
    let frame = Rect::from_center_size(outer.center(), Vec2::splat(side));
    let graph = frame.shrink(14.0);
    let p = ui.painter();
    p.rect_filled(frame, 6.0, STAGE);

    let h = ease.handles();
    let curve: Vec<(f32, f32)> = if *ease == Ease::Hold {
        vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]
    } else {
        (0..=64).map(|i| i as f32 / 64.0).map(|u| (u, ease.sample(u))).collect()
    };
    // room for overshoot: the curve and the handles always fit
    let ys = curve.iter().map(|c| c.1).chain([h[1], h[3]]);
    let (lo, hi) = ys.fold((-0.3f32, 1.3f32), |(lo, hi), y| (lo.min(y - 0.05), hi.max(y + 0.05)));
    let to_screen = |x: f32, y: f32| pos2(graph.left() + x * graph.width(), graph.bottom() - (y - lo) / (hi - lo) * graph.height());
    let from_screen = |q: Pos2| ((q.x - graph.left()) / graph.width(), lo + (graph.bottom() - q.y) / graph.height() * (hi - lo));

    for y in [0.0, 1.0] {
        p.hline(graph.x_range(), to_screen(0.0, y).y, Stroke::new(1.0, EDGE));
    }
    for x in [0.0, 1.0] {
        p.vline(to_screen(x, 0.0).x, graph.y_range(), Stroke::new(1.0, EDGE));
    }
    p.add(Shape::line(curve.iter().map(|&(x, y)| to_screen(x, y)).collect(), Stroke::new(2.0, CYAN)));

    // handles: dim when the curve is a preset they only approximate
    let exact = !matches!(*ease, Ease::Hold | Ease::Bounce | Ease::Elastic);
    let mut next = h;
    for (k, anchor) in [(0usize, (0.0, 0.0)), (1, (1.0, 1.0))] {
        let at = to_screen(h[k * 2], h[k * 2 + 1]);
        let resp =
            ui.interact(Rect::from_center_size(at, Vec2::splat(handle)), ui.make_persistent_id((id, "ease_handle", k)), Sense::drag());
        if let Some(q) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            let (x, y) = from_screen(q);
            next[k * 2] = x;
            next[k * 2 + 1] = y;
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        let color = if exact { YELLOW } else { MUTED };
        let p = ui.painter();
        p.line_segment([to_screen(anchor.0, anchor.1), at], Stroke::new(1.0, if exact { SILVER_DIM } else { MUTED }));
        let r = (5.5 * handle / 20.0).min(9.0);
        p.circle(at, if resp.hovered() || resp.dragged() { r + 1.5 } else { r }, color, Stroke::new(1.5, Color32::BLACK));
    }
    if next != h {
        *ease = Ease::custom(next);
    }
    before != *ease
}
