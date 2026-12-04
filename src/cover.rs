//! Still cover images for social posts, drawn with the same look as the video.

use crate::render::{
    EDITOR_BG, ERR, FS, Font, UI_ACCENT, UI_DIM, UI_EDGE, UI_FG, badge, draw_chars, fill, fill_path, radial, rrect, squiggle, stroke_path,
    text,
};
use crate::timeline::{Timeline, color};
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, GradientStop, Pixmap, Rect, Transform};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Size {
    Story,
    Square,
    Portrait,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Story, Size::Square, Size::Portrait];

    pub fn dims(self) -> (f32, f32) {
        match self {
            Size::Story => (1080.0, 1920.0),
            Size::Square => (1080.0, 1080.0),
            Size::Portrait => (1080.0, 1350.0),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Size::Story => "9:16  TikTok · Reels · Shorts",
            Size::Square => "1:1  Instagram feed",
            Size::Portrait => "4:5  Instagram portrait",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Size::Story => "9x16",
            Size::Square => "1x1",
            Size::Portrait => "4x5",
        }
    }

    /// Vertical band that must hold the content. TikTok's grid crops 9:16 covers to the middle 3:4.
    fn safe(self) -> (f32, f32) {
        match self {
            Size::Story => (250.0, 1670.0),
            Size::Square => (60.0, 1020.0),
            Size::Portrait => (70.0, 1280.0),
        }
    }

    fn code_lines(self) -> usize {
        match self {
            Size::Story => 7,
            Size::Square => 4,
            Size::Portrait => 5,
        }
    }
}

#[derive(Clone, PartialEq, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub title: String,
    pub artist: String,
    pub hook: String,
    /// 1-based code line to feature; 0 picks one automatically.
    pub line: usize,
    pub handle: String,
    pub file_name: String,
}

impl Spec {
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.title.chars().chain(self.artist.chars()).chain(self.hook.chars()).chain(self.handle.chars())
    }
}

/// The chorus (first repeated line) if there is one, else the first `if`, else the first line.
pub fn auto_line(tl: &Timeline) -> usize {
    if let Some(&(l, _)) = tl.echoes.first() {
        return l;
    }
    let line_text = |i: usize| tl.text[tl.lines[i].start..tl.lines[i].start + tl.lines[i].len].iter().collect::<String>();
    (0..tl.lines.len()).find(|&i| line_text(i).trim_start().starts_with("if")).unwrap_or(0)
}

fn wrap(s: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split_whitespace() {
        match out.last_mut() {
            Some(l) if l.chars().count() + 1 + w.chars().count() <= max => {
                l.push(' ');
                l.push_str(w);
            }
            _ => out.push(w.to_string()),
        }
    }
    out
}

/// Biggest size (relative to the code font) at which `s` fits in `lines` lines of `width` px.
fn fit(font: &Font, s: &str, width: f32, start: f32, lines: usize) -> (f32, Vec<String>) {
    let mut size = start;
    loop {
        let max = (width / (font.cw * size)).floor().max(1.0) as usize;
        let wrapped = wrap(s, max);
        if (wrapped.len() <= lines && wrapped.iter().all(|l| l.chars().count() <= max)) || size < 0.3 {
            return (size, wrapped);
        }
        size *= 0.92;
    }
}

