//! Sheet contents: Lyrics (with Tap sync), Project, Effects, Camera, Cover, Export, Presets,
//! Add keyframe, and the inspectors for a selected lyric line, key, song, photo or cards.

use super::editor::keep_focus_visible;
use super::widgets::*;
use super::{ExportRun, Mobile, Sheet};
use crate::fmt_time;
use crate::preview::Quality;
use crate::queue::Status;
use crate::sync;
use crate::theme::KeyMark;
use eframe::egui::{self, Align2, Color32, FontId, Id, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use lyricom::convert::{parse_stamp, strip_stamp};
use lyricom::cover;
use lyricom::export::Format;
use lyricom::project::{
    self, CamMove, Ease, Effects, Hit, LineFx, LineTransition, MAX_OFFSET_S, PULSE_BPM_RANGE, Param, Preset, SongClip, TextAnim, Transition,
};
use std::sync::atomic::Ordering;

const EMPHASIS: [[u8; 3]; 6] = [[255, 92, 92], [245, 197, 66], [34, 211, 238], [139, 108, 224], [72, 216, 150], [255, 255, 255]];

impl Mobile {
    /// A ruler for an animatable value, with its keyframe diamond.
    fn param(&mut self, ui: &mut Ui, p: Param) {
        let mut v = self.st.value_at(p);
        let out = ruler(ui, p.label(), &mut v, p.range(), &f2, Some(self.st.key_mark(p)));
        if out.changed {
            self.st.set_value(p, v);
        }
        if out.key {
            self.st.toggle_key(p);
            let added = self.st.key_mark(p) == KeyMark::Here;
            self.st.status = format!("{} key {} at {}", p.label(), if added { "added" } else { "removed" }, self.clock());
        }
    }

    // ---- full-screen sheets ----

    pub(super) fn full_sheet(&mut self, ui: &mut Ui, safe: Rect, s: Sheet) {
        let head = Rect::from_min_size(safe.min, vec2(safe.width(), 56.0));
        let (back, _) = header(ui, head, Icon::Back, s.title(), None);
        if back {
            self.st.finish_tap();
            self.sheet = None;
            return;
        }
        let body = Rect::from_min_max(pos2(safe.left() + 16.0, head.bottom()), pos2(safe.right() - 16.0, safe.bottom()));
        if s == Sheet::Lyrics && self.st.tap.is_some() {
            self.tap_screen(ui, body);
            return;
        }
        let mut cui = child(ui, body);
        let moved = self.keyboard_moved;
        egui::ScrollArea::vertical().id_salt(("sheet", s.title())).auto_shrink([false, false]).show(&mut cui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(4.0);
            match s {
                Sheet::Lyrics => self.lyrics_sheet(ui, moved),
                Sheet::Project => self.project_sheet(ui),
                Sheet::Cover => self.cover_sheet(ui),
                Sheet::Export => self.export_sheet(ui),
                _ => self.sheet_body(ui, s),
            }
            ui.add_space(32.0);
            if s != Sheet::Lyrics {
                keep_focus_visible(ui, moved);
            }
        });
    }

    fn lyrics_sheet(&mut self, ui: &mut Ui, keyboard_moved: bool) {
        let idle = self.st.tap.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            if pill(ui, Some(Icon::Paste), "Paste", Tone::Secondary, idle).clicked() {
                match self.st.platform.clipboard_text().filter(|t| !t.trim().is_empty()) {
                    Some(t) => {
                        self.st.replace_lyrics(t);
                        self.st.status = "Pasted the lyrics.".into();
                    }
                    None => self.st.status = "The clipboard is empty.".into(),
                }
            }
            if pill(ui, Some(Icon::Copy), "Copy", Tone::Secondary, true).clicked() {
                self.st.platform.set_clipboard_text(&self.st.project.src);
                self.st.status = "Copied the lyrics.".into();
            }
            if pill(ui, Some(Icon::File), "Import", Tone::Secondary, idle && self.st.picking.is_none()).clicked() {
                self.st.import_lyrics();
            }
            if pill(ui, Some(Icon::Lines), "Sample", Tone::Secondary, idle).clicked() {
                self.st.replace_lyrics(project::SAMPLE.into());
                self.st.status = "Sample lyrics. Tap To code to turn them into code.".into();
            }
            if pill(ui, Some(Icon::Code), "To code", Tone::Primary, idle).clicked() {
                self.st.lyrics_to_code();
            }
        });
        ui.add_space(6.0);
        let out = egui::TextEdit::multiline(&mut self.st.project.src)
            .code_editor()
            .font(FontId::monospace(14.0))
            .desired_rows(12)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::same(12))
            .hint_text(RichText::new("Paste lyrics or LRC timestamps\u{2026}").color(FAINT))
            .show(ui);
        if keyboard_moved
            && out.response.has_focus()
            && let Some(c) = out.cursor_range
        {
            let r = out.galley.pos_from_cursor(c.primary).translate(out.galley_pos.to_vec2());
            ui.scroll_to_rect(r.expand(24.0), Some(egui::Align::Center));
        }
        let cues = self.st.tl.cues.len();
        note(ui, &format!("{cues} lines \u{00b7} {}", if self.st.tl.timed { "timed" } else { "not timed yet" }));
        ui.add_space(8.0);
        group(ui, "Sync with the song", |ui| {
            let can_tap = self.st.audio_clip().is_some() && cues > 0;
            if big_button(ui, Some(Icon::Tap), "Tap sync", Tone::Primary, can_tap && idle).clicked() {
                self.st.start_tap();
            }
            ui.add_space(4.0);
            match button_row(
                ui,
                &[
                    (Some(Icon::Clock), "Estimate", Tone::Secondary, can_tap),
                    (Some(Icon::Close), "Clear times", Tone::Secondary, self.st.tl.timed),
                ],
            ) {
                Some(0) => self.st.estimate_times(),
                Some(1) => self.st.clear_times(),
                _ => {}
            }
            note(
                ui,
                if can_tap {
                    "Tap sync plays the song: tap the big button as each line starts. Estimate spreads untimed lines over the beats."
                } else {
                    "Add a song first (+, then Song) to sync the lines to it."
                },
            );
        });
        // offline Whisper auto sync (sync/autosync_ui.rs)
        group(ui, "Auto sync (offline)", |ui| self.st.phone_autosync(ui));
    }

    /// Tap sync: the next line, a huge TAP button, and Stop.
    fn tap_screen(&mut self, ui: &mut Ui, body: Rect) {
        let Some(t) = &self.st.tap else { return };
        let idx = t.targets[t.idx];
        let clean = |s: &str| s.trim_start_matches('!').replace('~', "").trim().to_string();
        let mut next = clean(&t.lines[idx]);
        if let Some(cont) = t.lines.get(idx + 1).filter(|l| l.starts_with('+')) {
            next = format!("{next}  {}", cont[1..].trim());
        }
        let after = t.targets.get(t.idx + 1).map(|&k| clean(&t.lines[k])).unwrap_or_default();
        let progress = format!("Line {} of {}", t.idx + 1, t.targets.len());
        let elapsed = fmt_time((t.clip.in_s + t.started.elapsed().as_secs_f64()) * 1000.0);
        ui.ctx().request_repaint();
        let p = ui.painter();
        p.text(pos2(body.left(), body.top() + 20.0), Align2::LEFT_CENTER, progress, FontId::proportional(15.0), YELLOW);
        p.text(pos2(body.right(), body.top() + 20.0), Align2::RIGHT_CENTER, elapsed, FontId::monospace(15.0), DIM);
        let g = p.layout(next, FontId::proportional(24.0), TEXT, body.width());
        let ty = body.top() + 52.0;
        p.galley(pos2(body.center().x - g.size().x / 2.0, ty), g.clone(), TEXT);
        let g2 = p.layout(after, FontId::proportional(15.0), FAINT, body.width());
        p.galley(pos2(body.center().x - g2.size().x / 2.0, ty + g.size().y + 10.0), g2, FAINT);

        let stop_h = 52.0;
        let room = Rect::from_min_max(pos2(body.left(), ty + g.size().y + 40.0), pos2(body.right(), body.bottom() - stop_h - 24.0));
        let d = room.width().min(room.height()).clamp(120.0, 240.0);
        let tap = Rect::from_center_size(room.center(), Vec2::splat(d));
        let resp = ui.interact(tap, Id::unique("tap_button"), Sense::click());
        // a tap counts when the finger lands, not when it lifts
        let pressed = ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| tap.contains(p)));
        let down = resp.is_pointer_button_down_on();
        p.circle_filled(tap.center(), d / 2.0 + 10.0, YELLOW.gamma_multiply(0.14));
        p.circle_filled(tap.center(), d / 2.0 * if down { 0.96 } else { 1.0 }, YELLOW);
        p.text(tap.center(), Align2::CENTER_CENTER, "TAP", FontId::proportional(d * 0.2), INK);
        let stop = Rect::from_min_size(pos2(body.left(), body.bottom() - stop_h - 12.0), vec2(body.width(), stop_h));
        let mut sui = child(ui, stop);
        let stopped = big_button(&mut sui, Some(Icon::Check), "Stop & keep taps", Tone::Secondary, true).clicked();
        if pressed {
            self.st.tap_now();
        } else if stopped {
            self.st.finish_tap();
        }
    }

    fn project_sheet(&mut self, ui: &mut Ui) {
        group(ui, "Song", |ui| {
            let name = self.st.project.song.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
            let detail = match (self.st.song_info(), self.st.analyzing.is_some()) {
                (Some(s), _) => format!("{} \u{00b7} {} beats", fmt_time(s.duration_s * 1000.0), s.onsets.len()),
                (None, true) => "Reading the song\u{2026}".into(),
                _ => "MP3, M4A, WAV or a video's sound".into(),
            };
            ui.label(RichText::new(name.as_deref().unwrap_or("No song")).size(16.0).color(TEXT));
            note(ui, &detail);
            let label = if name.is_some() { "Replace song" } else { "Pick a song" };
            if big_button(
                ui,
                Some(Icon::Music),
                label,
                if name.is_some() { Tone::Secondary } else { Tone::Primary },
                self.st.picking.is_none(),
            )
            .clicked()
            {
                self.st.import_song();
            }
            if let Some(d) = self.st.song_info().map(|s| s.duration_s) {
                let mut v = self.st.project.offset_s as f32;
                if ruler(ui, "Lyrics start at (untimed lyrics)", &mut v, (0.0, d.min(MAX_OFFSET_S) as f32), &secs, None).changed {
                    self.st.project.offset_s = f64::from(v);
                }
            }
        });
        group(ui, "Title & artist", |ui| {
            field(ui, "Title", &mut self.st.project.look.title, "Song title");
            field(ui, "Artist", &mut self.st.project.look.artist, "Artist name");
        });
        group(ui, "Typing", |ui| {
            let mut speed = self.st.project.speed as f32;
            if ruler(ui, "Speed (ms per character)", &mut speed, (20.0, 200.0), &|v| format!("{v:.0}"), None).changed {
                self.st.project.speed = f64::from(speed.round());
            }
            let mut pause = self.st.project.pause as f32;
            if ruler(ui, "Pause between lines (untimed)", &mut pause, (0.0, 2500.0), &|v| format!("{v:.0}ms"), None).changed {
                self.st.project.pause = f64::from((pause / 10.0).round() * 10.0);
            }
        });
        group(ui, "Editor look", |ui| {
            field(ui, "File name", &mut self.st.project.look.file_name, "lyrics.js");
            ui.add_space(4.0);
            let l = &mut self.st.project.look;
            let mut c = switch_row(ui, "Editor frame (tabs, minimap)", &mut l.frame);
            c |= switch_row(ui, "Autocomplete popup", &mut l.suggest);
            c |= switch_row(ui, "Red error squiggles", &mut l.errors);
            if c {
                self.st.project.cam.framed = self.st.project.look.frame;
                self.st.discrete = true;
            }
        });
        group(ui, "Start & finish", |ui| {
            let l = &mut self.st.project.look;
            let mut c = switch_row(ui, "Fade in and out", &mut l.fade);
            c |= switch_row(ui, "Intro card (now playing)", &mut l.intro);
            c |= switch_row(ui, "Outro card (title, handle)", &mut l.outro);
            self.st.discrete |= c;
        });
        group(ui, "Line transition", |ui| {
            let tr = &mut self.st.project.look.transition;
            let labels: Vec<&str> = LineTransition::ALL.iter().map(|k| k.label()).collect();
            if let Some(k) = chips(ui, &labels, LineTransition::ALL.iter().position(|k| *k == tr.kind)) {
                tr.kind = LineTransition::ALL[k];
                self.st.discrete = true;
            }
            if tr.kind != LineTransition::None {
                ruler(ui, "Transition time", &mut tr.secs, Transition::SECS_RANGE, &secs, None);
            }
            note(ui, "How the earlier lines make way when a new line starts. A line can pick its own in Line FX.");
        });
        group(ui, "Watermark", |ui| {
            field(ui, "Handle", &mut self.st.project.look.watermark, "@yourname");
        });
        group(ui, "Preview quality", |ui| {
            let labels: Vec<&str> = Quality::ALL.iter().map(|q| q.label()).collect();
            if let Some(k) = chips(ui, &labels, Some(self.st.quality.index())) {
                self.st.quality = Quality::ALL[k];
                self.st.preview.dirty = true;
            }
            note(ui, "Lower quality keeps playback smooth on slower phones. Exports are always full quality.");
        });
    }

    fn cover_sheet(&mut self, ui: &mut Ui) {
        self.st.refresh_cover();
        if let Some(tex) = &self.st.cover_tex {
            let [w, h] = tex.size();
            let show_h = 240.0f32;
            let show_w = (show_h * w as f32 / h as f32).min(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), vec2(show_w, show_w * h as f32 / w as f32)))
                        .corner_radius(10.0),
                );
            });
            ui.add_space(8.0);
        }
        group(ui, "Text", |ui| {
            field(ui, "Title", &mut self.st.project.look.title, "Song title");
            field(ui, "Artist", &mut self.st.project.look.artist, "optional");
            field(ui, "Hook", &mut self.st.project.cover.hook, "optional, e.g. await(december);");
            let n = self.st.tl.lines.len().max(1) as f32;
            let mut v = self.st.project.cover.line as f32;
            let fmt = |v: f32| if v.round() < 1.0 { "auto".to_string() } else { format!("{:.0}", v.round()) };
            if ruler(ui, "Featured code line", &mut v, (0.0, n), &fmt, None).changed {
                self.st.project.cover.line = v.round() as usize;
            }
        });
        group(ui, "Sizes", |ui| {
            for (k, size) in cover::Size::ALL.iter().enumerate() {
                self.st.discrete |= switch_row(ui, size.label(), &mut self.st.project.cover.sizes[k]);
            }
        });
        group(ui, "AI writer", |ui| {
            field(ui, "Server URL", &mut self.st.ai.base_url, "http://localhost:20128/v1");
            caption(ui, "API key");
            ui.add(
                egui::TextEdit::singleline(&mut self.st.ai.api_key)
                    .password(true)
                    .hint_text(RichText::new("if the server needs one").color(FAINT))
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(12, 13)),
            );
            field(ui, "Model", &mut self.st.ai.model, "model id");
            if !self.st.ai_models.is_empty() {
                let models: Vec<String> = self.st.ai_models.iter().take(12).cloned().collect();
                let labels: Vec<&str> = models.iter().map(String::as_str).collect();
                if let Some(k) = chips(ui, &labels, models.iter().position(|m| *m == self.st.ai.model)) {
                    self.st.ai.model = models[k].clone();
                }
            }
            ui.add_space(4.0);
            let idle = !self.st.ai_busy;
            match button_row(
                ui,
                &[(None, "Fetch models", Tone::Secondary, idle), (Some(Icon::Sparkle), "Write with AI", Tone::Secondary, idle)],
            ) {
                Some(0) => self.st.ai_fetch_models(),
                Some(1) => self.st.ai_write_cover(),
                _ => {}
            }
            if self.st.ai_busy {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(16.0).color(YELLOW));
                    ui.label(RichText::new("Asking the AI\u{2026}").color(DIM));
                });
            }
            note(ui, "Fills the title, hook, line and caption. Sends the code text, title and artist to that server.");
        });
        group(ui, "Caption", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.st.project.cover.caption)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::same(12))
                    .hint_text(RichText::new("post caption + #hashtags").color(FAINT)),
            );
            if pill(ui, Some(Icon::Copy), "Copy caption", Tone::Secondary, !self.st.project.cover.caption.is_empty()).clicked() {
                self.st.platform.set_clipboard_text(&self.st.project.cover.caption);
                self.st.status = "Caption copied.".into();
            }
        });
        ui.add_space(8.0);
        if big_button(ui, Some(Icon::Image), "Save covers to gallery", Tone::Primary, self.st.picking.is_none()).clicked() {
            self.st.save_covers();
        }
    }

    fn export_sheet(&mut self, ui: &mut Ui) {
        let (start, end) = self.st.span();
        egui::Frame::new().fill(PANEL).corner_radius(16.0).inner_margin(16.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(if self.st.project.look.title.trim().is_empty() { "Untitled" } else { self.st.project.look.title.trim() })
                    .size(17.0)
                    .color(TEXT),
            );
            note(ui, &format!("1080 \u{00d7} 1920  \u{00b7}  60 fps  \u{00b7}  {}", fmt_time(end - start)));
        });
        ui.add_space(10.0);
        let running =
            self.export.as_ref().and_then(|r| r.id).and_then(|id| self.st.queue.jobs.iter().find(|j| j.id == id)).map(|j| j.is_active());
        let busy = running == Some(true) || self.export.as_ref().is_some_and(|r| r.id.is_none() && self.st.picking.is_some());
        let formats = [Format::Mp4, Format::Gif, Format::M4a, Format::Frame, Format::PngSeq];
        let mut fmt = if formats.contains(&self.st.project.export.format) { self.st.project.export.format } else { Format::Mp4 };
        caption(ui, "Format");
        let labels = ["MP4 video", "GIF", "M4A audio", "PNG frame", "PNG sequence"];
        if let Some(k) = chips(ui, &labels, formats.iter().position(|f| *f == fmt)).filter(|_| !busy) {
            fmt = formats[k];
            if self.st.project.export.format != fmt {
                self.st.project.export.format = fmt;
                self.st.discrete = true;
            }
        }
        ui.add_space(4.0);
        match fmt {
            Format::Mp4 => {
                let mut on = self.st.project.export.with_audio;
                if switch_row(ui, "Include the song", &mut on) && !busy {
                    self.st.project.export.with_audio = on;
                    self.st.discrete = true;
                }
                if !on {
                    note(ui, "Without the song you can add the official sound in TikTok or Reels, which is safer for copyright.");
                }
            }
            Format::Gif => {
                caption(ui, "Speed");
                let rates = [15u32, 20, 25, 30];
                let cur = rates.iter().position(|&r| r == self.st.project.export.gif_fps);
                if let Some(k) = chips(ui, &["15 fps", "20 fps", "25 fps", "30 fps"], cur).filter(|_| !busy) {
                    self.st.project.export.gif_fps = rates[k];
                    self.st.discrete = true;
                }
                note(ui, "540 px wide, no sound. Saved to Pictures/Lyricom.");
                if end - start > 30_000.0 {
                    ui.label(
                        RichText::new(format!(
                            "Long GIF: {:.0} s. GIFs over 30 s get very large and use a lot of memory.",
                            (end - start) / 1000.0
                        ))
                        .color(YELLOW),
                    );
                }
            }
            Format::M4a => {
                let mut whole = self.st.project.export.audio_full_song;
                if switch_row(ui, "Whole trimmed song", &mut whole) && !busy {
                    self.st.project.export.audio_full_song = whole;
                    self.st.discrete = true;
                }
                note(ui, "The song alone (AAC) with its volume, fades, EQ and normalize; the video's length unless the whole song is on.");
            }
            Format::Frame => {
                note(ui, &format!("The frame at the playhead ({}) as a 1080 \u{00d7} 1920 PNG, saved to Pictures/Lyricom.", self.clock()));
            }
            _ => note(ui, "PNG frames (no sound) go into a folder in the app's storage, for editing on a computer."),
        }
        if !busy && let Some((line, short)) = self.st.export_estimate() {
            ui.label(RichText::new(line).size(13.0).color(if short { RED } else { DIM }));
        }
        ui.add_space(12.0);

        let job = self.export.as_ref().and_then(|r| r.id).and_then(|id| self.st.queue.jobs.iter().find(|j| j.id == id));
        let mut cancel = None;
        let mut again = job.is_none();
        let mut share = None;
        let mut done = false;
        if let Some(j) = job {
            match &j.status {
                Status::Queued | Status::Preparing(..) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(YELLOW));
                        ui.label(RichText::new("Preparing (photos, beats)\u{2026}").color(DIM));
                    });
                    cancel = Some(j.id);
                }
                Status::Cancelling(_) => {
                    ui.label(RichText::new("Cancelling\u{2026}").color(DIM));
                }
                Status::Rendering(p) => {
                    let done_n = p.done.load(Ordering::Relaxed);
                    let total = p.total.load(Ordering::Relaxed).max(1);
                    let secs = p.started.elapsed().as_secs_f64();
                    let fps = done_n as f64 / secs.max(0.001);
                    let eta = if fps > 0.0 { (total - done_n.min(total)) as f64 / fps } else { 0.0 };
                    let frac = done_n as f32 / total as f32;
                    progress_bar(ui, frac);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{:.0}%", frac * 100.0)).size(16.0).color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("{fps:.0} fps  \u{00b7}  {} left", eta_text(eta))).color(DIM));
                        });
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
                    cancel = Some(j.id);
                }
                Status::Done { secs, check } => {
                    let gallery = self.export.as_ref().and_then(|r| r.gallery.as_ref());
                    egui::Frame::new().fill(PANEL).corner_radius(16.0).inner_margin(16.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match gallery {
                            Some(Ok(uri)) if !j.out.is_dir() => {
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                                    ui.painter().circle_filled(r.center(), 14.0, YELLOW);
                                    paint_icon(ui.painter(), r.shrink(6.0), Icon::Check, INK);
                                    ui.label(RichText::new("Saved to gallery").size(17.0).color(TEXT));
                                });
                                let folder = match j.format() {
                                    Format::M4a => "Music",
                                    Format::Gif | Format::Frame => "Pictures",
                                    _ => "Movies",
                                };
                                note(ui, &format!("{folder}/Lyricom/{}  \u{00b7}  rendered in {secs:.0} s", j.name()));
                                share = Some(uri.clone());
                            }
                            Some(Ok(dir)) => {
                                ui.label(RichText::new("Frames saved").size(17.0).color(TEXT));
                                note(ui, &format!("{}  \u{00b7}  rendered in {secs:.0} s", dir.display()));
                            }
                            Some(Err(e)) => {
                                ui.label(RichText::new("Rendered, but the gallery save failed").color(RED));
                                note(ui, e);
                            }
                            None => {
                                ui.label(RichText::new("Saving to the gallery\u{2026}").color(DIM));
                            }
                        }
                        match check {
                            Some(Ok(c)) => note(ui, c),
                            Some(Err(e)) => {
                                ui.label(RichText::new(format!("Check failed: {e}")).color(RED));
                            }
                            None => {}
                        }
                    });
                    ui.add_space(10.0);
                    done = true;
                }
                Status::Failed(e) => {
                    ui.label(RichText::new("Export failed").size(16.0).color(RED));
                    note(ui, e);
                    again = true;
                }
                Status::Cancelled => {
                    ui.label(RichText::new("Export cancelled").color(DIM));
                    again = true;
                }
            }
        }
        if let Some(uri) = share {
            match button_row(ui, &[(Some(Icon::Share), "Share", Tone::Primary, true), (Some(Icon::Check), "Done", Tone::Secondary, true)]) {
                Some(0) => {
                    if let Err(e) = self.st.platform.share(&uri) {
                        self.st.status = e;
                    }
                }
                Some(1) => {
                    self.export = None;
                    self.sheet = None;
                }
                _ => {}
            }
        } else if done {
            if big_button(ui, Some(Icon::Check), "Done", Tone::Secondary, true).clicked() {
                self.export = None;
                self.sheet = None;
            }
        } else if let Some(id) = cancel {
            if big_button(ui, Some(Icon::Close), "Cancel export", Tone::Danger, true).clicked() {
                self.st.queue.cancel(id);
            }
        } else if again {
            let ready = self.st.font.is_some() && self.st.picking.is_none() && !busy;
            if big_button(ui, Some(Icon::Export), "Export", Tone::Primary, ready).clicked() {
                self.start_export(fmt);
            }
            if self.st.project.song.is_some() && self.st.song_info().is_none() {
                note(ui, "The song is still being read; the export waits for it.");
            }
        }
    }

    fn start_export(&mut self, fmt: Format) {
        self.st.project.export.format = fmt;
        self.st.queue.out = None;
        let after = self.st.queue.jobs.iter().map(|j| j.id).max().unwrap_or(0);
        self.st.pick_output(true);
        self.st.queue.running = true;
        self.export = Some(ExportRun { after, id: None, gallery: None });
    }

    // ---- sheets under the preview ----

    pub(super) fn sheet_body(&mut self, ui: &mut Ui, s: Sheet) {
        match s {
            Sheet::Effects => {
                caption(ui, "Preset");
                self.preset_chips(ui);
                ui.add_space(6.0);
                group(ui, "Light", |ui| {
                    for p in [Param::Glow, Param::Bloom, Param::LightLeak, Param::Vignette] {
                        self.param(ui, p);
                    }
                });
                group(ui, "Texture", |ui| {
                    for p in [Param::Grain, Param::Chroma, Param::Scanlines, Param::Glitch] {
                        self.param(ui, p);
                    }
                });
                group(ui, "Distort", |ui| {
                    for p in [Param::Vhs, Param::Datamosh, Param::Glass] {
                        self.param(ui, p);
                    }
                });
                group(ui, "Grade", |ui| {
                    for p in [Param::Contrast, Param::Saturation, Param::Warmth] {
                        self.param(ui, p);
                    }
                });
                group(ui, "Handheld shake", |ui| {
                    self.param(ui, Param::Shake);
                    if ruler(ui, "Shake speed", &mut self.st.project.fx.shake_speed, (0.0, 1.0), &f2, None).changed {
                        self.st.preview.dirty = true;
                    }
                });
                group(ui, "Beat sync", |ui| {
                    self.param(ui, Param::BeatPulse);
                    self.param(ui, Param::Pulse);
                    let fx = &mut self.st.project.fx;
                    let mut changed = switch_row(ui, "Pulse on the song's beats", &mut fx.pulse_beats);
                    self.st.discrete |= changed;
                    let fx = &mut self.st.project.fx;
                    changed |= ruler(ui, "Pulse tempo", &mut fx.pulse_bpm, PULSE_BPM_RANGE, &|v| format!("{v:.0} BPM"), None).changed;
                    if changed {
                        self.st.preview.dirty = true;
                    }
                    let n = self.st.beats.len();
                    note(ui, &if n > 0 { format!("{n} beats found in the song.") } else { "Add a song to find its beats.".to_string() });
                });
                group(ui, "Text animation", |ui| {
                    let labels: Vec<&str> = TextAnim::ALL.iter().map(|a| a.label()).collect();
                    let on = TextAnim::ALL.iter().position(|a| *a == self.st.project.fx.text_anim);
                    if let Some(k) = chips(ui, &labels, on) {
                        self.st.project.fx.text_anim = TextAnim::ALL[k];
                        self.st.discrete = true;
                        self.st.preview.dirty = true;
                    }
                    note(ui, "How each letter appears as it is typed. A line can pick its own in Line FX.");
                });
                if big_button(ui, None, "Reset effects", Tone::Secondary, true).clicked() {
                    self.st.apply_effects(Effects::default());
                }
            }
            Sheet::Layers => self.layers_sheet(ui),
            Sheet::Camera => {
                self.param(ui, Param::Motion);
                self.param(ui, Param::Depth);
                note(ui, "Movement is the push-in, follow and tilt; 3D depth swings the code in perspective. Tap the diamond to animate.");
            }
            Sheet::Preset => {
                let cols = 2;
                let w = (ui.available_width() - 10.0) / cols as f32;
                let mut chosen = None;
                for row in Preset::ALL.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        for &p in row {
                            if preset_tile(ui, p, w, self.st.project.fx == Effects::preset(p)).clicked() {
                                chosen = Some(p);
                            }
                        }
                    });
                    ui.add_space(2.0);
                }
                if let Some(p) = chosen {
                    self.st.apply_effects(Effects::preset(p));
                    self.st.status = format!("{} preset", p.label());
                }
                note(ui, "A preset sets every effect at once and removes effect keyframes.");
            }
            Sheet::Keyframe => {
                note(ui, &format!("Adds a key at the playhead ({}). Tap again to remove it.", self.clock()));
                for p in Param::ALL {
                    let mark = self.st.key_mark(p);
                    let v = self.st.value_at(p);
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                    let pt = ui.painter();
                    if resp.is_pointer_button_down_on() {
                        pt.rect_filled(r, 10.0, CONTROL);
                    }
                    pt.text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, p.label(), FontId::proportional(15.0), TEXT);
                    pt.text(pos2(r.right() - 52.0, r.center().y), Align2::RIGHT_CENTER, f2(v), FontId::proportional(14.0), DIM);
                    let c = pos2(r.right() - 22.0, r.center().y);
                    let pts = crate::theme::diamond_pts(c, 8.0);
                    pt.add(match mark {
                        KeyMark::Here => Shape::convex_polygon(pts, YELLOW, Stroke::NONE),
                        KeyMark::Elsewhere => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(2.0, YELLOW)),
                        KeyMark::None => Shape::convex_polygon(pts, Color32::TRANSPARENT, Stroke::new(1.6, FAINT)),
                    });
                    pt.hline(r.x_range(), r.bottom(), Stroke::new(1.0, LINE));
                    if resp.clicked() {
                        self.st.toggle_key(p);
                        let added = self.st.key_mark(p) == KeyMark::Here;
                        self.st.status = format!("{} key {} at {}", p.label(), if added { "added" } else { "removed" }, self.clock());
                    }
                }
            }
            _ => {}
        }
    }

    fn preset_chips(&mut self, ui: &mut Ui) {
        let labels: Vec<&str> = Preset::ALL.iter().map(|p| p.label()).collect();
        let on = Preset::ALL.iter().position(|p| self.st.project.fx == Effects::preset(*p));
        if let Some(k) = chips(ui, &labels, on) {
            self.st.apply_effects(Effects::preset(Preset::ALL[k]));
        }
    }

    // ---- inspectors ----

    pub(super) fn line_panel(&mut self, ui: &mut Ui, i: usize) {
        let mut lines = sync::source_lines(&self.st.project.src);
        let Some(line) = lines.get_mut(i) else { return };
        let mut text = strip_stamp(line).to_string();
        caption(ui, "Text");
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("m_lyric", i))
                    .font(FontId::monospace(15.0))
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(12, 13)),
            )
            .changed()
        {
            let prefix = parse_stamp(line).map_or("", |(_, n)| &line[..n]);
            *line = format!("{prefix}{text}");
            self.st.project.src = lines.join("\n");
        }
        ui.add_space(6.0);
        if let Some((start, lo, hi)) = self.st.cue_bounds(i) {
            group(ui, "Timing", |ui| {
                let mut v = start as f32;
                let out = ruler(ui, "Starts at (song time)", &mut v, (lo as f32, hi as f32), &secs, None);
                if out.changed {
                    self.st.move_cue(i, f64::from(v), false);
                }
                match button_row(
                    ui,
                    &[
                        (None, "\u{2212}0.1 s", Tone::Secondary, true),
                        (None, "At playhead", Tone::Secondary, true),
                        (None, "+0.1 s", Tone::Secondary, true),
                    ],
                ) {
                    Some(0) => self.st.move_cue(i, start - 0.1, true),
                    Some(1) => {
                        let s = self.st.song_s(self.st.now_t());
                        self.st.move_cue(i, s, true);
                    }
                    Some(2) => self.st.move_cue(i, start + 0.1, true),
                    _ => {}
                }
            });
        }
        let before = self.st.project.lines.get(&i).copied().unwrap_or_default();
        let mut fx = before;
        let project_tr = self.st.project.look.transition;
        let mut discrete = false;
        group(ui, "Line FX", |ui| {
            caption(ui, "Hit");
            let hits: Vec<&str> = Hit::ALL.iter().map(|h| h.label()).collect();
            if let Some(k) = chips(ui, &hits, Hit::ALL.iter().position(|h| *h == fx.hit)) {
                fx.hit = Hit::ALL[k];
                discrete = true;
            }
            ui.add_space(6.0);
            caption(ui, "Emphasis colour");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
                if chip(ui, "Off", fx.color.is_none()).clicked() {
                    fx.color = None;
                    discrete = true;
                }
                for c in EMPHASIS {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
                    let col = Color32::from_rgb(c[0], c[1], c[2]);
                    ui.painter().circle_filled(r.center(), 15.0, col);
                    if fx.color == Some(c) {
                        ui.painter().circle_stroke(r.center(), 19.0, Stroke::new(2.5, TEXT));
                    }
                    if resp.clicked() {
                        fx.color = Some(c);
                        discrete = true;
                    }
                }
            });
            ui.add_space(6.0);
            ruler(ui, "Typing time \u{00d7}", &mut fx.speed, (0.25, 3.0), &|v| format!("{v:.2}\u{00d7}"), None);
            caption(ui, "Camera move");
            let moves: Vec<&str> = CamMove::ALL.iter().map(|m| m.label()).collect();
            if let Some(k) = chips(ui, &moves, CamMove::ALL.iter().position(|m| *m == fx.camera)) {
                fx.camera = CamMove::ALL[k];
                discrete = true;
            }
            caption(ui, "Letters");
            let project_anim = format!("Project ({})", self.st.project.fx.text_anim.label());
            let labels: Vec<&str> = std::iter::once(project_anim.as_str()).chain(TextAnim::ALL.iter().map(|a| a.label())).collect();
            let on = fx.anim.map_or(Some(0), |a| TextAnim::ALL.iter().position(|b| *b == a).map(|k| k + 1));
            if let Some(k) = chips(ui, &labels, on) {
                fx.anim = k.checked_sub(1).map(|k| TextAnim::ALL[k]);
                discrete = true;
            }
            caption(ui, "Transition into this line");
            let project_label = format!("Project ({})", project_tr.kind.label());
            let labels: Vec<&str> = std::iter::once(project_label.as_str()).chain(LineTransition::ALL.iter().map(|k| k.label())).collect();
            let on = fx.transition.map_or(Some(0), |t| LineTransition::ALL.iter().position(|k| *k == t.kind).map(|k| k + 1));
            if let Some(k) = chips(ui, &labels, on) {
                let secs = fx.transition.map_or(project_tr.secs, |t| t.secs);
                fx.transition = k.checked_sub(1).map(|k| Transition { kind: LineTransition::ALL[k], secs });
                discrete = true;
            }
            if let Some(tr) = &mut fx.transition
                && tr.kind != LineTransition::None
            {
                ruler(ui, "Transition time", &mut tr.secs, Transition::SECS_RANGE, &secs, None);
            }
            ui.add_space(8.0);
            if big_button(ui, None, "Clear line FX", Tone::Secondary, fx != LineFx::default()).clicked() {
                fx = LineFx::default();
                discrete = true;
            }
        });
        if fx != before {
            if fx == LineFx::default() {
                self.st.project.lines.remove(&i);
            } else {
                self.st.project.lines.insert(i, fx);
            }
            self.st.preview.dirty = true;
        }
        self.st.discrete |= discrete;
    }

    pub(super) fn key_panel(&mut self, ui: &mut Ui, ti: usize, ki: usize) {
        let Some(k) = self.st.project.keys.get(ti).and_then(|tr| tr.keys.get(ki)).copied() else { return };
        let p = self.st.project.keys[ti].param;
        if self.ease_view {
            caption(ui, "Easing into the next key");
            let w = (ui.available_width() - 16.0) / 3.0;
            for row in Ease::ALL.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for &ease in row {
                        if ease_tile(ui, ease, w, k.ease == ease).clicked() {
                            self.st.project.keys[ti].keys[ki].ease = ease;
                            self.st.discrete = true;
                        }
                    }
                });
            }
            return;
        }
        note(ui, &format!("At {}", fmt_time(k.t - self.st.span().0)));
        let mut v = k.v;
        if ruler(ui, p.label(), &mut v, p.range(), &f2, None).changed {
            self.st.project.keys[ti].keys[ki].v = v;
            self.st.preview.dirty = true;
        }
        caption(ui, "Easing");
        let labels: Vec<&str> = Ease::ALL.iter().map(|e| e.label()).collect();
        if let Some(n) = chips(ui, &labels, Ease::ALL.iter().position(|e| *e == k.ease)) {
            self.st.project.keys[ti].keys[ki].ease = Ease::ALL[n];
            self.st.discrete = true;
        }
        ui.add_space(8.0);
        match button_row(ui, &[(Some(Icon::Clock), "Go to key", Tone::Secondary, true), (Some(Icon::Trash), "Delete", Tone::Danger, true)])
        {
            Some(0) => self.st.seek(k.t),
            Some(1) => self.st.remove_key(ti, ki),
            _ => {}
        }
        note(ui, "Drag a key on the timeline to move it.");
    }

    pub(super) fn audio_panel(&mut self, ui: &mut Ui) {
        let name = self.st.project.song.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        ui.label(RichText::new(name).size(15.0).color(TEXT));
        let Some(duration) = self.st.song_info().map(|s| s.duration_s.min(MAX_OFFSET_S)).filter(|&s| s > 0.0) else { return };
        let mut c = self.st.audio_clip().unwrap_or(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration });
        c.out_s = c.out_s.min(duration);
        let min = (c.out_s - c.in_s).clamp(0.0, 0.05);
        let span_s = ((self.st.span().1 - self.st.span().0) / 1000.0).max(duration).max(10.0) as f32;
        let (mut a, mut b, mut o) = (c.start_s as f32, c.in_s as f32, c.out_s as f32);
        let mut changed = ruler(ui, "Starts on the timeline", &mut a, (0.0, span_s), &secs, None).changed;
        changed |= ruler(ui, "Trim start", &mut b, (0.0, (c.out_s - min).max(0.0) as f32), &secs, None).changed;
        changed |= ruler(ui, "Trim end", &mut o, ((c.in_s + min).min(duration) as f32, duration as f32), &secs, None).changed;
        if changed {
            let n = SongClip { start_s: f64::from(a), in_s: f64::from(b), out_s: f64::from(o) };
            if n.out_s > n.in_s {
                self.st.set_audio_clip(n, false);
            }
        }
        // beat marks right under the trim, where the playhead is being placed
        let (added, hidden) = self.st.beat_mark_counts();
        match button_row(
            ui,
            &[(None, "Beat at playhead", Tone::Primary, true), (Some(Icon::Trash), "Clear marks", Tone::Secondary, added + hidden > 0)],
        ) {
            Some(0) => self.st.toggle_beat_mark(),
            Some(1) => self.st.clear_beat_marks(),
            _ => {}
        }
        note(ui, &format!("{added} added, {hidden} hidden. Tap on a beat to remove it. Marks drive beat pulse and snapping."));
        let look_fade = self.st.project.look.fade;
        let a = &mut self.st.project.audio;
        let pct = |v: f32| format!("{v:.0} %");
        let db = |v: f32| format!("{v:+.1} dB");
        ruler(ui, "Volume", &mut a.volume, (0.0, 200.0), &pct, None);
        let (fi, fo) = a.fades(look_fade);
        let (mut fi, mut fo) = (fi as f32, fo as f32);
        if ruler(ui, "Fade in", &mut fi, (0.0, 10.0), &secs, None).changed {
            a.fade_in_s = Some(f64::from(fi));
        }
        if ruler(ui, "Fade out", &mut fo, (0.0, 10.0), &secs, None).changed {
            a.fade_out_s = Some(f64::from(fo));
        }
        ruler(ui, "EQ low (100 Hz)", &mut a.eq_low_db, (-12.0, 12.0), &db, None);
        ruler(ui, "EQ mid (1 kHz)", &mut a.eq_mid_db, (-12.0, 12.0), &db, None);
        ruler(ui, "EQ high (8 kHz)", &mut a.eq_high_db, (-12.0, 12.0), &db, None);
        self.st.discrete |= switch_row(ui, "Normalize loudness", &mut a.normalize);
        note(ui, "EQ and normalize apply to the export; the preview plays the volume and fades only.");
        let mut on = !self.st.mute_preview;
        if switch_row(ui, "Play in the preview", &mut on) {
            self.st.pause_playback();
            self.st.mute_preview = !on;
        }
        match button_row(
            ui,
            &[(None, "Use full song", Tone::Secondary, true), (Some(Icon::Music), "Replace", Tone::Secondary, self.st.picking.is_none())],
        ) {
            Some(0) => self.st.set_audio_clip(SongClip { start_s: 0.0, in_s: 0.0, out_s: duration }, true),
            Some(1) => self.st.import_song(),
            _ => {}
        }
    }

    pub(super) fn photo_panel(&mut self, ui: &mut Ui, i: usize) {
        let Some(path) = self.st.project.photos.get(i) else { return };
        note(ui, &path.file_name().unwrap_or_default().to_string_lossy());
        let mut c = self.st.project.photo_clip(&self.st.tl, i);
        c.start_s = c.start_s.clamp(0.0, MAX_OFFSET_S - 0.05);
        c.end_s = c.end_s.clamp(c.start_s + 0.05, MAX_OFFSET_S);
        let span_s = ((self.st.span().1 - self.st.span().0) / 1000.0).max(c.end_s + 1.0) as f32;
        let (mut a, mut b) = (c.start_s as f32, c.end_s as f32);
        let mut changed = ruler(ui, "Show at", &mut a, (0.0, (c.end_s - 0.05) as f32), &secs, None).changed;
        changed |= ruler(ui, "Hide at", &mut b, ((c.start_s + 0.05) as f32, span_s), &secs, None).changed;
        if changed {
            c.start_s = f64::from(a);
            c.end_s = f64::from(b);
            self.st.project.photo_clips.insert(i, c);
        }
        self.param(ui, Param::PhotoStrength);
        if switch_row(ui, "Black & white", &mut self.st.project.photo_gray) {
            self.st.discrete = true;
        }
        match button_row(
            ui,
            &[
                (None, "Auto timing", Tone::Secondary, self.st.project.photo_clips.contains_key(&i)),
                (Some(Icon::Trash), "Remove", Tone::Danger, true),
            ],
        ) {
            Some(0) => {
                self.st.project.photo_clips.remove(&i);
                self.st.discrete = true;
            }
            Some(1) => self.st.remove_photo(i),
            _ => {}
        }
    }

    pub(super) fn cards_panel(&mut self, ui: &mut Ui) {
        let l = &mut self.st.project.look;
        let mut c = switch_row(ui, "Intro card (now playing)", &mut l.intro);
        c |= switch_row(ui, "Outro card (title, handle)", &mut l.outro);
        c |= switch_row(ui, "Fade in and out", &mut l.fade);
        self.st.discrete |= c;
        note(ui, "The intro shows the title and artist before the first line; the outro shows them with your handle at the end.");
    }
}

