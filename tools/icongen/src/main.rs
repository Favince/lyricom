//! Regenerates the Lyricom app icon.
//! Usage: cargo run --release -- <output-dir>   (default: assets/icon)
use std::{env, fs, path::PathBuf};
use tiny_skia::*;

const CYAN: (u8, u8, u8) = (0x22, 0xd3, 0xee);
const RED: (u8, u8, u8) = (0xff, 0x2a, 0x2a);

fn paint(c: (u8, u8, u8), a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c.0, c.1, c.2, (a * 255.0).round() as u8));
    p.anti_alias = true;
    p
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let k = 0.552_284_8 * r;
    let (x2, y2) = (x + w, y + h);
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x2 - r, y);
    b.cubic_to(x2 - r + k, y, x2, y + r - k, x2, y + r);
    b.line_to(x2, y2 - r);
    b.cubic_to(x2, y2 - r + k, x2 - r + k, y2, x2 - r, y2);
    b.line_to(x + r, y2);
    b.cubic_to(x + r - k, y2, x, y2 - r + k, x, y2 - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
    b.finish().unwrap()
}

/// Left brace in unit coords; `mirror` gives the right brace.
fn brace(n: f32, mirror: bool) -> Path {
    let f = |x: f32, y: f32| {
        let x = if mirror { 1.0 - x } else { x };
        (x * n, y * n)
    };
    let mut b = PathBuilder::new();
    let p = f(0.355, 0.215);
    b.move_to(p.0, p.1);
    let (c1, c2, e) = (f(0.30, 0.215), f(0.295, 0.27), f(0.295, 0.33));
    b.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
    let l = f(0.295, 0.415);
    b.line_to(l.0, l.1);
    let (c1, c2, e) = (f(0.295, 0.46), f(0.265, 0.495), f(0.20, 0.50));
    b.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
    let (c1, c2, e) = (f(0.265, 0.505), f(0.295, 0.54), f(0.295, 0.585));
    b.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
    let l = f(0.295, 0.67);
    b.line_to(l.0, l.1);
    let (c1, c2, e) = (f(0.295, 0.73), f(0.30, 0.785), f(0.355, 0.785));
    b.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
    b.finish().unwrap()
}

fn stroke(w: f32) -> Stroke {
    Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

fn render(size: u32) -> Pixmap {
    let n = size as f32;
    let mut pm = Pixmap::new(size, size).unwrap();
    let id = Transform::identity();

    // Tile
    let tile = rounded_rect(0.0, 0.0, n, n, n * 0.22);
    let mut p = Paint::default();
    p.shader = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(0.0, n),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(0x0f, 0x1a, 0x1f, 255)),
            GradientStop::new(1.0, Color::from_rgba8(0x06, 0x09, 0x0b, 255)),
        ],
        SpreadMode::Pad,
        id,
    )
    .unwrap();
    p.anti_alias = true;
    pm.fill_path(&tile, &p, FillRule::Winding, id, None);

    // Inner border
    let bw = (n / 128.0).max(1.0);
    let inset = bw * 0.5;
    let border = rounded_rect(inset, inset, n - bw, n - bw, n * 0.22 - inset);
    pm.stroke_path(&border, &paint(CYAN, 0.28), &stroke(bw), id, None);

    // Stroke weight: thicker at small sizes
    let rel = if size <= 32 { 0.115 } else if size <= 64 { 0.092 } else { 0.078 };
    let w = n * rel;

    let (l, r) = (brace(n, false), brace(n, true));
    // Glow
    for (mult, a) in [(3.0, 0.025), (2.6, 0.03), (2.2, 0.035), (1.8, 0.045), (1.4, 0.06)] {
        for b in [&l, &r] {
            pm.stroke_path(b, &paint(CYAN, a), &stroke(w * mult), id, None);
        }
    }
    // Braces
    for b in [&l, &r] {
        pm.stroke_path(b, &paint(CYAN, 1.0), &stroke(w), id, None);
    }

    // Caret
    let cw = n * if size <= 32 { 0.105 } else { 0.085 };
    let ch = n * 0.30;
    let caret = rounded_rect((n - cw) / 2.0, (n - ch) / 2.0, cw, ch, cw * 0.18);
    let gl = cw * 0.5;
    let glow = rounded_rect((n - cw) / 2.0 - gl, (n - ch) / 2.0 - gl, cw + 2.0 * gl, ch + 2.0 * gl, cw * 0.6);
    pm.fill_path(&glow, &paint(RED, 0.05), FillRule::Winding, id, None);
    pm.fill_path(&caret, &paint(RED, 1.0), FillRule::Winding, id, None);
    pm
}

fn main() {
    let out = PathBuf::from(env::args().nth(1).unwrap_or_else(|| "assets/icon".into()));
    fs::create_dir_all(&out).unwrap();
    let mut ico_entries: Vec<(u32, Vec<u8>)> = Vec::new();
    for size in [16u32, 32, 48, 64, 128, 256, 512] {
        let png = render(size).encode_png().unwrap();
        fs::write(out.join(format!("lyricom-{size}.png")), &png).unwrap();
        if size <= 256 {
            ico_entries.push((size, png));
        }
    }
    let mut ico = vec![0, 0, 1, 0];
    ico.extend((ico_entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * ico_entries.len() as u32;
    for (size, png) in &ico_entries {
        let d = if *size >= 256 { 0 } else { *size as u8 };
        ico.extend([d, d, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &ico_entries {
        ico.extend(png);
    }
    fs::write(out.join("lyricom.ico"), ico).unwrap();
}