/// Renders one cover. `scale` 1.0 = full size; smaller for previews.
pub fn render(font: &Font, tl: &Timeline, spec: &Spec, size: Size, scale: f32) -> Pixmap {
    let (w, h) = size.dims();
    let mut pix = Pixmap::new((w * scale).round() as u32, (h * scale).round() as u32).unwrap();
    let ts = Transform::from_scale(scale, scale);
    let pad = 64.0;

    backdrop(&mut pix, w, h, ts);

    // measure everything first so the block can be centred in the safe band
    let title = if spec.title.trim().is_empty() { "untitled.song" } else { spec.title.trim() };
    let (title_size, title_lines) = fit(font, title, w - pad * 2.0, 1.3, 2);
    let title_lh = FS * title_size * 1.25;
    let label_h = FS * 0.42 * 1.6;
    let artist_h = if spec.artist.trim().is_empty() { 0.0 } else { FS * 0.55 * 1.6 };
    let head_h = label_h + title_lines.len() as f32 * title_lh + artist_h;

    let featured = if spec.line > 0 { (spec.line - 1).min(tl.lines.len() - 1) } else { auto_line(tl) };
    // one line of context above, unless it is blank
    let above = featured > 0 && tl.lines[featured - 1].len > 0;
    let max_cols = 34usize;
    let card_w = w - pad * 2.0;
    let gut = font.cw * 0.42 * 3.2;
    let tab_h = 72.0;
    let (hook_size, hook_lines) =
        if spec.hook.trim().is_empty() { (0.0, vec![]) } else { fit(font, spec.hook.trim(), w - pad * 2.0, 0.6, 2) };
    let hook_h = hook_lines.len() as f32 * FS * hook_size * 1.4;
    let handle_h = if spec.handle.is_empty() { 0.0 } else { FS * 0.5 * 1.6 };
    let gap = 56.0;
    let (s0, s1) = size.safe();

    // drop code lines until everything fits the safe band
    let mut n = size.code_lines().min(tl.lines.len());
    let (first, cs, clh, card_h, total) = loop {
        let first = featured.saturating_sub(above as usize).min(tl.lines.len() - n);
        let widest = (first..first + n).map(|i| tl.lines[i].len.min(max_cols)).max().unwrap_or(1).max(12);
        let cs = ((card_w - 60.0 - gut) / (widest as f32 * font.cw)).min(0.8);
        let clh = FS * cs * 2.0;
        let card_h = tab_h + 34.0 + n as f32 * clh + 30.0;
        let total = head_h + gap + card_h + if hook_h > 0.0 { gap * 0.8 + hook_h } else { 0.0 } + gap * 0.8 + handle_h;
        if total <= s1 - s0 || n <= 2 {
            break (first, cs, clh, card_h, total);
        }
        n -= 1;
    };
    let mut y = s0 + ((s1 - s0) - total).max(0.0) / 2.0;

    // heading
    text(&mut pix, font, "// now playing", pad, y + label_h / 2.0, 0.42, color::COM, 0.9, ts);
    y += label_h;
    for l in &title_lines {
        text(&mut pix, font, l, pad, y + title_lh / 2.0, title_size, (0xff, 0xff, 0xff), 1.0, ts);
        y += title_lh;
    }
    if artist_h > 0.0 {
        text(&mut pix, font, spec.artist.trim(), pad, y + artist_h / 2.0, 0.55, UI_ACCENT, 1.0, ts);
        y += artist_h;
    }
    y += gap;

    // editor card
    let x = pad;
    fill_path(&mut pix, rrect(x + 10.0, y + 18.0, card_w, card_h, 22.0), (0, 0, 0), 0.6, ts);
    fill_path(&mut pix, rrect(x, y, card_w, card_h, 22.0), EDITOR_BG, 0.97, ts);
    let file = if spec.file_name.trim().is_empty() { "lyrics.js" } else { spec.file_name.trim() };
    let (code, code_col) = badge(file);
    let mid = y + tab_h / 2.0;
    for (k, c) in [(0xff, 0x5f, 0x57), (0xfe, 0xbc, 0x2e), (0x28, 0xc8, 0x40)].into_iter().enumerate() {
        fill_path(&mut pix, tiny_skia::PathBuilder::from_circle(x + 36.0 + k as f32 * 30.0, mid, 9.0), c, 0.9, ts);
    }
    let after = text(&mut pix, font, &code, x + 140.0, mid, 0.34, code_col, 1.0, ts);
    text(&mut pix, font, file, after + font.cw * 0.2, mid, 0.4, UI_FG, 1.0, ts);
    fill(&mut pix, x, y + tab_h, card_w, 2.0, UI_EDGE, 1.0, ts);
    stroke_path(&mut pix, rrect(x, y, card_w, card_h, 22.0), UI_EDGE, 1.0, 2.0, ts);

    let code_x = x + 30.0 + gut;
    let mut ly = y + tab_h + 34.0 + clh / 2.0;
    for i in first..first + n {
        let ln = &tl.lines[i];
        let hot = i == featured;
        let a = if hot { 1.0 } else { 0.5 };
        if hot {
            fill(&mut pix, x + 2.0, ly - clh * 0.46, card_w - 4.0, clh * 0.92, (255, 255, 255), 0.06, ts);
            fill(&mut pix, x + 2.0, ly - clh * 0.46, 6.0, clh * 0.92, UI_ACCENT, 1.0, ts);
        }
        let num: Vec<char> = format!("{:02}", i + 1).chars().collect();
        draw_chars(&mut pix, font, &num, x + 30.0, ly + FS * cs * 0.05, 0.42 * cs / 0.8, if hot { UI_FG } else { UI_DIM }, a, ts);
        let cut = ln.len > max_cols;
        let limit = if cut { max_cols - 3 } else { ln.len };
        for r in &ln.runs {
            if r.col >= limit {
                break;
            }
            let b = r.end.min(r.a + limit - r.col);
            draw_chars(&mut pix, font, &tl.text[r.a..b], code_x + r.col as f32 * font.cw * cs, ly, cs, r.color, a, ts);
        }
        if cut {
            text(&mut pix, font, "...", code_x + limit as f32 * font.cw * cs, ly, cs, color::PUNC, a, ts);
        }
        if let Some(d) = tl.diags.iter().find(|d| d.line == i && tl.col_of[d.end] <= limit) {
            let (x0, x1) = (code_x + tl.col_of[d.a] as f32 * font.cw * cs, code_x + tl.col_of[d.end] as f32 * font.cw * cs);
            stroke_path(&mut pix, squiggle(x0, x1, ly + FS * cs * 0.64), ERR, a, 3.0, ts);
        }
        if hot {
            let cx = code_x + limit.max(1) as f32 * font.cw * cs + 6.0;
            fill(&mut pix, cx, ly - FS * cs * 0.55, font.cw * cs * 0.55, FS * cs * 1.1, color::CARET, 1.0, ts);
        }
        ly += clh;
    }
    y += card_h;

    if hook_h > 0.0 {
        y += gap * 0.8;
        for l in &hook_lines {
            let lh = FS * hook_size * 1.4;
            text(&mut pix, font, l, pad, y + lh / 2.0, hook_size, color::STR, 1.0, ts);
            y += lh;
        }
    }
    if handle_h > 0.0 {
        y += gap * 0.8;
        let hw = spec.handle.chars().count() as f32 * font.cw * 0.5;
        text(&mut pix, font, &spec.handle, w - pad - hw, y + handle_h / 2.0, 0.5, (0xc7, 0xd0, 0xd6), 0.75, ts);
    }
    pix
}