fn eta_text(s: f64) -> String {
    if s >= 60.0 { format!("{}m {:02}s", (s / 60.0) as u32, (s % 60.0) as u32) } else { format!("{s:.0} s") }
}

fn progress_bar(ui: &mut Ui, frac: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
    ui.painter().rect_filled(r, 6.0, CONTROL);
    let w = (r.width() * frac.clamp(0.0, 1.0)).max(12.0);
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), 6.0, YELLOW);
}

/// Colours that hint at what each preset looks like.
fn preset_colors(p: Preset) -> [Color32; 2] {
    match p {
        Preset::Clean => [Color32::from_rgb(0x2a, 0x2f, 0x36), Color32::from_rgb(0x9e, 0xa8, 0xb5)],
        Preset::Cinematic => [Color32::from_rgb(0x1b, 0x2a, 0x3a), Color32::from_rgb(0xf0, 0xa8, 0x5c)],
        Preset::RetroCrt => [Color32::from_rgb(0x10, 0x2a, 0x1c), Color32::from_rgb(0x5c, 0xf0, 0x9a)],
        Preset::Dreamy => [Color32::from_rgb(0x3a, 0x22, 0x4a), Color32::from_rgb(0xf0, 0x9c, 0xd8)],
        Preset::Noir => [Color32::from_rgb(0x0e, 0x0e, 0x10), Color32::from_rgb(0xe8, 0xe8, 0xe8)],
        Preset::VhsTape => [Color32::from_rgb(0x2a, 0x16, 0x2e), Color32::from_rgb(0x6c, 0xd8, 0xf0)],
        Preset::DreamGlass => [Color32::from_rgb(0x1a, 0x2c, 0x44), Color32::from_rgb(0xc8, 0xe6, 0xff)],
        Preset::HypePulse => [Color32::from_rgb(0x3a, 0x10, 0x18), Color32::from_rgb(0xff, 0x5c, 0x7a)],
    }
}

