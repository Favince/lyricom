//! Project, Viewer, Properties, Effects & Presets, Cover and Render Queue panels.

use super::preview::Quality;
use super::queue::Status;
use super::theme::*;
use super::timeline::MediaClip;
use super::{State, fmt_time, sync};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, Ui, UiBuilder, Vec2, pos2};
use lyricom::convert::{parse_stamp, strip_stamp};
use lyricom::cover;
use lyricom::export::Format;
use lyricom::project::{CamMove, Effects, Hit, LineFx, MAX_OFFSET_S, Param, Preset, SongClip};
use std::sync::Arc;
use std::sync::atomic::Ordering;

const EFFECT_PARAMS: [Param; 12] = [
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
];

fn full_width(ui: &mut Ui, b: egui::Button) -> egui::Response {
    ui.add_sized([ui.available_width(), 26.0], b)
}

fn seconds(ui: &mut Ui, label: &str, value: &mut f64, lo: f64, hi: f64) -> bool {
    row(ui, label, |ui| ui.add(egui::DragValue::new(value).range(lo..=hi).speed(0.02).fixed_decimals(2).suffix(" s")).changed())
}

/// Two buttons sharing a row.
fn pair(ui: &mut Ui, a: egui::Button<'_>, a_on: bool, b: egui::Button<'_>, b_on: bool) -> (bool, bool) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        let ra = ui.add_enabled(a_on, a.min_size(Vec2::new(w, 24.0))).clicked();
        let rb = ui.add_enabled(b_on, b.min_size(Vec2::new(w, 24.0))).clicked();
        (ra, rb)
    })
    .inner
}

impl State {
    /// Slider + diamond for an animatable value.
    fn param_row(&mut self, ui: &mut Ui, p: Param) {
        let (lo, hi) = p.range();
        let mut v = self.value_at(p);
        let mark = self.key_mark(p);
        row(ui, p.label(), |ui| {
            let w = ui.available_width() - 18.0 - ui.spacing().interact_size.x - ui.spacing().item_spacing.x * 2.0;
            ui.spacing_mut().slider_width = w.max(40.0);
            // egui's default clamping re-rounds the value every frame, which would write a key
            // whenever an animated value sits between keys; Edits only touches what the user changes
            let slider = egui::Slider::new(&mut v, lo..=hi).fixed_decimals(2).clamping(egui::SliderClamping::Edits);
            if ui.add(slider).changed() {
                self.set_value(p, v);
            }
            if key_button(ui, mark).clicked() {
                self.toggle_key(p);
            }
        });
    }

    // ---- Project ----

