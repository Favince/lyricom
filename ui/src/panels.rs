//! Panel contents: the library tabs (Media, Lyrics, Text, Effects, Camera, Cover), the player,
//! the context-sensitive inspector and the export dialog with its render queue.

use super::mobile::widgets::{Icon, paint_icon};
use super::preview::Quality;
use super::queue::Status;
use super::theme::*;
use super::timeline::MediaClip;
use super::{State, Tab, fmt_time, sync};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};
use lyricom::convert::{parse_stamp, strip_stamp};
use lyricom::cover;
use lyricom::export::Format;
use lyricom::project::{
    CamMove, Effects, Hit, LineFx, LineTransition, MAX_OFFSET_S, PULSE_BPM_RANGE, Param, Preset, SongClip, TextAnim, Transition,
};
use lyricom::render::{Scene, Stepper, Surface};
use std::sync::Arc;
use std::sync::atomic::Ordering;

const EFFECT_PARAMS: [Param; 17] = [
    Param::Glow,
    Param::Bloom,
    Param::Grain,
    Param::Chroma,
    Param::Scanlines,
    Param::Vignette,
    Param::LightLeak,
    Param::Contrast,
    Param::Saturation,
    Param::Warmth,
    Param::Glitch,
    Param::BeatPulse,
    Param::Vhs,
    Param::Datamosh,
    Param::Glass,
    Param::Shake,
    Param::Pulse,
];

/// Animatable values as the Animation tab groups them.
const PARAM_GROUPS: [(&str, &[Param]); 8] = [
    ("Camera", &[Param::Motion, Param::Depth]),
    ("Photos", &[Param::PhotoStrength]),
    ("Light", &[Param::Glow, Param::Bloom, Param::LightLeak, Param::Vignette]),
    ("Texture", &[Param::Grain, Param::Chroma, Param::Scanlines, Param::Glitch]),
    ("Distort", &[Param::Vhs, Param::Datamosh, Param::Glass]),
    ("Grade", &[Param::Contrast, Param::Saturation, Param::Warmth]),
    ("Motion", &[Param::Shake, Param::Pulse]),
    ("Beat sync", &[Param::BeatPulse]),
];

/// Emphasis colour swatches, the same as the phone's.
const EMPHASIS: [[u8; 3]; 6] = [[255, 92, 92], [245, 197, 66], [34, 211, 238], [139, 108, 224], [72, 216, 150], [255, 255, 255]];

/// Renderer scale of the preset thumbnails (1080 px wide at 1.0).
const PRESET_THUMB_SCALE: f32 = 0.16;

/// A drop-down of text animators. `None` (offered when `default` names the project's choice) means
/// "use the project default". Returns true when the choice changed.
fn text_anim_combo(ui: &mut Ui, id: &str, anim: &mut Option<TextAnim>, default: Option<TextAnim>) -> bool {
    let name = |a: Option<TextAnim>| match (a, default) {
        (Some(a), _) => a.label().to_string(),
        (None, d) => format!("Project ({})", d.unwrap_or_default().label()),
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(name(*anim)).show_ui(ui, |ui| {
        let options = default.map(|_| None).into_iter().chain(TextAnim::ALL.map(Some));
        for a in options {
            changed |= ui.selectable_value(anim, a, name(a)).changed();
        }
    });
    changed
}

/// Style and length of a line transition. Returns (changed, a discrete choice was made).
fn transition_rows(ui: &mut Ui, id: &str, tr: &mut Transition) -> (bool, bool) {
    let before = *tr;
    let mut discrete = false;
    row(ui, "Style", |ui| {
        egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(tr.kind.label()).show_ui(ui, |ui| {
            for k in LineTransition::ALL {
                discrete |= ui.selectable_value(&mut tr.kind, k, k.label()).changed();
            }
        });
    });
    let (lo, hi) = Transition::SECS_RANGE;
    ui.add_enabled_ui(tr.kind != LineTransition::None, |ui| {
        row(ui, "Duration", |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 72.0).max(40.0);
            ui.add(egui::Slider::new(&mut tr.secs, lo..=hi).fixed_decimals(2).suffix(" s").clamping(egui::SliderClamping::Edits))
        });
    });
    (*tr != before, discrete)
}

fn full_width(ui: &mut Ui, b: egui::Button) -> egui::Response {
    ui.add_sized([ui.available_width(), 28.0], b)
}

fn seconds(ui: &mut Ui, label: &str, value: &mut f64, lo: f64, hi: f64) -> bool {
    row(ui, label, |ui| ui.add(egui::DragValue::new(value).range(lo..=hi).speed(0.02).fixed_decimals(2).suffix(" s")).changed())
}

/// A slider across the whole width, its value box at the right end.
fn slider_line(ui: &mut Ui, slider: egui::Slider) -> egui::Response {
    ui.scope(|ui| {
        let w = ui.available_width() - 64.0 - ui.spacing().item_spacing.x;
        ui.spacing_mut().slider_width = w.max(40.0);
        ui.spacing_mut().interact_size.x = 64.0;
        let r = ui.add(slider);
        ui.add_space(4.0);
        r
    })
    .inner
}

/// A dim label over a full-width slider.
fn labeled_slider(ui: &mut Ui, label: &str, slider: egui::Slider) -> egui::Response {
    ui.label(RichText::new(label).color(SILVER_DIM));
    slider_line(ui, slider)
}