fn preset_tile(ui: &mut Ui, p: Preset, w: f32, selected: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 84.0), Sense::click());
    let [a, b] = preset_colors(p);
    let pt = ui.painter();
    pt.rect_filled(r, 14.0, a);
    // a few "code" bars in the accent colour
    for (k, frac) in [0.62f32, 0.4, 0.75].into_iter().enumerate() {
        let y = r.top() + 16.0 + k as f32 * 10.0;
        pt.rect_filled(
            Rect::from_min_size(pos2(r.left() + 14.0, y), vec2((r.width() - 28.0) * frac, 5.0)),
            2.5,
            b.gamma_multiply(0.85 - k as f32 * 0.2),
        );
    }
    pt.text(pos2(r.left() + 14.0, r.bottom() - 18.0), Align2::LEFT_CENTER, p.label(), FontId::proportional(15.0), TEXT);
    if selected {
        pt.rect_stroke(r, 14.0, Stroke::new(2.5, YELLOW), egui::StrokeKind::Inside);
    } else if resp.is_pointer_button_down_on() {
        pt.rect_stroke(r, 14.0, Stroke::new(2.0, DIM), egui::StrokeKind::Inside);
    }
    resp
}

fn ease_tile(ui: &mut Ui, e: Ease, w: f32, selected: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 104.0), Sense::click());
    let pt = ui.painter();
    pt.rect_filled(r, 14.0, if selected { YELLOW_DIM } else { CONTROL });
    let g = Rect::from_min_max(pos2(r.left() + 16.0, r.top() + 14.0), pos2(r.right() - 16.0, r.bottom() - 36.0));
    let pts = crate::theme::ease_points(g, e);
    pt.add(Shape::line(pts, Stroke::new(2.5, if selected { YELLOW } else { TEXT })));
    pt.text(pos2(r.center().x, r.bottom() - 18.0), Align2::CENTER_CENTER, e.label(), FontId::proportional(14.0), TEXT);
    resp
}