#[derive(Clone, Copy, PartialEq)]
pub enum Card {
    Intro,
    Outro,
}

fn backdrop(pix: &mut Pixmap, w: f32, h: f32, ts: Transform) {
    pix.fill(Color::BLACK);
    let full = Rect::from_xywh(0.0, 0.0, w, h).unwrap();
    let glow = |cx, cy, r, c: (u8, u8, u8, u8)| {
        radial(
            cx,
            cy,
            r,
            vec![GradientStop::new(0.0, Color::from_rgba8(c.0, c.1, c.2, c.3)), GradientStop::new(1.0, Color::from_rgba8(0, 0, 0, 0))],
        )
    };
    pix.fill_rect(full, &glow(w * 0.5, h * 0.42, h * 0.75, (16, 46, 56, 170)), ts, None);
    pix.fill_rect(full, &glow(w * 0.85, h * 0.9, h * 0.5, (60, 14, 14, 90)), ts, None);
}

/// Full-frame title card for the start ("now playing") or the end ("EOF" + handle) of the video.
pub fn card(font: &Font, look: &crate::render::Look, kind: Card, scale: f32) -> Pixmap {
    let (w, h) = (crate::render::W, crate::render::H);
    let mut pix = Pixmap::new((w * scale).round() as u32, (h * scale).round() as u32).unwrap();
    let ts = Transform::from_scale(scale, scale);
    backdrop(&mut pix, w, h, ts);
    let pad = 80.0;
    let title = if look.title.trim().is_empty() { "untitled.song" } else { look.title.trim() };
    let (label, title_start) = match kind {
        Card::Intro => ("// now playing", 1.5),
        Card::Outro => ("// end of file", 1.05),
    };
    let (ts_size, lines) = fit(font, title, w - pad * 2.0, title_start, 3);
    let lh = FS * ts_size * 1.25;
    let label_h = FS * 0.48 * 1.7;
    let artist_h = if look.artist.trim().is_empty() { 0.0 } else { FS * 0.62 * 1.7 };
    let handle_h = if kind == Card::Outro && !look.watermark.is_empty() { FS * 0.85 * 2.2 } else { 0.0 };
    let total = label_h + lines.len() as f32 * lh + artist_h + handle_h;
    let mut y = h * 0.47 - total / 2.0;
    text(&mut pix, font, label, pad, y + label_h / 2.0, 0.48, color::COM, 0.95, ts);
    y += label_h;
    let mut last_end = pad;
    for l in &lines {
        last_end = text(&mut pix, font, l, pad, y + lh / 2.0, ts_size, (0xff, 0xff, 0xff), 1.0, ts);
        y += lh;
    }
    if kind == Card::Intro {
        // the cursor waiting after the title
        let ch = FS * ts_size * 1.0;
        fill(&mut pix, last_end + 14.0, y - lh / 2.0 - ch / 2.0, font.cw * ts_size * 0.5, ch, color::CARET, 1.0, ts);
    }
    if artist_h > 0.0 {
        text(&mut pix, font, look.artist.trim(), pad, y + artist_h / 2.0, 0.62, UI_ACCENT, 1.0, ts);
        y += artist_h;
    }
    if handle_h > 0.0 {
        fill(&mut pix, pad, y + 20.0, 120.0, 4.0, UI_ACCENT, 0.8, ts);
        text(&mut pix, font, &look.watermark, pad, y + handle_h / 2.0 + 20.0, 0.85, (0xe8, 0xee, 0xf2), 1.0, ts);
    }
    pix
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with: cargo test --release cover_snapshots -- --ignored
    #[test]
    #[ignore]
    fn cover_snapshots() {
        let src = crate::convert::lyrics_to_code(
            "I hope you find a quiet place to land\nYour coffee cup is cold again\nBut I was waiting by the door\nThat's the only thing I know\n\nI hope you find a quiet place to land",
        );
        let tl = crate::timeline::build(&src, 75.0, 700.0, true, 0.0, &[]);
        let spec = Spec {
            title: "December".into(),
            artist: "Neck Deep".into(),
            hook: "while (!home) { wait(); }".into(),
            line: 0,
            handle: "@ginrei".into(),
            file_name: "december.js".into(),
        };
        let mut font = Font::load().unwrap();
        font.prepare(tl.text.iter().copied().chain(spec.chars()));
        for size in Size::ALL {
            let out = std::env::temp_dir().join(format!("lyricom_cover_{}.png", size.slug()));
            render(&font, &tl, &spec, size, 1.0).save_png(&out).unwrap();
            println!("{}", out.display());
        }
    }
}