    pub fn panel_project(&mut self, ui: &mut Ui) {
        let name = self.project.song.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
        egui::Frame::new().fill(FIELD).stroke((1.0, EDGE)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let label = name.as_deref().unwrap_or("No song loaded");
            ui.add(egui::Label::new(RichText::new(label).strong()).truncate()).on_hover_text(label);
            ui.horizontal(|ui| {
                if let Some(song) = self.song_info() {
                    ui.label(RichText::new(fmt_time(song.duration_s * 1000.0)).monospace().color(CYAN));
                } else if self.analyzing.is_some() {
                    ui.spinner();
                    hint(ui, "Analyzing audio");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = if name.is_some() { egui::Button::new("Replace song") } else { primary("Import song") };
                    if ui.add(button).clicked() {
                        self.import_song();
                    }
                });
            });
        });
        text_row(ui, "Title", &mut self.project.look.title, "Track name");
        text_row(ui, "Artist", &mut self.project.look.artist, "Artist name");
        if ui.add_enabled(self.song_info().is_some(), egui::Button::new("Audio timing")).clicked() {
            self.select_media(MediaClip::Audio);
        }

        egui::CollapsingHeader::new(format!("Photos ({})", self.project.photos.len())).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Add photos...").clicked() {
                    self.add_photos();
                }
                if !self.project.photos.is_empty() && ui.button("Remove all").clicked() {
                    self.project.photos.clear();
                    self.project.photo_clips.clear();
                    self.discrete = true;
                }
                if self.photos_loading {
                    ui.spinner();
                }
            });
            let (mut remove, mut swap, mut edit) = (None, None, None);
            let n = self.project.photos.len();
            for (i, p) in self.project.photos.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:>2}", i + 1)).color(SILVER_DIM).monospace());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Timing").clicked() {
                            edit = Some(i);
                        }
                        if ui.small_button("\u{2715}").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("\u{2193}").small()).on_hover_text("Move down").clicked() {
                            swap = Some((i, i + 1));
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("\u{2191}").small()).on_hover_text("Move up").clicked() {
                            swap = Some((i, i - 1));
                        }
                        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(name).color(SILVER)).truncate()).on_hover_text(p.display().to_string());
                        });
                    });
                });
            }
            if let Some(i) = remove {
                self.project.photos.remove(i);
                self.project.photo_clips = std::mem::take(&mut self.project.photo_clips)
                    .into_iter()
                    .filter_map(|(j, clip)| if j == i { None } else { Some((j - usize::from(j > i), clip)) })
                    .collect();
                self.sel_media = None;
                self.discrete = true;
            }
            if let Some((a, b)) = swap {
                self.project.photos.swap(a, b);
                let ca = self.project.photo_clips.remove(&a);
                let cb = self.project.photo_clips.remove(&b);
                self.project.photo_clips.extend(ca.map(|c| (b, c)));
                self.project.photo_clips.extend(cb.map(|c| (a, c)));
                self.sel_media = None;
                self.discrete = true;
            }
            if let Some(i) = edit {
                self.select_media(MediaClip::Photo(i));
            }
            if ui.checkbox(&mut self.project.photo_gray, "Black & white").changed() {
                self.discrete = true;
            }
            if self.project.photos.is_empty() {
                hint(ui, "Photos appear one at a time behind the code, spread across the song.");
            }
        });
    }

    pub fn panel_lyrics(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.button("Import lyrics").on_hover_text("Replace the lyrics with a .txt or .lrc file").clicked() {
                self.import_lyrics();
            }
            if ui.add(outline("Lyrics → code")).on_hover_text("Convert plain lyrics to the code style").clicked() {
                self.lyrics_to_code();
            }
        });
        let sync_h = if self.lyrics_match.is_some() {
            190.0
        } else if self.auto_tab {
            140.0
        } else {
            105.0
        };
        let editor_h = (ui.available_height() - sync_h).clamp(66.0, 220.0);
        egui::ScrollArea::vertical().id_salt("lyric_source").max_height(editor_h).auto_shrink([false, false]).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.project.src)
                    .code_editor()
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste lyrics or LRC timestamps…"),
            );
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.auto_tab, true, "Automatic");
            ui.selectable_value(&mut self.auto_tab, false, "Manual");
        });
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
                    ui.spinner();
                    hint(ui, "Searching for timed lyrics…");
                });
            } else if let Some((query, results)) = &self.lyrics_match
                && self.lyrics_query().as_ref() == Some(query)
                && let Some(selected) = results.get(self.lyrics_choice)
            {
                let label =
                    |r: &super::sync::LyricsMatch| format!("{} · {} · {}", r.track_name, r.artist_name, fmt_time(r.duration * 1000.0));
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
                                "Local file {} · lyric version {}. For an excerpt, set where the local file starts in that version.",
                                fmt_time(song.duration_s * 1000.0),
                                fmt_time(selected.duration * 1000.0)
                            ),
                        );
                    }
                    seconds(ui, "Excerpt starts at", &mut self.lyrics_source_start_s, 0.0, selected.duration);
                }
                if ui.add(primary("Apply synced lyrics")).clicked() {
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
                self.audio_clip().is_some() && !self.tl.cues.is_empty(),
                egui::Button::new("Clear times"),
                self.tl.timed,
            );
            if tap {
                self.start_tap();
            }
            if clear {
                self.clear_times();
            }
            hint(ui, "Tap Space with the song, or drag a lyric clip and refine its start in the Inspector.");
        }
    }

    // ---- Viewer ----

    pub fn panel_viewer(&mut self, ui: &mut Ui) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let bar_h = 34.0;
        let stage = Rect::from_min_max(full.min, pos2(full.right(), full.bottom() - bar_h));
        ui.painter().rect_filled(full.expand(10.0), 0.0, STAGE);

        let h = (stage.height() - 32.0).min((stage.width() - 28.0) * 16.0 / 9.0).max(10.0);
        let img_rect = Rect::from_center_size(stage.center(), Vec2::new(h * 9.0 / 16.0, h));
        ui.painter().rect_filled(img_rect.expand(5.0), 8.0, BG);
        match &self.texture {
            Some(tex) => {
                egui::Image::new(egui::load::SizedTexture::new(tex.id(), img_rect.size())).corner_radius(8.0).paint_at(ui, img_rect);
            }
            None => {
                ui.painter().rect_filled(img_rect, 8.0, Color32::from_rgb(0x0b, 0x0d, 0x0f));
            }
        }
        ui.painter().rect_stroke(img_rect, 8.0, egui::Stroke::new(1.0, EDGE), egui::StrokeKind::Outside);
        let click = ui.interact(img_rect, ui.scope_id().with("viewer_click"), Sense::click());
        if click.clicked() {
            self.toggle_play();
        }
        click.on_hover_text("Click to play / pause");

        let bar = Rect::from_min_max(pos2(full.left(), full.bottom() - bar_h), full.max);
        ui.painter().hline(bar.x_range(), bar.top(), egui::Stroke::new(1.0, EDGE));
        let (start, end) = self.editor_span();
        let now = self.now_t();
        ui.scope_builder(UiBuilder::new().max_rect(bar.shrink2(Vec2::new(4.0, 4.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("\u{23ee}").size(14.0)).min_size(Vec2::new(30.0, 24.0)))
                .on_hover_text("Back to start")
                .clicked()
            {
                self.seek(start);
            }
            let label = if self.playing { "\u{275a}\u{275a}  Pause" } else { "\u{25b6}  Play" };
            let b = if self.playing { egui::Button::new(RichText::new(label).strong()) } else { primary(label) };
            if ui.add(b.min_size(Vec2::new(84.0, 24.0))).on_hover_text("Space").clicked() {
                self.toggle_play();
            }
            ui.add_space(6.0);
            ui.label(RichText::new(fmt_time(now - start)).monospace().size(13.0).color(Color32::WHITE));
            ui.label(RichText::new(format!("/ {}", fmt_time(end - start))).monospace().size(13.0).color(SILVER_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("quality").width(84.0).selected_text(self.quality.label()).show_ui(ui, |ui| {
                    for q in Quality::ALL {
                        if ui.selectable_value(&mut self.quality, q, q.label()).changed() {
                            self.preview.dirty = true;
                        }
                    }
                });
                ui.label(RichText::new("Preview").color(SILVER_DIM));
                ui.add_space(8.0);
                let lp = egui::Button::new(RichText::new("\u{21bb} Loop").color(if self.loop_on { CYAN } else { SILVER_DIM }))
                    .selected(self.loop_on);
                if ui.add(lp).on_hover_text("Play the video on repeat").clicked() {
                    self.loop_on = !self.loop_on;
                }
            });
        });
    }

    // ---- Properties ----

    pub fn panel_properties(&mut self, ui: &mut Ui) {
        if let Some(clip) = self.sel_media {
            self.media_properties(ui, clip);
            return;
        }
        if let Some(i) = self.sel_line.filter(|&i| i < self.tl.lines.len()) {
            self.line_properties(ui, i);
            return;
        }
        if let Some((ti, ki)) = self.sel_key
            && let Some(k) = self.project.keys.get(ti).and_then(|tr| tr.keys.get(ki)).copied()
        {
            let label = self.project.keys[ti].param.label();
            egui::Frame::new().fill(CYAN_DIM).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("\u{25c6}").color(CYAN));
                    ui.label(RichText::new(format!("{label} key at {}", fmt_time(k.t - self.span().0))).color(Color32::WHITE));
                });
                ui.horizontal(|ui| {
                    for e in lyricom::project::Ease::ALL {
                        if ui.add(egui::Button::new(e.label()).selected(k.ease == e)).clicked() {
                            self.project.keys[ti].keys[ki].ease = e;
                            self.discrete = true;
                        }
                    }
                    if ui.button("Delete").clicked() {
                        self.remove_key(ti, ki);
                    }
                });
            });
            ui.add_space(4.0);
        }
        section(ui, "Camera", |ui| {
            self.param_row(ui, Param::Motion);
            self.param_row(ui, Param::Depth);
        });
        section(ui, "Typing", |ui| {
            row(ui, "Speed", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 112.0).max(40.0);
                ui.add(
                    egui::Slider::new(&mut self.project.speed, 20.0..=200.0)
                        .suffix(" ms/char")
                        .fixed_decimals(0)
                        .clamping(egui::SliderClamping::Edits),
                );
            });
            row(ui, "Line pause", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 112.0).max(40.0);
                ui.add(
                    egui::Slider::new(&mut self.project.pause, 0.0..=2500.0)
                        .suffix(" ms")
                        .fixed_decimals(0)
                        .clamping(egui::SliderClamping::Edits),
                )
                .on_hover_text("Pause after each line when the lyrics have no times");
            });
        });
        section(ui, "Editor look", |ui| {
            text_row(ui, "File name", &mut self.project.look.file_name, "lyrics.js");
            let l = &mut self.project.look;
            let mut c = false;
            c |= ui.checkbox(&mut l.frame, "Editor frame (tabs, minimap, status bar)").changed();
            c |= ui.checkbox(&mut l.suggest, "Autocomplete popup").changed();
            c |= ui.checkbox(&mut l.errors, "Red error squiggles").changed();
            if c {
                self.project.cam.framed = self.project.look.frame;
                self.discrete = true;
            }
        });
        section(ui, "Start & finish", |ui| {
            let l = &mut self.project.look;
            let mut c = false;
            c |= ui.checkbox(&mut l.fade, "Fade in and out (video and sound)").changed();
            c |= ui.checkbox(&mut l.intro, "Intro card (now playing)").changed();
            c |= ui.checkbox(&mut l.outro, "Outro card (title and handle)").changed();
            self.discrete |= c;
        });
        section(ui, "Watermark", |ui| {
            text_row(ui, "Handle", &mut self.project.look.watermark, "@yourname");
        });
        section(ui, "Photos", |ui| {
            self.param_row(ui, Param::PhotoStrength);
        });
    }

    fn media_properties(&mut self, ui: &mut Ui, clip: MediaClip) {
        ui.horizontal(|ui| {
            ui.heading(match clip {
                MediaClip::Audio => "Audio clip",
                MediaClip::Photo(_) => "Photo clip",
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    self.sel_media = None;
                }
            });
        });
        match clip {
            MediaClip::Audio => {
                let Some(duration) = self.song_info().map(|s| s.duration_s.min(MAX_OFFSET_S)).filter(|&s| s > 0.0) else { return };
                let mut c = self.audio_clip().unwrap_or(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration });
                c.out_s = c.out_s.min(duration);
                let min = (c.out_s - c.in_s).clamp(0.0, 0.05);
                let mut changed = seconds(ui, "Timeline start", &mut c.start_s, 0.0, MAX_OFFSET_S);
                changed |= seconds(ui, "Source in", &mut c.in_s, 0.0, (c.out_s - min).max(0.0));
                changed |= seconds(ui, "Source out", &mut c.out_s, (c.in_s + min).min(duration), duration);
                if changed && c.out_s > c.in_s {
                    self.set_audio_clip(c, false);
                }
                hint(ui, "Drag the waveform to move it. Drag either edge to trim.");
                if ui.button("Use full song").clicked() {
                    self.set_audio_clip(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration }, true);
                }
            }
            MediaClip::Photo(i) => {
                let Some(path) = self.project.photos.get(i) else { return };
                ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate());
                let mut c = self.project.photo_clip(&self.tl, i);
                c.start_s = c.start_s.clamp(0.0, MAX_OFFSET_S - 0.05);
                c.end_s = c.end_s.clamp(c.start_s + 0.05, MAX_OFFSET_S);
                let mut changed = seconds(ui, "Show at", &mut c.start_s, 0.0, c.end_s - 0.05);
                changed |= seconds(ui, "Hide at", &mut c.end_s, c.start_s + 0.05, MAX_OFFSET_S);
                if changed {
                    self.project.photo_clips.insert(i, c);
                }
                hint(ui, "Drag the clip to move it. Drag an edge to change its duration.");
                if ui.add_enabled(self.project.photo_clips.contains_key(&i), egui::Button::new("Use automatic timing")).clicked() {
                    self.project.photo_clips.remove(&i);
                    self.discrete = true;
                }
            }
        }
    }

    fn line_properties(&mut self, ui: &mut Ui, i: usize) {
        let mut lines = sync::source_lines(&self.project.src);
        let Some(line) = lines.get_mut(i) else { return };
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Lyric line {}", i + 1)).strong().size(16.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("\u{2715}").on_hover_text("Back to project settings (Esc)").clicked() {
                    self.sel_line = None;
                }
            });
        });
        let mut text = strip_stamp(line).to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("lyric_text", i))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text("Lyric text"),
            )
            .changed()
        {
            let prefix = parse_stamp(line).map_or("", |(_, n)| &line[..n]);
            *line = format!("{prefix}{text}");
            self.project.src = lines.join("\n");
        }

        if let Some((start, lo, hi)) = self.cue_bounds(i) {
            section(ui, "Timing", |ui| {
                let mut time = start;
                let response = row(ui, "Song time", |ui| {
                    ui.add(egui::DragValue::new(&mut time).range(lo..=hi).speed(0.01).fixed_decimals(2).suffix(" s"))
                        .on_hover_text("Enter the start in seconds, measured from the start of the song")
                });
                if response.changed() {
                    self.move_cue(i, time, !response.dragged());
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Set at playhead").clicked() {
                        self.move_cue(i, self.song_s(self.now_t()), true);
                    }
                    if ui.button("−0.10 s").clicked() {
                        self.move_cue(i, start - 0.1, true);
                    }
                    if ui.button("+0.10 s").clicked() {
                        self.move_cue(i, start + 0.1, true);
                    }
                });
            });
        }

        let before = self.project.lines.get(&i).copied().unwrap_or_default();
        let mut fx = before;
        let mut discrete = false;
        section(ui, "Line overrides", |ui| {
            row(ui, "Hit", |ui| {
                egui::ComboBox::from_id_salt("line_hit").width(ui.available_width()).selected_text(fx.hit.label()).show_ui(ui, |ui| {
                    for h in Hit::ALL {
                        discrete |= ui.selectable_value(&mut fx.hit, h, h.label()).changed();
                    }
                });
            });
            row(ui, "Emphasis", |ui| {
                let mut on = fx.color.is_some();
                if ui.checkbox(&mut on, "").changed() {
                    fx.color = on.then_some(fx.color.unwrap_or([255, 92, 92]));
                    discrete = true;
                }
                let mut c = fx.color.unwrap_or([255, 92, 92]);
                ui.add_enabled_ui(on, |ui| {
                    if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() {
                        fx.color = Some(c);
                    }
                });
                ui.label(RichText::new(if on { "text color" } else { "off" }).color(SILVER_DIM));
            });
            row(ui, "Typing time \u{00d7}", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 56.0).max(40.0);
                ui.add(egui::Slider::new(&mut fx.speed, 0.25..=3.0).fixed_decimals(2).clamping(egui::SliderClamping::Edits));
            });
            hint(ui, "Scales the ms per char on this line: 2\u{00d7} types it twice as slowly.");
            row(ui, "Camera move", |ui| {
                egui::ComboBox::from_id_salt("line_cam").width(ui.available_width()).selected_text(fx.camera.label()).show_ui(ui, |ui| {
                    for m in CamMove::ALL {
                        discrete |= ui.selectable_value(&mut fx.camera, m, m.label()).changed();
                    }
                });
            });
            ui.add_space(4.0);
            if ui.add_enabled(fx != LineFx::default(), egui::Button::new("Clear line overrides")).clicked() {
                fx = LineFx::default();
                discrete = true;
            }
        });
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
            hint(ui, &format!("{n} line(s) have overrides. They are tied to line numbers, so re-check them after editing the lyrics."));
        }
    }

    // ---- Effects & Presets ----

    pub fn panel_effects(&mut self, ui: &mut Ui) {
        section(ui, "Presets", |ui| {
            let cols = 3;
            let w = (ui.available_width() - ui.spacing().item_spacing.x * (cols - 1) as f32) / cols as f32;
            egui::Grid::new("presets").spacing([ui.spacing().item_spacing.x, 5.0]).show(ui, |ui| {
                for (n, p) in Preset::ALL.into_iter().enumerate() {
                    let on = self.project.fx == Effects::preset(p);
                    let b = egui::Button::new(RichText::new(p.label()).color(if on { Color32::WHITE } else { SILVER }))
                        .selected(on)
                        .min_size(Vec2::new(w, 26.0));
                    if ui.add(b).on_hover_text("Sets all effects; removes effect keyframes").clicked() {
                        // keyframes would override the preset's values, so they go too (like Reset effects)
                        self.project.fx = Effects::preset(p);
                        self.project.keys.retain(|tr| !EFFECT_PARAMS.contains(&tr.param));
                        self.sel_key = None;
                        self.key_drag = None;
                        self.discrete = true;
                    }
                    if n % cols == cols - 1 {
                        ui.end_row();
                    }
                }
            });
        });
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
        section(ui, "Grade", |ui| {
            for p in [Param::Contrast, Param::Saturation, Param::Warmth] {
                self.param_row(ui, p);
            }
        });
        section(ui, "Beat sync", |ui| {
            self.param_row(ui, Param::BeatPulse);
            let n = self.beats.len();
            hint(ui, &if n > 0 { format!("{n} beats found in the song.") } else { "Import a song to find its beats.".to_string() });
        });
        ui.add_space(4.0);
        if full_width(ui, egui::Button::new("Reset effects")).clicked() {
            self.project.fx = Effects::default();
            self.project.keys.retain(|tr| !EFFECT_PARAMS.contains(&tr.param));
            self.sel_key = None;
            self.key_drag = None;
            self.discrete = true;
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
                self.discrete |= ui.checkbox(&mut self.project.cover.sizes[k], size.label()).changed();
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
                    ui.spinner();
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
    fn refresh_cover(&mut self) {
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

    // ---- Render Queue ----

    pub fn panel_queue(&mut self, ui: &mut Ui) {
        section(ui, "New render", |ui| {
            row(ui, "Format", |ui| {
                let cur = self.project.export.format;
                egui::ComboBox::from_id_salt("format").width(ui.available_width()).selected_text(cur.label()).show_ui(ui, |ui| {
                    for f in Format::ALL {
                        self.discrete |= ui.selectable_value(&mut self.project.export.format, f, f.label()).changed();
                    }
                });
            });
            let fmt = self.project.export.format;
            row(ui, "Audio", |ui| {
                let mut on = self.project.export.with_audio && fmt.has_audio();
                if ui.add_enabled(fmt.has_audio(), egui::Checkbox::new(&mut on, "Include the song")).changed() {
                    self.project.export.with_audio = on;
                    self.discrete = true;
                }
            });
            row(ui, "Output", |ui| {
                if ui.button("Browse...").clicked() {
                    self.pick_output();
                }
                let out = self.queue.out.as_ref().filter(|_| self.queue.out_fmt == Some(fmt));
                let text =
                    out.and_then(|o| o.file_name()).map_or_else(|| "ask when adding".to_string(), |n| n.to_string_lossy().to_string());
                ui.add(egui::Label::new(RichText::new(text).color(if out.is_some() { SILVER } else { MUTED })).truncate());
            });
            let (start, end) = self.span();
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
            if fmt == Format::PngSeq {
                hint(ui, "PNG frames go into a new folder; no audio.");
            }
            if !self.project.export.with_audio && fmt.has_audio() {
                hint(ui, "Without the song you can add the official sound inside TikTok / Reels, which is safer for copyright.");
            }
            if full_width(ui, primary("Add to queue")).on_hover_text("Ctrl+M").clicked() {
                self.add_to_queue();
            }
        });

        let queued = self.queue.queued();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (label, b) = if self.queue.running {
                ("Pause queue", egui::Button::new("\u{275a}\u{275a}  Pause queue"))
            } else {
                ("Start queue", primary("\u{25b6}  Start queue"))
            };
            if ui.add_enabled(self.queue.running || queued > 0, b.min_size(Vec2::new(130.0, 26.0))).on_hover_text(label).clicked() {
                self.queue.running = !self.queue.running;
            }
            ui.label(RichText::new(format!("{queued} waiting")).color(SILVER_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Clear finished").clicked() {
                    self.queue.clear_finished();
                }
            });
        });
        if self.queue.running {
            hint(ui, "Jobs render one at a time; new jobs start on their own.");
        }
        ui.add_space(4.0);
        if self.queue.jobs.is_empty() {
            hint(ui, "No renders yet. Pick a format above and Add to queue.");
        }
        let (mut cancel, mut remove) = (None, None);
        for j in &self.queue.jobs {
            egui::Frame::new()
                .fill(Color32::from_rgb(0x12, 0x17, 0x1b))
                .stroke(egui::Stroke::new(1.0, EDGE))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(j.name()).strong().color(Color32::WHITE)).truncate())
                            .on_hover_text(j.out.display().to_string());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(short_format(j.format())).color(SILVER_DIM).size(11.0));
                        });
                    });
                    match &j.status {
                        Status::Queued => {
                            ui.label(RichText::new("Queued").color(SILVER_DIM));
                        }
                        Status::Preparing(..) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Preparing (photos, beats)...").color(SILVER_DIM));
                            });
                        }
                        Status::Cancelling(_) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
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
                        Status::Done { secs } => {
                            ui.label(RichText::new(format!("\u{2713} Done in {secs:.0} s")).color(CYAN));
                        }
                        Status::Failed(e) => {
                            ui.add(egui::Label::new(RichText::new(format!("Failed: {e}")).color(RED)).wrap());
                        }
                        Status::Cancelled => {
                            ui.label(RichText::new("Cancelled").color(SILVER_DIM));
                        }
                    }
                    ui.horizontal(|ui| {
                        let live = matches!(j.status, Status::Queued | Status::Preparing(..) | Status::Rendering(_));
                        if live && ui.small_button("Cancel").clicked() {
                            cancel = Some(j.id);
                        }
                        if !j.is_active() && ui.small_button("Remove").clicked() {
                            remove = Some(j.id);
                        }
                        if matches!(j.status, Status::Done { .. }) && ui.small_button("Open folder").clicked() {
                            reveal(&j.out);
                        }
                    });
                });
            ui.add_space(2.0);
        }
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
    }
}

/// Shows a file in Explorer (or opens the folder of a PNG sequence).
fn reveal(path: &std::path::Path) {
    let mut cmd = std::process::Command::new("explorer");
    if path.is_dir() {
        cmd.arg(path);
    } else {
        // explorer parses its own command line: quote the path so spaces and commas survive
        #[cfg(windows)]
        std::os::windows::process::CommandExt::raw_arg(&mut cmd, format!("/select,\"{}\"", path.display()));
        #[cfg(not(windows))]
        cmd.arg(format!("/select,{}", path.display()));
    }
    let _ = cmd.spawn();
}