/// Buttons sharing a row evenly. Returns which one was clicked.
fn buttons(ui: &mut Ui, items: Vec<(egui::Button<'_>, bool)>) -> Option<usize> {
    let n = items.len().max(1) as f32;
    ui.horizontal(|ui| {
        let w = (ui.available_width() - ui.spacing().item_spacing.x * (n - 1.0)) / n;
        let mut clicked = None;
        for (k, (b, on)) in items.into_iter().enumerate() {
            if ui.add_enabled(on, b.min_size(Vec2::new(w, 28.0))).clicked() {
                clicked = Some(k);
            }
        }
        clicked
    })
    .inner
}

/// Two buttons sharing a row.
fn pair(ui: &mut Ui, a: egui::Button<'_>, a_on: bool, b: egui::Button<'_>, b_on: bool) -> (bool, bool) {
    let k = buttons(ui, vec![(a, a_on), (b, b_on)]);
    (k == Some(0), k == Some(1))
}

/// A button with a line icon before its text.
fn icon_text(ui: &mut Ui, icon: Icon, text: &str, size: Vec2, primary_tone: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, ink) = match (primary_tone, enabled) {
        (_, false) => (FIELD.gamma_multiply(0.6), MUTED),
        (true, _) => (if resp.hovered() { CYAN.gamma_multiply(0.88) } else { CYAN }, INK),
        (false, _) => (if resp.hovered() { EDGE } else { FIELD }, if resp.hovered() { Color32::WHITE } else { SILVER }),
    };
    let p = ui.painter();
    p.rect_filled(rect, 6.0, fill);
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(13.0), ink);
    let w = galley.size().x + 22.0;
    let x0 = rect.center().x - w / 2.0;
    paint_icon(p, Rect::from_center_size(pos2(x0 + 7.0, rect.center().y), Vec2::splat(15.0)), icon, ink);
    p.galley(pos2(x0 + 22.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    resp
}

/// Downscales a premultiplied RGBA photo for a thumbnail.
fn thumb_image(pix: &tiny_skia::Pixmap, max: u32) -> egui::ColorImage {
    let (w, h) = (pix.width(), pix.height());
    let s = (max as f32 / w.max(h) as f32).min(1.0);
    let (tw, th) = (((w as f32 * s).round() as u32).max(1), ((h as f32 * s).round() as u32).max(1));
    let data = pix.data();
    let mut out = Vec::with_capacity((tw * th * 4) as usize);
    for y in 0..th {
        for x in 0..tw {
            // average a 2 x 2 block around the sample to soften the downscale
            let mut acc = [0u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let sx = ((x * 2 + dx) * w / (tw * 2)).min(w - 1);
                let sy = ((y * 2 + dy) * h / (th * 2)).min(h - 1);
                let i = ((sy * w + sx) * 4) as usize;
                for c in 0..4 {
                    acc[c] += u32::from(data[i + c]);
                }
            }
            out.extend(acc.iter().map(|v| (v / 4) as u8));
        }
    }
    egui::ColorImage::from_rgba_premultiplied([tw as usize, th as usize], &out)
}

impl State {
    /// Slider + diamond for an animatable value.
    fn param_row(&mut self, ui: &mut Ui, p: Param) {
        let (lo, hi) = p.range();
        let mut v = self.value_at(p);
        let mark = self.key_mark(p);
        ui.horizontal(|ui| {
            let picked = self.last_param == Some(p);
            ui.label(RichText::new(p.label()).color(if picked { SILVER } else { SILVER_DIM }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if key_button(ui, mark).clicked() {
                    self.toggle_key(p);
                    self.last_param = Some(p);
                }
            });
        });
        // egui's default clamping re-rounds the value every frame, which would write a key
        // whenever an animated value sits between keys; Edits only touches what the user changes
        let r = slider_line(ui, egui::Slider::new(&mut v, lo..=hi).fixed_decimals(2).clamping(egui::SliderClamping::Edits));
        if r.changed() {
            self.set_value(p, v);
        }
        if r.changed() || r.drag_started() {
            self.last_param = Some(p);
        }
    }

    // ---- thumbnails ----

    /// Builds the photo thumbnails again when the loaded photos changed.
    fn update_photo_thumbs(&mut self) {
        let key = Arc::as_ptr(&self.media) as usize;
        if self.photo_thumbs.0 == key {
            return;
        }
        let mut thumbs = vec![None; self.project.photos.len()];
        for (pix, &i) in self.media.photos.iter().zip(&self.media.photo_indices) {
            if let Some(slot) = thumbs.get_mut(i) {
                *slot = Some(self.ctx.load_texture(format!("photo_thumb_{i}"), thumb_image(pix, 240), egui::TextureOptions::LINEAR));
            }
        }
        self.photo_thumbs = (key, thumbs);
    }

    /// Thumbnail of photo `i`, once loaded.
    pub(crate) fn photo_thumb(&mut self, i: usize) -> Option<(egui::TextureId, [usize; 2])> {
        self.update_photo_thumbs();
        self.photo_thumbs.1.get(i)?.as_ref().map(|t| (t.id(), t.size()))
    }

    /// Draws each preset with the real renderer at a small scale, at a moment where the code is
    /// on screen. Redrawn only when the lyrics or photos change.
    fn update_preset_thumbs(&mut self) {
        let key = Arc::as_ptr(&self.tl) as usize ^ (Arc::as_ptr(&self.media) as usize).rotate_left(17);
        if self.preset_thumbs.0 == key && self.preset_thumbs.1.len() == Preset::ALL.len() {
            return;
        }
        let Some(font) = self.font.clone() else { return };
        let (start, end) = self.span();
        // past the intro card, with a good part of the lyrics typed
        let t = self.tl.cues.get(self.tl.cues.len() * 2 / 3).map_or(start + (end - start) * 0.5, |&i| self.tl.line_starts[i] + 1200.0);
        let t = t.clamp(start, end);
        let r = self.project.resolve(t);
        let video_start = self.project.video_start(&self.tl);
        let mut thumbs = Vec::new();
        let mut surface = Surface::new(PRESET_THUMB_SCALE);
        for p in Preset::ALL {
            let fx = Effects::preset(p);
            let scene = Scene {
                tl: &self.tl,
                look: &r.look,
                fx: &fx,
                lines: &self.project.lines,
                beats: &self.beats,
                media: &self.media,
                photo_clips: Some((&self.project.photo_clips, video_start)),
                layers: &[],
            };
            let mut stepper = Stepper::default();
            stepper.settle(&font, &scene, t, r.cam);
            let params = stepper.step(&font, &scene, t, 0.0, false, r.cam, 0.0);
            surface.draw(&font, &scene, &params);
            let f = &surface.frame;
            let img = egui::ColorImage::from_rgba_premultiplied([f.width() as usize, f.height() as usize], f.data());
            thumbs.push(Some(self.ctx.load_texture(format!("preset_{}", p.label()), img, egui::TextureOptions::LINEAR)));
        }
        self.preset_thumbs = (key, thumbs);
    }

    // ---- Media ----

    pub fn panel_media(&mut self, ui: &mut Ui) {
        caption(ui, "SONG");
        let name = self.project.song.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                ui.painter().rect_filled(r, 8.0, if name.is_some() { CYAN_DIM } else { FIELD });
                paint_icon(ui.painter(), r.shrink(10.0), Icon::Music, if name.is_some() { CYAN } else { MUTED });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let label = name.as_deref().unwrap_or("No song yet");
                    ui.add(egui::Label::new(RichText::new(label).strong().color(Color32::WHITE)).truncate()).on_hover_text(label);
                    if let Some(song) = self.song_info() {
                        let text = format!("{}  \u{00b7}  {} beats", fmt_time(song.duration_s * 1000.0), song.onsets.len());
                        ui.label(RichText::new(text).size(11.5).color(SILVER_DIM));
                    } else if self.analyzing.is_some() {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                            ui.label(RichText::new("Analyzing audio").size(11.5).color(SILVER_DIM));
                        });
                    } else {
                        ui.label(RichText::new("MP3, M4A, WAV or a video's sound").size(11.5).color(SILVER_DIM));
                    }
                });
            });
            ui.add_space(6.0);
            let import = if name.is_some() { egui::Button::new("Replace") } else { primary("Import song") };
            let (replace, timing) = pair(ui, import, self.picking.is_none(), egui::Button::new("Audio timing"), self.song_info().is_some());
            if replace {
                self.import_song();
            }
            if timing {
                self.select_media(MediaClip::Audio);
            }
            if let Some(duration) = self.song_info().map(|s| s.duration_s.min(MAX_OFFSET_S)).filter(|&s| s > 0.0) {
                egui::CollapsingHeader::new(RichText::new("Audio tools").color(SILVER)).id_salt("media_audio_tools").show(ui, |ui| {
                    self.audio_trim(ui, duration);
                    ui.add_space(6.0);
                    self.audio_tools(ui);
                });
            }
        });

        ui.add_space(14.0);
        let n = self.project.photos.len();
        ui.horizontal(|ui| {
            caption(ui, &format!("PHOTOS  {n}"));
            if self.photos_loading {
                ui.add(egui::Spinner::new().size(12.0).color(CYAN));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(self.picking.is_none(), egui::Button::new("+ Add")).clicked() {
                    self.add_photos();
                }
                if n > 0 && ui.button("Clear").on_hover_text("Remove all photos").clicked() {
                    self.project.photos.clear();
                    self.project.photo_clips.clear();
                    self.sel_media = None;
                    self.discrete = true;
                }
            });
        });
        ui.add_space(2.0);
        if n == 0 {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::click());
            let hovered = resp.hovered();
            let p = ui.painter();
            p.rect_filled(r, 8.0, if hovered { FIELD } else { BAR });
            p.rect_stroke(r, 8.0, Stroke::new(1.0, if hovered { CYAN_DEEP } else { EDGE }), egui::StrokeKind::Inside);
            paint_icon(p, Rect::from_center_size(r.center() - vec2(0.0, 12.0), Vec2::splat(24.0)), Icon::Image, SILVER_DIM);
            p.text(r.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Add photos", FontId::proportional(13.0), SILVER);
            if resp.clicked() {
                self.add_photos();
            }
            ui.add_space(4.0);
            hint(ui, "Photos appear one at a time behind the code, spread across the song.");
            return;
        }

        let gap = 6.0;
        let w = ui.available_width();
        let cols = ((w + gap) / (76.0 + gap)).floor().max(2.0) as usize;
        let tile = (w - gap * (cols - 1) as f32) / cols as f32;
        let (mut remove, mut swap, mut select) = (None, None, None);
        for start in (0..n).step_by(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for i in start..(start + cols).min(n) {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(tile), Sense::click());
                    let thumb = self.photo_thumb(i);
                    let p = ui.painter();
                    match thumb {
                        Some((id, size)) => {
                            egui::Image::new(egui::load::SizedTexture::new(id, r.size()))
                                .uv(cover_uv(size, 1.0))
                                .corner_radius(6.0)
                                .paint_at(ui, r);
                        }
                        None => {
                            p.rect_filled(r, 6.0, FIELD);
                            paint_icon(p, Rect::from_center_size(r.center(), Vec2::splat(22.0)), Icon::Image, MUTED);
                        }
                    }
                    let p = ui.painter();
                    let badge = Rect::from_min_size(r.min + vec2(5.0, 5.0), vec2(20.0, 16.0));
                    p.rect_filled(badge, 4.0, Color32::from_black_alpha(170));
                    p.text(badge.center(), Align2::CENTER_CENTER, (i + 1).to_string(), FontId::proportional(10.5), SILVER);
                    if self.project.photo_clips.contains_key(&i) {
                        let c = pos2(r.right() - 11.0, r.top() + 13.0);
                        p.circle_filled(c, 7.0, Color32::from_black_alpha(170));
                        paint_icon(p, Rect::from_center_size(c, Vec2::splat(11.0)), Icon::Clock, CYAN);
                    }
                    let selected = self.sel_media == Some(MediaClip::Photo(i));
                    if selected {
                        p.rect_stroke(r, 6.0, Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
                    }
                    let hovered = ui.rect_contains_pointer(r);
                    if hovered && !selected {
                        p.rect_stroke(r, 6.0, Stroke::new(1.0, SILVER_DIM), egui::StrokeKind::Inside);
                    }
                    if hovered {
                        // move / remove buttons along the bottom edge
                        let bar = Rect::from_min_max(pos2(r.left() + 4.0, r.bottom() - 24.0), pos2(r.right() - 4.0, r.bottom() - 4.0));
                        let small = [
                            (Icon::ChevronLeft, i > 0, "Move earlier"),
                            (Icon::ChevronRight, i + 1 < n, "Move later"),
                            (Icon::Trash, true, "Remove"),
                        ];
                        for (k, (icon, on, tip)) in small.into_iter().enumerate() {
                            let b = Rect::from_min_size(pos2(bar.left() + k as f32 * 22.0, bar.top()), Vec2::splat(20.0));
                            let br =
                                ui.interact(b, ui.scope_id().with(("photo_btn", i, k)), if on { Sense::click() } else { Sense::hover() });
                            let p = ui.painter();
                            p.rect_filled(b, 4.0, Color32::from_black_alpha(if br.hovered() && on { 230 } else { 180 }));
                            paint_icon(
                                p,
                                b.shrink(4.0),
                                icon,
                                if !on {
                                    MUTED
                                } else if br.hovered() {
                                    Color32::WHITE
                                } else {
                                    SILVER
                                },
                            );
                            if br.on_hover_text(tip).clicked() {
                                match k {
                                    0 => swap = Some((i, i - 1)),
                                    1 => swap = Some((i, i + 1)),
                                    _ => remove = Some(i),
                                }
                            }
                        }
                    }
                    let name = self.project.photos[i].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    if resp.on_hover_text(format!("{name}\nClick to set its timing")).clicked() && remove.is_none() && swap.is_none() {
                        select = Some(i);
                    }
                }
            });
        }
        if let Some(i) = remove {
            self.remove_photo(i);
        } else if let Some((a, b)) = swap {
            self.project.photos.swap(a, b);
            let ca = self.project.photo_clips.remove(&a);
            let cb = self.project.photo_clips.remove(&b);
            self.project.photo_clips.extend(ca.map(|c| (b, c)));
            self.project.photo_clips.extend(cb.map(|c| (a, c)));
            self.sel_media = None;
            self.discrete = true;
        } else if let Some(i) = select {
            self.select_media(MediaClip::Photo(i));
        }
        ui.add_space(6.0);
        if switch(ui, "Black & white", &mut self.project.photo_gray) {
            self.discrete = true;
        }
        hint(ui, "Click a photo to set its timing in the Inspector.");
    }

    /// Removes photo `i`; later photos keep their own timing.
    pub fn remove_photo(&mut self, i: usize) {
        if i >= self.project.photos.len() {
            return;
        }
        self.project.photos.remove(i);
        self.project.layers.retain_mut(|layer| {
            if let lyricom::overlay::Content::Photo(index) = &mut layer.content {
                if *index == i {
                    return false;
                }
                *index -= usize::from(*index > i);
            }
            true
        });
        self.project.photo_clips = std::mem::take(&mut self.project.photo_clips)
            .into_iter()
            .filter_map(|(j, clip)| if j == i { None } else { Some((j - usize::from(j > i), clip)) })
            .collect();
        self.sel_media = None;
        self.discrete = true;
    }

    // ---- Lyrics ----

    pub fn panel_lyrics(&mut self, ui: &mut Ui) {
        let idle = self.tap.is_none();
        ui.horizontal(|ui| {
            let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            if icon_text(ui, Icon::File, "Import", vec2(w, 28.0), false, idle && self.picking.is_none())
                .on_hover_text("Replace the lyrics with a .txt or .lrc file")
                .clicked()
            {
                self.import_lyrics();
            }
            if icon_text(ui, Icon::Code, "Lyrics \u{2192} code", vec2(w, 28.0), true, idle)
                .on_hover_text("Convert plain lyrics to the code style")
                .clicked()
            {
                self.lyrics_to_code();
            }
        });
        ui.add_space(4.0);
        let sync_h = if self.lyrics_match.is_some() {
            250.0
        } else if self.auto_tab {
            200.0
        } else {
            170.0
        } + self.autosync_height();
        let editor_h = (ui.available_height() - sync_h).clamp(120.0, 2000.0);
        egui::Frame::new().fill(STAGE).stroke(Stroke::new(1.0, EDGE)).corner_radius(6.0).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("lyric_source")
                .max_height(editor_h)
                .min_scrolled_height(editor_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.project.src)
                            .code_editor()
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::same(8))
                            .desired_rows(6)
                            .desired_width(f32::INFINITY)
                            .hint_text("Paste lyrics or LRC timestamps\u{2026}"),
                    );
                });
        });
        let cues = self.tl.cues.len();
        hint(ui, &format!("{cues} lines  \u{00b7}  {}", if self.tl.timed { "timed" } else { "not timed yet" }));
        ui.add_space(8.0);
        caption(ui, "SYNC WITH THE SONG");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.auto_tab, true, "Automatic");
            ui.selectable_value(&mut self.auto_tab, false, "Manual");
        });
        ui.add_space(2.0);
        if self.auto_tab {
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.lyrics_link).hint_text("Paste a Spotify or YouTube link").desired_width(f32::INFINITY),
            );
            if input.changed() {
                self.lyrics_lookup_notice.clear();
            }
            let lookup_enabled =
                self.lyrics_lookup.is_none() && (!self.lyrics_link.trim().is_empty() || !self.project.look.title.trim().is_empty());
            let (lookup, estimate) = pair(
                ui,
                primary("Find synced lyrics"),
                lookup_enabled,
                egui::Button::new("Estimate timing"),
                self.audio_clip().is_some() && !self.tl.cues.is_empty(),
            );
            if lookup {
                self.find_lyrics();
            }
            if estimate {
                self.estimate_times();
            }
            if self.lyrics_lookup.is_some() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                    hint(ui, "Searching for timed lyrics\u{2026}");
                });
            } else if let Some((query, results)) = &self.lyrics_match
                && self.lyrics_query().as_ref() == Some(query)
                && let Some(selected) = results.get(self.lyrics_choice)
            {
                let label = |r: &super::sync::LyricsMatch| {
                    format!("{} \u{00b7} {} \u{00b7} {}", r.track_name, r.artist_name, fmt_time(r.duration * 1000.0))
                };
                egui::ComboBox::from_id_salt("synced_versions").width(ui.available_width()).selected_text(label(selected)).show_ui(
                    ui,
                    |ui| {
                        for (i, r) in results.iter().enumerate() {
                            if ui.selectable_value(&mut self.lyrics_choice, i, label(r)).changed() {
                                self.lyrics_source_start_s = 0.0;
                                self.lyrics_lookup_notice.clear();
                            }
                        }
                    },
                );
                if let Some(song) = self.song_info() {
                    let difference = (song.duration_s - selected.duration).abs();
                    if difference > 2.0 {
                        hint(
                            ui,
                            &format!(
                                "Local file {} \u{00b7} lyric version {}. For an excerpt, set where the local file starts in that version.",
                                fmt_time(song.duration_s * 1000.0),
                                fmt_time(selected.duration * 1000.0)
                            ),
                        );
                    }
                    seconds(ui, "Excerpt starts at", &mut self.lyrics_source_start_s, 0.0, selected.duration);
                }
                if full_width(ui, primary("Apply synced lyrics")).clicked() {
                    self.apply_lyrics_match();
                }
            } else if self.lyrics_lookup_notice.is_empty() {
                hint(ui, "Search by title or link. Estimate timing uses beats from the local audio.");
            }
            if !self.lyrics_lookup_notice.is_empty() {
                hint(ui, &self.lyrics_lookup_notice);
            }
        } else {
            let (tap, clear) = pair(
                ui,
                primary("Tap sync"),
                idle && self.audio_clip().is_some() && !self.tl.cues.is_empty(),
                egui::Button::new("Clear times"),
                idle && self.tl.timed,
            );
            if tap {
                self.start_tap();
            }
            if clear {
                self.clear_times();
            }
            hint(ui, "Tap Space with the song, or drag a lyric clip and refine its start in the Inspector.");
        }
        // offline Whisper auto sync (sync/autosync_ui.rs)
        ui.add_space(6.0);
        self.panel_autosync(ui);
    }

    // ---- Text ----

    pub fn panel_text(&mut self, ui: &mut Ui) {
        caption(ui, "SONG INFO");
        text_row(ui, "Title", &mut self.project.look.title, "Track name");
        text_row(ui, "Artist", &mut self.project.look.artist, "Artist name");
        ui.add_space(10.0);
        caption(ui, "WATERMARK");
        text_row(ui, "Handle", &mut self.project.look.watermark, "@yourname");
        ui.add_space(10.0);
        caption(ui, "CARDS");
        let l = &mut self.project.look;
        let mut c = switch(ui, "Intro card (now playing)", &mut l.intro);
        c |= switch(ui, "Outro card (title and handle)", &mut l.outro);
        self.discrete |= c;
        ui.add_space(4.0);
        hint(ui, "The intro shows the title and artist before the first line; the outro shows them with your handle at the end.");
    }

    // ---- Effects ----

    pub fn panel_effects(&mut self, ui: &mut Ui) {
        self.update_preset_thumbs();
        caption(ui, "PRESETS");
        let gap = 8.0;
        let cols = if ui.available_width() > 330.0 { 4 } else { 3 };
        let w = (ui.available_width() - gap * (cols - 1) as f32) / cols as f32;
        let thumb_h = w * 4.0 / 3.0;
        let mut chosen = None;
        for chunk in Preset::ALL.chunks(cols).enumerate() {
            let (ci, presets) = chunk;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (k, &p) in presets.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, thumb_h + 22.0), Sense::click());
                    let img = Rect::from_min_size(r.min, vec2(w, thumb_h));
                    match self.preset_thumbs.1.get(ci * cols + k).and_then(|t| t.as_ref()) {
                        Some(tex) => {
                            egui::Image::new(egui::load::SizedTexture::new(tex.id(), img.size()))
                                .uv(cover_uv(tex.size(), 3.0 / 4.0))
                                .corner_radius(6.0)
                                .paint_at(ui, img);
                        }
                        None => {
                            ui.painter().rect_filled(img, 6.0, STAGE);
                        }
                    }
                    let on = self.project.fx == Effects::preset(p);
                    let p_ = ui.painter();
                    if on {
                        p_.rect_stroke(img, 6.0, Stroke::new(2.0, CYAN), egui::StrokeKind::Inside);
                    } else if resp.hovered() {
                        p_.rect_stroke(img, 6.0, Stroke::new(1.0, SILVER_DIM), egui::StrokeKind::Inside);
                    } else {
                        p_.rect_stroke(img, 6.0, Stroke::new(1.0, EDGE), egui::StrokeKind::Inside);
                    }
                    let tc = if on {
                        CYAN
                    } else if resp.hovered() {
                        Color32::WHITE
                    } else {
                        SILVER
                    };
                    p_.with_clip_rect(r).text(
                        pos2(r.center().x, img.bottom() + 11.0),
                        Align2::CENTER_CENTER,
                        p.label(),
                        FontId::proportional(12.0),
                        tc,
                    );
                    if resp.on_hover_text("Sets all effects; removes effect keyframes").clicked() {
                        chosen = Some(p);
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(p) = chosen {
            self.apply_effects(Effects::preset(p));
            self.status = format!("{} preset", p.label());
        }
        section(ui, "Light", |ui| {
            for p in [Param::Glow, Param::Bloom, Param::LightLeak, Param::Vignette] {
                self.param_row(ui, p);
            }
        });
        section(ui, "Texture", |ui| {
            for p in [Param::Grain, Param::Chroma, Param::Scanlines, Param::Glitch] {
                self.param_row(ui, p);
            }
        });
        section(ui, "Distort", |ui| {
            for p in [Param::Vhs, Param::Datamosh, Param::Glass] {
                self.param_row(ui, p);
            }
        });
        section(ui, "Grade", |ui| {
            for p in [Param::Contrast, Param::Saturation, Param::Warmth] {
                self.param_row(ui, p);
            }
        });
        section(ui, "Handheld shake", |ui| {
            self.param_row(ui, Param::Shake);
            let mut speed = self.project.fx.shake_speed;
            if labeled_slider(ui, "Shake speed", egui::Slider::new(&mut speed, 0.0..=1.0).fixed_decimals(2)).changed() {
                self.project.fx.shake_speed = speed;
                self.preview.dirty = true;
            }
        });
        section(ui, "Beat sync", |ui| {
            self.param_row(ui, Param::BeatPulse);
            self.param_row(ui, Param::Pulse);
            let fx = &mut self.project.fx;
            let mut changed = switch(ui, "Pulse on the song's beats", &mut fx.pulse_beats);
            self.discrete |= changed;
            let (lo, hi) = PULSE_BPM_RANGE;
            changed |= labeled_slider(ui, "Pulse tempo (BPM)", egui::Slider::new(&mut fx.pulse_bpm, lo..=hi).fixed_decimals(0)).changed();
            if changed {
                self.preview.dirty = true;
            }
            let n = self.beats.len();
            hint(ui, &if n > 0 { format!("{n} beats found in the song.") } else { "Import a song to find its beats.".to_string() });
            hint(ui, "Pulse zooms and brightens on each beat; it uses the tempo when it is not on the song's beats or none were found.");
        });
        section(ui, "Text animation", |ui| {
            let mut anim = Some(self.project.fx.text_anim);
            if row(ui, "Letters", |ui| text_anim_combo(ui, "fx_text_anim", &mut anim, None)) {
                self.project.fx.text_anim = anim.unwrap_or_default();
                self.discrete = true;
                self.preview.dirty = true;
            }
            hint(ui, "How each letter appears as it is typed. A line can pick its own in the Inspector.");
        });
        ui.add_space(4.0);
        if full_width(ui, egui::Button::new("Reset effects")).clicked() {
            self.apply_effects(Effects::default());
        }
    }

    /// Sets all effects at once (a preset or Reset). Effect keyframes would override the new
    /// values, so they go too.
    pub fn apply_effects(&mut self, fx: Effects) {
        self.project.fx = fx;
        self.project.keys.retain(|tr| !EFFECT_PARAMS.contains(&tr.param));
        self.sel_key = None;
        self.key_drag = None;
        self.discrete = true;
    }

    // ---- Camera ----

    pub fn panel_camera(&mut self, ui: &mut Ui) {
        caption(ui, "CAMERA");
        self.param_row(ui, Param::Motion);
        self.param_row(ui, Param::Depth);
        hint(ui, "Movement is the push-in, follow and tilt; 3D depth swings the code in perspective. Click \u{25c6} to animate.");
        ui.add_space(12.0);
        let custom = self.project.lines.values().filter(|fx| fx.camera != CamMove::Auto).count();
        ui.horizontal(|ui| {
            caption(ui, "PER-LINE MOVES");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{custom} custom")).size(11.5).color(if custom > 0 { CYAN } else { MUTED }));
            });
        });
        if self.tl.cues.is_empty() {
            hint(ui, "Add lyrics to choose a camera move for each line.");
            return;
        }
        let mut changed: Option<(usize, CamMove)> = None;
        let mut select = None;
        let cues = self.tl.cues.clone();
        for &i in &cues {
            let ln = &self.tl.lines[i];
            let text: String = self.tl.text[ln.start..ln.start + ln.len].iter().collect::<String>().trim().to_string();
            let cur = self.project.lines.get(&i).map_or(CamMove::Auto, |fx| fx.camera);
            let selected = self.sel_line == Some(i);
            ui.horizontal(|ui| {
                let combo_w = 96.0;
                let label_w = (ui.available_width() - combo_w - ui.spacing().item_spacing.x).max(40.0);
                let (r, resp) = ui.allocate_exact_size(vec2(label_w, 24.0), Sense::click());
                let p = ui.painter();
                if selected {
                    p.rect_filled(r, 4.0, CYAN_DIM);
                } else if resp.hovered() {
                    p.rect_filled(r, 4.0, FIELD);
                }
                p.text(pos2(r.left() + 6.0, r.center().y), Align2::LEFT_CENTER, format!("{:>2}", i + 1), FontId::monospace(11.0), MUTED);
                p.with_clip_rect(r.shrink(1.0)).text(
                    pos2(r.left() + 28.0, r.center().y),
                    Align2::LEFT_CENTER,
                    if text.is_empty() { "\u{2014}" } else { &text },
                    FontId::monospace(11.5),
                    if selected { Color32::WHITE } else { SILVER },
                );
                if resp.on_hover_text("Select this line").clicked() {
                    select = Some(i);
                }
                let mut m = cur;
                egui::ComboBox::from_id_salt(("cam_move", i))
                    .width(combo_w)
                    .selected_text(RichText::new(m.label()).color(if m == CamMove::Auto { SILVER_DIM } else { CYAN }))
                    .show_ui(ui, |ui| {
                        for c in CamMove::ALL {
                            ui.selectable_value(&mut m, c, c.label());
                        }
                    });
                if m != cur {
                    changed = Some((i, m));
                }
            });
        }
        if let Some((i, m)) = changed {
            let mut fx = self.project.lines.get(&i).copied().unwrap_or_default();
            fx.camera = m;
            if fx == LineFx::default() {
                self.project.lines.remove(&i);
            } else {
                self.project.lines.insert(i, fx);
            }
            self.preview.dirty = true;
            self.discrete = true;
        }
        if let Some(i) = select {
            self.sel_line = Some(i);
            self.sel_key = None;
            self.sel_media = None;
        }
    }

    // ---- Cover ----

    pub fn panel_cover(&mut self, ui: &mut Ui) {
        self.refresh_cover();
        if let Some(tex) = &self.cover_tex {
            let [w, h] = tex.size();
            let max_h = 260.0f32;
            let show_w = (max_h * w as f32 / h as f32).min(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), Vec2::new(show_w, show_w * h as f32 / w as f32)))
                        .corner_radius(6.0),
                );
            });
        }
        section(ui, "Text", |ui| {
            text_row(ui, "Title", &mut self.project.look.title, "song title");
            text_row(ui, "Artist", &mut self.project.look.artist, "optional");
            text_row(ui, "Hook", &mut self.project.cover.hook, "optional, e.g. await(december);");
            row(ui, "Featured line", |ui| {
                ui.add(egui::DragValue::new(&mut self.project.cover.line).range(0..=self.tl.lines.len()).clamp_existing_to_range(false));
                ui.label(RichText::new(if self.project.cover.line == 0 { "auto (chorus)" } else { "code line" }).color(SILVER_DIM));
            });
        });
        section(ui, "Sizes", |ui| {
            for (k, size) in cover::Size::ALL.iter().enumerate() {
                self.discrete |= switch(ui, size.label(), &mut self.project.cover.sizes[k]);
            }
        });
        section(ui, "AI writer", |ui| {
            text_row(ui, "Base URL", &mut self.ai.base_url, "http://localhost:20128/v1");
            row(ui, "API key", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.ai.api_key)
                        .password(true)
                        .hint_text("if the server needs one")
                        .desired_width(f32::INFINITY),
                );
            });
            row(ui, "Model", |ui| {
                if self.ai_models.is_empty() {
                    ui.add(egui::TextEdit::singleline(&mut self.ai.model).hint_text("model id").desired_width(f32::INFINITY));
                } else {
                    egui::ComboBox::from_id_salt("model").width(ui.available_width()).selected_text(self.ai.model.clone()).show_ui(
                        ui,
                        |ui| {
                            for m in &self.ai_models {
                                ui.selectable_value(&mut self.ai.model, m.clone(), m);
                            }
                        },
                    );
                }
            });
            let idle = !self.ai_busy;
            let (fetch, write) = pair(ui, egui::Button::new("Fetch models"), idle, primary("Write with AI"), idle);
            if fetch {
                self.ai_fetch_models();
            }
            if write {
                self.ai_write_cover();
            }
            if self.ai_busy {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                    ui.label(RichText::new("Asking the AI...").color(SILVER_DIM));
                });
            }
            hint(ui, "Fills title, hook, line and caption. Sends the code text, title and artist to that server.");
        });
        section(ui, "Caption", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.project.cover.caption)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("post caption + #hashtags"),
            );
        });
        ui.add_space(4.0);
        if full_width(ui, primary("Save cover images...")).clicked() {
            self.save_covers();
        }
    }

    fn first_cover_size(&self) -> cover::Size {
        cover::Size::ALL.into_iter().zip(self.project.cover.sizes).find(|(_, on)| *on).map_or(cover::Size::Story, |(s, _)| s)
    }

    /// Re-draws the small cover preview only when something it shows changed.
    pub(crate) fn refresh_cover(&mut self) {
        let spec = self.project.cover_spec();
        let size = self.first_cover_size();
        let key = (spec, Arc::as_ptr(&self.tl) as usize, size as usize);
        if self.cover_key.as_ref() == Some(&key) {
            return;
        }
        let Some(font) = &self.font else { return };
        let pix = cover::render(font, &self.tl, &key.0, size, 0.25);
        let img = egui::ColorImage::from_rgba_premultiplied([pix.width() as usize, pix.height() as usize], pix.data());
        match &mut self.cover_tex {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => self.cover_tex = Some(self.ctx.load_texture("cover", img, egui::TextureOptions::LINEAR)),
        }
        self.cover_key = Some(key);
    }

    // ---- Player ----

    /// The preview on a dark stage with the transport bar under it. `fullscreen` is the
    /// preview-only mode the shell shows when it is on.
    pub fn panel_viewer(&mut self, ui: &mut Ui, fullscreen: &mut bool) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let head = Rect::from_min_size(full.min, vec2(full.width(), HEADER_H));
        let bar_h = 48.0;
        let bar = Rect::from_min_max(pos2(full.left(), full.bottom() - bar_h), full.max);
        let stage = Rect::from_min_max(pos2(full.left(), head.bottom()), pos2(full.right(), bar.top()));
        let p = ui.painter();
        p.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, EDGE));
        p.text(pos2(head.left() + 12.0, head.center().y), Align2::LEFT_CENTER, "Player", FontId::proportional(13.5), Color32::WHITE);
        p.text(
            pos2(head.right() - 12.0, head.center().y),
            Align2::RIGHT_CENTER,
            "9:16  \u{00b7}  1080 \u{00d7} 1920",
            FontId::proportional(11.5),
            MUTED,
        );
        p.rect_filled(stage, 0.0, STAGE);
        p.hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, EDGE));

        let h = (stage.height() - 28.0).min((stage.width() - 28.0) * 16.0 / 9.0).max(10.0);
        let img_rect = Rect::from_center_size(stage.center(), Vec2::new(h * 9.0 / 16.0, h));
        p.rect_filled(img_rect.expand(1.0).translate(vec2(0.0, 3.0)), 4.0, Color32::from_black_alpha(120));
        match &self.texture {
            Some(tex) => {
                egui::Image::new(egui::load::SizedTexture::new(tex.id(), img_rect.size())).corner_radius(3.0).paint_at(ui, img_rect);
            }
            None => {
                ui.painter().rect_filled(img_rect, 3.0, Color32::BLACK);
            }
        }
        let click = ui.interact(img_rect, ui.scope_id().with("viewer_click"), Sense::click_and_drag());
        let used = self.layer_gizmo(ui, img_rect, &click);
        if click.double_clicked() {
            *fullscreen = !*fullscreen;
        } else if click.clicked() && !used {
            self.toggle_play();
        }
        if self.layer_drag.is_none() {
            click.on_hover_text("Click a layer to select it, drag to move it (Shift snaps). Click empty space to play / pause, double-click for full screen");
        }

        let (start, end) = self.editor_span();
        let now = self.now_t();
        let p = ui.painter();
        let tx = bar.left() + 14.0;
        let cur = p.layout_no_wrap(fmt_time(now - start), FontId::monospace(13.0), CYAN);
        let cur_w = cur.size().x;
        p.galley(pos2(tx, bar.center().y - cur.size().y / 2.0), cur, CYAN);
        p.text(
            pos2(tx + cur_w + 6.0, bar.center().y),
            Align2::LEFT_CENTER,
            format!("/ {}", fmt_time(end - start)),
            FontId::monospace(13.0),
            SILVER_DIM,
        );

        let tap_free = self.tap.is_none();
        let mid = Rect::from_center_size(bar.center(), vec2(120.0, 40.0));
        ui.scope_builder(UiBuilder::new().max_rect(mid).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if icon_button(ui, Icon::Prev, "Previous line", tap_free, false).clicked() {
                self.jump_line(false);
            }
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
            let fill = if resp.is_pointer_button_down_on() {
                CYAN.gamma_multiply(0.8)
            } else if resp.hovered() {
                CYAN.gamma_multiply(0.9)
            } else {
                CYAN
            };
            ui.painter().circle_filled(r.center(), 18.0, fill);
            let icon = if self.playing { Icon::Pause } else { Icon::Play };
            let nudge = if self.playing { 0.0 } else { 1.5 };
            paint_icon(ui.painter(), Rect::from_center_size(r.center() + vec2(nudge, 0.0), Vec2::splat(18.0)), icon, INK);
            if resp.on_hover_text("Play / pause (Space)").clicked() {
                self.toggle_play();
            }
            if icon_button(ui, Icon::Next, "Next line", tap_free, false).clicked() {
                self.jump_line(true);
            }
        });

        let right = Rect::from_min_max(pos2(mid.right() + 8.0, bar.top()), pos2(bar.right() - 10.0, bar.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tip = if *fullscreen { "Exit full screen (Esc)" } else { "Full-screen preview" };
            if icon_button(ui, Icon::Fullscreen, tip, true, *fullscreen).clicked() {
                *fullscreen = !*fullscreen;
            }
            if ui.available_width() > 120.0 {
                egui::ComboBox::from_id_salt("quality")
                    .width(78.0)
                    .selected_text(self.quality.label())
                    .show_ui(ui, |ui| {
                        for q in Quality::ALL {
                            if ui.selectable_value(&mut self.quality, q, q.label()).changed() {
                                self.preview.dirty = true;
                            }
                        }
                    })
                    .response
                    .on_hover_text("Preview quality (exports are always full quality)");
            }
            if icon_button(ui, Icon::Loop, "Loop playback", true, self.loop_on).clicked() {
                self.loop_on = !self.loop_on;
            }
        });
    }

    // ---- Inspector ----

    /// The properties of what is selected: a keyframe, a lyric line, the song or a photo; with
    /// nothing selected, the project tabs (Basic, Look, Animation), the open one in `tab`.
    pub fn panel_inspector(&mut self, ui: &mut Ui, tab: &mut Tab) {
        let key = self.sel_key.filter(|(t, k)| self.project.keys.get(*t).is_some_and(|tr| *k < tr.keys.len()));
        let line = self.sel_line.filter(|&i| i < self.tl.lines.len());
        let media = self.sel_media.filter(|m| match m {
            MediaClip::Audio => self.song_info().is_some(),
            MediaClip::Photo(i) => *i < self.project.photos.len(),
            MediaClip::Layer(_) => false,
        });
        let layer = self.sel_layer.filter(|&i| i < self.project.layers.len());
        let context = if key.is_some() {
            Some("Keyframe")
        } else if line.is_some() {
            Some("Line")
        } else {
            match media {
                Some(MediaClip::Audio) => Some("Audio"),
                Some(MediaClip::Photo(_)) => Some("Photo"),
                Some(MediaClip::Layer(_)) | None => layer.map(|_| "Layer"),
            }
        };
        header(ui, |ui| match context {
            Some(name) => {
                let mut cur = 0;
                tabs(ui, &[(0, name)], &mut cur);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Close, "Back to project settings (Esc)", true, false).clicked() {
                        self.sel_key = None;
                        self.sel_line = None;
                        self.sel_media = None;
                        self.sel_layer = None;
                        self.key_drag = None;
                    }
                });
            }
            None => {
                if !Tab::PROJECT.contains(tab) {
                    *tab = Tab::Basic;
                }
                let items: Vec<(Tab, &str)> = Tab::PROJECT.iter().map(|t| (*t, t.label())).collect();
                tabs(ui, &items, tab);
            }
        });
        body(ui, ("inspector", context.unwrap_or(tab.label())), |ui| {
            if let Some((ti, ki)) = key {
                self.key_properties(ui, ti, ki);
            } else if let Some(i) = line {
                self.line_properties(ui, i);
            } else if let Some(m) = media {
                self.media_properties(ui, m);
            } else if let Some(i) = layer {
                self.layer_properties(ui, i);
            } else {
                match tab {
                    Tab::Look => self.project_look(ui),
                    Tab::Animation => self.project_animation(ui),
                    _ => self.project_basic(ui),
                }
            }
        });
    }

    fn project_basic(&mut self, ui: &mut Ui) {
        caption(ui, "TYPING");
        labeled_slider(
            ui,
            "Speed (ms per character)",
            egui::Slider::new(&mut self.project.speed, 20.0..=200.0).fixed_decimals(0).clamping(egui::SliderClamping::Edits),
        );
        labeled_slider(
            ui,
            "Line pause (ms, untimed lyrics)",
            egui::Slider::new(&mut self.project.pause, 0.0..=2500.0).fixed_decimals(0).clamping(egui::SliderClamping::Edits),
        )
        .on_hover_text("Pause after each line when the lyrics have no times");
        ui.add_space(12.0);
        caption(ui, "EDITOR");
        text_row(ui, "File name", &mut self.project.look.file_name, "lyrics.js");
        ui.add_space(2.0);
        let l = &mut self.project.look;
        let mut c = false;
        c |= switch(ui, "Editor frame (tabs, minimap, status bar)", &mut l.frame);
        c |= switch(ui, "Autocomplete popup", &mut l.suggest);
        c |= switch(ui, "Red error squiggles", &mut l.errors);
        if c {
            self.project.cam.framed = self.project.look.frame;
            self.discrete = true;
        }
    }

    fn project_look(&mut self, ui: &mut Ui) {
        caption(ui, "START & FINISH");
        let l = &mut self.project.look;
        let mut c = false;
        c |= switch(ui, "Fade in and out (video and sound)", &mut l.fade);
        c |= switch(ui, "Intro card (now playing)", &mut l.intro);
        c |= switch(ui, "Outro card (title and handle)", &mut l.outro);
        self.discrete |= c;
        ui.add_space(12.0);
        caption(ui, "LINE TRANSITION");
        let (_, discrete) = transition_rows(ui, "look_transition", &mut self.project.look.transition);
        self.discrete |= discrete;
        hint(ui, "How the earlier lines make way when a new line starts. A line can override it in its Line tab.");
        ui.add_space(12.0);
        caption(ui, "WATERMARK");
        text_row(ui, "Handle", &mut self.project.look.watermark, "@yourname");
        hint(ui, "Shown small in a corner of every frame and on the outro card.");
    }

    fn project_animation(&mut self, ui: &mut Ui) {
        hint(
            ui,
            &format!(
                "\u{25c6} adds or removes a keyframe at the playhead ({}). Keys show on the timeline.",
                fmt_time(self.now_t() - self.span().0)
            ),
        );
        ui.add_space(4.0);
        for (name, params) in PARAM_GROUPS {
            section(ui, name, |ui| {
                for &p in params {
                    self.param_row(ui, p);
                }
            });
        }
    }

    fn key_properties(&mut self, ui: &mut Ui, ti: usize, ki: usize) {
        let Some(k) = self.project.keys.get(ti).and_then(|tr| tr.keys.get(ki)).copied() else { return };
        let p = self.project.keys[ti].param;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            ui.painter().add(egui::Shape::convex_polygon(diamond_pts(r.center(), 6.0), YELLOW, Stroke::NONE));
            ui.label(RichText::new(p.label()).strong().size(14.0).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(fmt_time(k.t - self.span().0)).monospace().color(YELLOW));
            });
        });
        ui.add_space(8.0);
        caption(ui, "VALUE");
        let (lo, hi) = p.range();
        let mut v = k.v;
        if labeled_slider(ui, p.label(), egui::Slider::new(&mut v, lo..=hi).fixed_decimals(2).clamping(egui::SliderClamping::Edits))
            .changed()
        {
            self.project.keys[ti].keys[ki].v = v;
            self.preview.dirty = true;
        }
        ui.add_space(10.0);
        caption(ui, "EASING INTO THE NEXT KEY");
        let ease = &mut self.project.keys[ti].keys[ki].ease;
        // no discrete step: a handle drag becomes one undo step when the button is released
        if crate::ease_graph::ease_editor(ui, "key_ease", ease) {
            self.preview.dirty = true;
        }
        ui.add_space(10.0);
        let delete = egui::Button::new(RichText::new("Delete keyframe").color(Color32::from_rgb(0xff, 0x9c, 0x96)))
            .fill(Color32::from_rgb(0x3d, 0x20, 0x22));
        let (go, del) = pair(ui, egui::Button::new("Go to keyframe"), true, delete, true);
        if go {
            self.seek(k.t);
        }
        if del {
            self.remove_key(ti, ki);
        }
        hint(ui, "Drag a key on the timeline to move it. Right-click it for more.");
    }

    /// Where the song sits on the timeline and which part of it plays.
    fn audio_trim(&mut self, ui: &mut Ui, duration: f64) {
        caption(ui, "TRIM");
        let mut c = self.audio_clip().unwrap_or(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration });
        c.out_s = c.out_s.min(duration);
        let min = (c.out_s - c.in_s).clamp(0.0, 0.05);
        let mut changed = seconds(ui, "Timeline start", &mut c.start_s, 0.0, MAX_OFFSET_S);
        changed |= seconds(ui, "Source in", &mut c.in_s, 0.0, (c.out_s - min).max(0.0));
        changed |= seconds(ui, "Source out", &mut c.out_s, (c.in_s + min).min(duration), duration);
        if changed && c.out_s > c.in_s {
            self.set_audio_clip(c, false);
        }
    }

    /// Volume, fades, EQ, normalize and the beat-mark buttons.
    fn audio_tools(&mut self, ui: &mut Ui) {
        caption(ui, "VOLUME & FADES");
        let look_fade = self.project.look.fade;
        let a = &mut self.project.audio;
        let edits = egui::SliderClamping::Edits;
        labeled_slider(ui, "Volume", egui::Slider::new(&mut a.volume, 0.0..=200.0).fixed_decimals(0).suffix(" %").clamping(edits));
        let (mut fade_in, mut fade_out) = a.fades(look_fade);
        if labeled_slider(ui, "Fade in", egui::Slider::new(&mut fade_in, 0.0..=10.0).fixed_decimals(1).suffix(" s").clamping(edits))
            .changed()
        {
            a.fade_in_s = Some(fade_in);
        }
        if labeled_slider(ui, "Fade out", egui::Slider::new(&mut fade_out, 0.0..=10.0).fixed_decimals(1).suffix(" s").clamping(edits))
            .changed()
        {
            a.fade_out_s = Some(fade_out);
        }
        hint(ui, "Fades run from the start and to the end of the export.");
        ui.add_space(6.0);
        caption(ui, "EQUALIZER");
        for (label, v) in [("Low (100 Hz)", &mut a.eq_low_db), ("Mid (1 kHz)", &mut a.eq_mid_db), ("High (8 kHz)", &mut a.eq_high_db)] {
            labeled_slider(ui, label, egui::Slider::new(v, -12.0..=12.0).fixed_decimals(1).suffix(" dB").clamping(edits));
        }
        self.discrete |= switch(ui, "Normalize loudness", &mut a.normalize);
        hint(ui, "EQ and normalize apply to the export; the preview plays the volume and fades only.");
        ui.add_space(6.0);
        caption(ui, "BEAT MARKS");
        let (added, hidden) = self.beat_mark_counts();
        let (mark, clear) = pair(ui, egui::Button::new("Beat at playhead (B)"), true, egui::Button::new("Clear marks"), added + hidden > 0);
        if mark {
            self.toggle_beat_mark();
        }
        if clear {
            self.clear_beat_marks();
        }
        hint(ui, &format!("{added} added, {hidden} hidden. B on a beat removes it. Marks drive beat pulse and snap to beats."));
    }

    fn media_properties(&mut self, ui: &mut Ui, clip: MediaClip) {
        match clip {
            MediaClip::Audio => {
                let name =
                    self.project.song.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(name).strong().color(Color32::WHITE)).truncate());
                let Some(duration) = self.song_info().map(|s| s.duration_s.min(MAX_OFFSET_S)).filter(|&s| s > 0.0) else { return };
                ui.add_space(8.0);
                self.audio_trim(ui, duration);
                hint(ui, "Drag the waveform to move it. Drag either edge to trim.");
                ui.add_space(8.0);
                self.audio_tools(ui);
                ui.add_space(8.0);
                caption(ui, "PLAYBACK");
                let mut on = !self.mute_preview;
                if switch(ui, "Play the song in the preview", &mut on) {
                    let was = self.playing;
                    self.pause_playback();
                    self.mute_preview = !on;
                    if was {
                        self.play();
                    }
                }
                ui.add_space(6.0);
                let (full, replace) =
                    pair(ui, egui::Button::new("Use full song"), true, egui::Button::new("Replace song"), self.picking.is_none());
                if full {
                    self.set_audio_clip(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration }, true);
                }
                if replace {
                    self.import_song();
                }
            }
            MediaClip::Photo(i) => {
                let Some(path) = self.project.photos.get(i) else { return };
                let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                if let Some((id, size)) = self.photo_thumb(i) {
                    let w = ui.available_width();
                    let h = (w * 0.56).min(180.0);
                    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                    egui::Image::new(egui::load::SizedTexture::new(id, r.size()))
                        .uv(cover_uv(size, w / h))
                        .corner_radius(6.0)
                        .paint_at(ui, r);
                }
                ui.add(egui::Label::new(RichText::new(format!("Photo {}  \u{00b7}  {name}", i + 1)).color(SILVER)).truncate());
                ui.add_space(8.0);
                caption(ui, "TIMING");
                let mut c = self.project.photo_clip(&self.tl, i);
                c.start_s = c.start_s.clamp(0.0, MAX_OFFSET_S - 0.05);
                c.end_s = c.end_s.clamp(c.start_s + 0.05, MAX_OFFSET_S);
                let mut changed = seconds(ui, "Show at", &mut c.start_s, 0.0, c.end_s - 0.05);
                changed |= seconds(ui, "Hide at", &mut c.end_s, c.start_s + 0.05, MAX_OFFSET_S);
                if changed {
                    self.project.photo_clips.insert(i, c);
                }
                hint(ui, "Drag the clip to move it. Drag an edge to change its duration.");
                ui.add_space(8.0);
                caption(ui, "LOOK");
                self.param_row(ui, Param::PhotoStrength);
                if switch(ui, "Black & white", &mut self.project.photo_gray) {
                    self.discrete = true;
                }
                ui.add_space(6.0);
                let remove = egui::Button::new(RichText::new("Remove photo").color(Color32::from_rgb(0xff, 0x9c, 0x96)))
                    .fill(Color32::from_rgb(0x3d, 0x20, 0x22));
                let (auto, del) = pair(ui, egui::Button::new("Automatic timing"), self.project.photo_clips.contains_key(&i), remove, true);
                if auto {
                    self.project.photo_clips.remove(&i);
                    self.discrete = true;
                }
                if del {
                    self.remove_photo(i);
                }
            }
            MediaClip::Layer(_) => {}
        }
    }

    fn line_properties(&mut self, ui: &mut Ui, i: usize) {
        let mut lines = sync::source_lines(&self.project.src);
        let Some(line) = lines.get_mut(i) else { return };
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Lyric line {}", i + 1)).strong().size(14.0).color(Color32::WHITE));
            if let Some(&t) = self.tl.line_starts.get(i) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(fmt_time(t - self.span().0)).monospace().color(CYAN));
                });
            }
        });
        let mut text = strip_stamp(line).to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("lyric_text", i))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 6))
                    .hint_text("Lyric text"),
            )
            .changed()
        {
            let prefix = parse_stamp(line).map_or("", |(_, n)| &line[..n]);
            *line = format!("{prefix}{text}");
            self.project.src = lines.join("\n");
        }

        if let Some((start, lo, hi)) = self.cue_bounds(i) {
            ui.add_space(10.0);
            caption(ui, "TIMING");
            let mut time = start;
            let response = row(ui, "Song time", |ui| {
                ui.add(egui::DragValue::new(&mut time).range(lo..=hi).speed(0.01).fixed_decimals(2).suffix(" s"))
                    .on_hover_text("Enter the start in seconds, measured from the start of the song")
            });
            if response.changed() {
                self.move_cue(i, time, !response.dragged());
            }
            let k = buttons(
                ui,
                vec![
                    (egui::Button::new("\u{2212}0.10 s"), true),
                    (egui::Button::new("At playhead"), true),
                    (egui::Button::new("+0.10 s"), true),
                ],
            );
            match k {
                Some(0) => self.move_cue(i, start - 0.1, true),
                Some(1) => self.move_cue(i, self.song_s(self.now_t()), true),
                Some(2) => self.move_cue(i, start + 0.1, true),
                _ => {}
            }
        }

        let before = self.project.lines.get(&i).copied().unwrap_or_default();
        let mut fx = before;
        let mut discrete = false;
        ui.add_space(10.0);
        caption(ui, "LINE FX");
        row(ui, "Hit", |ui| {
            egui::ComboBox::from_id_salt("line_hit").width(ui.available_width()).selected_text(fx.hit.label()).show_ui(ui, |ui| {
                for h in Hit::ALL {
                    discrete |= ui.selectable_value(&mut fx.hit, h, h.label()).changed();
                }
            });
        });
        ui.label(RichText::new("Emphasis colour").color(SILVER_DIM));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
            let p = ui.painter();
            p.circle_stroke(r.center(), 8.0, Stroke::new(1.2, SILVER_DIM));
            p.line_segment([r.center() + vec2(-5.5, 5.5), r.center() + vec2(5.5, -5.5)], Stroke::new(1.2, SILVER_DIM));
            if fx.color.is_none() {
                p.circle_stroke(r.center(), 10.5, Stroke::new(1.5, CYAN));
            }
            if resp.on_hover_text("No emphasis").clicked() {
                fx.color = None;
                discrete = true;
            }
            for c in EMPHASIS {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                ui.painter().circle_filled(r.center(), 8.0, Color32::from_rgb(c[0], c[1], c[2]));
                if fx.color == Some(c) {
                    ui.painter().circle_stroke(r.center(), 10.5, Stroke::new(1.5, CYAN));
                }
                if resp.clicked() {
                    fx.color = Some(c);
                    discrete = true;
                }
            }
            ui.spacing_mut().interact_size = vec2(26.0, 20.0);
            let mut c = fx.color.unwrap_or([255, 92, 92]);
            if egui::color_picker::color_edit_button_srgb(ui, &mut c).on_hover_text("Custom colour").changed() {
                fx.color = Some(c);
            }
        });
        labeled_slider(
            ui,
            "Typing time \u{00d7}",
            egui::Slider::new(&mut fx.speed, 0.25..=3.0).fixed_decimals(2).clamping(egui::SliderClamping::Edits),
        );
        row(ui, "Camera move", |ui| {
            egui::ComboBox::from_id_salt("line_cam").width(ui.available_width()).selected_text(fx.camera.label()).show_ui(ui, |ui| {
                for m in CamMove::ALL {
                    discrete |= ui.selectable_value(&mut fx.camera, m, m.label()).changed();
                }
            });
        });
        let project_anim = self.project.fx.text_anim;
        discrete |= row(ui, "Letters", |ui| text_anim_combo(ui, "line_anim", &mut fx.anim, Some(project_anim)));
        hint(ui, "Typing time scales the ms per char on this line: 2\u{00d7} types it twice as slowly.");
        ui.add_space(6.0);
        let mut own = fx.transition.is_some();
        if ui.checkbox(&mut own, "Own transition into this line").changed() {
            let project = self.project.look.transition;
            let start = if project.kind == LineTransition::None { Transition { kind: LineTransition::Fade, ..project } } else { project };
            fx.transition = own.then_some(start);
            discrete = true;
        }
        match &mut fx.transition {
            Some(tr) => discrete |= transition_rows(ui, "line_transition", tr).1,
            None => hint(ui, &format!("Uses the project transition ({}).", self.project.look.transition.kind.label())),
        }
        ui.add_space(6.0);
        if ui.add_enabled(fx != LineFx::default(), egui::Button::new("Clear line FX").min_size(vec2(ui.available_width(), 28.0))).clicked()
        {
            fx = LineFx::default();
            discrete = true;
        }
        if fx != before {
            if fx == LineFx::default() {
                self.project.lines.remove(&i);
            } else {
                self.project.lines.insert(i, fx);
            }
            self.preview.dirty = true;
        }
        self.discrete |= discrete;
        let n = self.project.lines.len();
        if n > 0 {
            hint(ui, &format!("{n} line(s) have line FX. They are tied to line numbers, so re-check them after editing the lyrics."));
        }
    }

    // ---- Export ----

    /// The export dialog body: what to render and where, then the render queue with progress.
    pub fn panel_export(&mut self, ui: &mut Ui) {
        let (start, end) = self.span();
        ui.horizontal_top(|ui| {
            // the current frame and what the video will be
            ui.vertical(|ui| {
                ui.set_width(150.0);
                let (r, _) = ui.allocate_exact_size(vec2(150.0, 150.0 * 16.0 / 9.0), Sense::hover());
                match &self.texture {
                    Some(tex) => {
                        egui::Image::new(egui::load::SizedTexture::new(tex.id(), r.size())).corner_radius(6.0).paint_at(ui, r);
                    }
                    None => {
                        ui.painter().rect_filled(r, 6.0, Color32::BLACK);
                    }
                }
                ui.painter().rect_stroke(r, 6.0, Stroke::new(1.0, EDGE), egui::StrokeKind::Outside);
                ui.add_space(4.0);
                let title = self.project.look.title.trim();
                ui.add(
                    egui::Label::new(RichText::new(if title.is_empty() { "Untitled" } else { title }).strong().color(Color32::WHITE))
                        .truncate(),
                );
                ui.label(RichText::new(format!("1080 \u{00d7} 1920  \u{00b7}  {}", fmt_time(end - start))).size(11.5).color(SILVER_DIM));
            });
            ui.add_space(10.0);
            ui.vertical(|ui| {
                caption(ui, "EXPORT SETTINGS");
                row(ui, "Format", |ui| {
                    let cur = self.project.export.format;
                    egui::ComboBox::from_id_salt("format").width(ui.available_width()).selected_text(cur.label()).show_ui(ui, |ui| {
                        for f in Format::ALL {
                            self.discrete |= ui.selectable_value(&mut self.project.export.format, f, f.label()).changed();
                        }
                    });
                });
                let fmt = self.project.export.format;
                ui.add_enabled_ui(fmt.has_audio(), |ui| {
                    let mut on = self.project.export.with_audio && fmt.has_audio();
                    if switch(ui, "Include the song", &mut on) {
                        self.project.export.with_audio = on;
                        self.discrete = true;
                    }
                });
                row(ui, "Output", |ui| {
                    let out = self.queue.out.as_ref().filter(|_| self.queue.out_fmt == Some(fmt)).cloned();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(self.picking.is_none(), egui::Button::new("Browse\u{2026}")).clicked() {
                            self.pick_output(false);
                        }
                        let text = out.as_ref().map_or_else(|| "Ask when exporting".to_string(), |o| o.display().to_string());
                        let r = ui.add(egui::Label::new(RichText::new(&text).color(if out.is_some() { SILVER } else { MUTED })).truncate());
                        if out.is_some() {
                            r.on_hover_text(text);
                        }
                    });
                });
                if fmt == Format::Gif && end - start > 30_000.0 {
                    ui.label(
                        RichText::new(format!(
                            "\u{26a0} This GIF would be {:.0} s long. GIFs over 30 s get very large and use a lot of memory.",
                            (end - start) / 1000.0
                        ))
                        .color(AMBER)
                        .size(11.5),
                    );
                }
                if fmt == Format::Gif {
                    row(ui, "GIF speed", |ui| {
                        for fps in [15, 20, 25, 30] {
                            self.discrete |= ui.selectable_value(&mut self.project.export.gif_fps, fps, format!("{fps} fps")).changed();
                        }
                    });
                }
                if fmt == Format::PngSeq {
                    hint(ui, "PNG frames go into a new folder; no audio.");
                }
                if fmt.is_audio() {
                    self.discrete |=
                        switch(ui, "Whole trimmed song (not just the video's length)", &mut self.project.export.audio_full_song);
                    hint(ui, "The song with its volume, fades, EQ and normalize settings (Audio inspector).");
                }
                if fmt == Format::Frame {
                    hint(ui, &format!("Saves the frame at the playhead ({}) as a 1080 \u{00d7} 1920 PNG.", fmt_time(self.now_t() - start)));
                }
                if !self.project.export.with_audio && fmt.has_audio() {
                    hint(ui, "Without the song you can add the official sound inside TikTok / Reels, which is safer for copyright.");
                }
                if let Some((line, short)) = self.export_estimate() {
                    ui.label(RichText::new(line).size(11.5).color(if short { AMBER } else { SILVER_DIM }));
                }
                ui.add_space(6.0);
                let ready = self.font.is_some() && self.picking.is_none();
                let (add, export) = pair(ui, egui::Button::new("Add to queue"), ready, primary("Export"), ready);
                if add {
                    self.add_to_queue();
                }
                if export {
                    self.queue.running = true;
                    self.add_to_queue();
                }
                if self.project.song.is_some() && self.song_info().is_none() {
                    hint(ui, "The song is still being read; the render waits for it.");
                }
            });
        });

        ui.add_space(12.0);
        ui.separator();
        let queued = self.queue.queued();
        ui.horizontal(|ui| {
            caption(ui, "QUEUE");
            ui.label(RichText::new(format!("{queued} waiting")).size(11.5).color(SILVER_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(self.queue.jobs.iter().any(|j| !j.is_active()), egui::Button::new("Clear finished")).clicked() {
                    self.queue.clear_finished();
                }
                let (label, b) = if self.queue.running {
                    ("Pause queue", egui::Button::new("\u{275a}\u{275a}  Pause queue"))
                } else {
                    ("Start queue", egui::Button::new("\u{25b6}  Start queue"))
                };
                if ui.add_enabled(self.queue.running || queued > 0, b).on_hover_text(label).clicked() {
                    self.queue.running = !self.queue.running;
                }
            });
        });
        ui.add_space(2.0);
        if self.queue.jobs.is_empty() {
            hint(ui, "No renders yet. Export starts one right away; Add to queue keeps it for later.");
        }
        let (mut cancel, mut remove) = (None, None);
        egui::ScrollArea::vertical().id_salt("queue_jobs").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
            for j in &self.queue.jobs {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(j.name()).strong().color(Color32::WHITE)).truncate())
                            .on_hover_text(j.out.display().to_string());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let live = matches!(j.status, Status::Queued | Status::Preparing(..) | Status::Rendering(_));
                            if live && ui.small_button("Cancel").clicked() {
                                cancel = Some(j.id);
                            }
                            if !j.is_active() && ui.small_button("Remove").clicked() {
                                remove = Some(j.id);
                            }
                            if matches!(j.status, Status::Done { .. }) && ui.small_button("Show file").clicked() {
                                self.platform.reveal(&j.out);
                            }
                            ui.label(RichText::new(short_format(j.format())).color(SILVER_DIM).size(11.0));
                        });
                    });
                    match &j.status {
                        Status::Queued => {
                            ui.label(RichText::new("Queued").color(SILVER_DIM));
                        }
                        Status::Preparing(..) => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                                ui.label(RichText::new("Preparing (photos, beats)...").color(SILVER_DIM));
                            });
                        }
                        Status::Cancelling(_) => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0).color(CYAN));
                                ui.label(RichText::new("Cancelling...").color(SILVER_DIM));
                            });
                        }
                        Status::Rendering(p) => {
                            let done = p.done.load(Ordering::Relaxed);
                            let total = p.total.load(Ordering::Relaxed).max(1);
                            let secs = p.started.elapsed().as_secs_f64();
                            let fps = done as f64 / secs.max(0.001);
                            let eta = if fps > 0.0 { (total - done.min(total)) as f64 / fps } else { 0.0 };
                            ui.add(egui::ProgressBar::new(done as f32 / total as f32).fill(CYAN_DEEP).text(format!(
                                "{:.0}%  \u{00b7}  {fps:.0} fps  \u{00b7}  {eta:.0} s left",
                                done as f64 * 100.0 / total as f64
                            )));
                        }
                        Status::Done { secs, check } => {
                            ui.label(RichText::new(format!("\u{2713} Done in {secs:.0} s")).color(CYAN));
                            match check {
                                Some(Ok(c)) => {
                                    ui.label(RichText::new(c).size(11.5).color(SILVER_DIM));
                                }
                                Some(Err(e)) => {
                                    ui.add(egui::Label::new(RichText::new(format!("\u{26a0} {e}")).size(11.5).color(AMBER)).wrap());
                                }
                                None => {}
                            }
                        }
                        Status::Failed(e) => {
                            ui.add(egui::Label::new(RichText::new(format!("Failed: {e}")).color(RED)).wrap());
                        }
                        Status::Cancelled => {
                            ui.label(RichText::new("Cancelled").color(SILVER_DIM));
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
        if let Some(id) = cancel {
            self.queue.cancel(id);
        }
        if let Some(id) = remove {
            self.queue.remove(id);
        }
    }
}

fn short_format(f: Format) -> &'static str {
    match f {
        Format::Mp4 => "MP4",
        Format::Mkv => "MKV",
        Format::WebM => "WebM",
        Format::Gif => "GIF",
        Format::PngSeq => "PNG seq",
        Format::ProRes => "ProRes 4444",
        Format::Wav => "WAV",
        Format::Mp3 => "MP3",
        Format::M4a => "M4A",
        Format::Frame => "PNG",
    }
}
