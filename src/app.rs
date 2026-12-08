use crate::export::{self, Exporter, Job, FORMATS};
use crate::media::{self, FrameGrabber, MediaInfo, Player, Thumbnails};
use crate::sequences::Sequences;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

const BG: Color32 = Color32::from_rgb(0x1b, 0x1c, 0x20);
const PANEL: Color32 = Color32::from_rgb(0x24, 0x25, 0x2b);
const LANE: Color32 = Color32::from_rgb(0x2d, 0x2e, 0x35);
const RULER: Color32 = Color32::from_rgb(0x20, 0x21, 0x26);
const TEXT_DIM: Color32 = Color32::from_rgb(0x9a, 0x9c, 0xa6);
const ACCENT: Color32 = Color32::from_rgb(0x3d, 0x8b, 0xff);
const PLAYHEAD: Color32 = Color32::from_rgb(0xff, 0x4d, 0x4d);
const SEQ_COLORS: [Color32; 6] = [
    Color32::from_rgb(0x2f, 0xb5, 0xa2),
    Color32::from_rgb(0xf0, 0x9a, 0x3e),
    Color32::from_rgb(0x9b, 0x6b, 0xf2),
    Color32::from_rgb(0x6c, 0xc0, 0x4a),
    Color32::from_rgb(0xe8, 0x5d, 0x9c),
    Color32::from_rgb(0x4a, 0x9d, 0xe8),
];

const RULER_H: f32 = 22.0;
const MARKER_H: f32 = 36.0;
const VIDEO_H: f32 = 58.0;
const EDGE_GRAB: f32 = 7.0;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Scrub,
    Create { anchor: f64, lo: f64, hi: f64 },
    Start(u64),
    End(u64),
    Move { id: u64, grab: f64 },
}

struct Loaded {
    info: MediaInfo,
    grabber: FrameGrabber,
    thumbs: Thumbnails,
    thumb_textures: Vec<(f64, TextureHandle)>,
}

pub struct CutApp {
    ffmpeg: Option<PathBuf>,
    media: Option<Loaded>,
    frame_tex: Option<TextureHandle>,
    frame_time: f64,
    playhead: f64,
    requested: f64,
    player: Option<Player>,
    play_started: Option<(f64, f64)>,
    resume_play: bool,
    seqs: Sequences,
    selected: Option<u64>,
    pending_start: Option<f64>,
    drag: Drag,
    view_start: f64,
    view_len: f64,
    prefix: String,
    format: usize,
    out_dir: Option<PathBuf>,
    exporter: Option<Exporter>,
    notice: Option<(String, bool)>,
    context_target: Option<u64>,
    /// Last frame number used for each (folder, prefix), so each new frame gets the next one.
    frame_numbers: HashMap<(PathBuf, String), usize>,
    frame_results: (mpsc::Sender<Result<PathBuf, String>>, mpsc::Receiver<Result<PathBuf, String>>),
    frames_saving: usize,
    // --screenshot
    shot_path: Option<PathBuf>,
    shot_frames: u32,
    shot_sent: bool,
}

fn timecode(t: f64) -> String {
    let t = t.max(0.0);
    let ms = (t * 1000.0).round() as u64;
    let (h, m, s, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    format!("{h:02}:{m:02}:{s:02}.{ms:03}")
}

fn short_time(t: f64, step: f64) -> String {
    let t = t.max(0.0);
    let total = t.floor() as u64;
    let (m, s) = (total / 60, total % 60);
    if step < 1.0 {
        format!("{m}:{s:02}.{}", ((t.fract() * 10.0).round() as u64).min(9))
    } else if m >= 60 {
        format!("{}:{:02}:{s:02}", m / 60, m % 60)
    } else {
        format!("{m}:{s:02}")
    }
}

impl CutApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Option<PathBuf>,
        marks: Vec<(f64, f64)>,
        shot: Option<PathBuf>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = PANEL;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = Color32::from_rgb(0x16, 0x17, 0x1a);
        visuals.selection.bg_fill = ACCENT;
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(10.0, 5.0);
        });
        let mut app = Self {
            ffmpeg: media::find_ffmpeg(),
            media: None,
            frame_tex: None,
            frame_time: -1.0,
            playhead: 0.0,
            requested: -1.0,
            player: None,
            play_started: None,
            resume_play: false,
            seqs: Sequences::default(),
            selected: None,
            pending_start: None,
            drag: Drag::None,
            view_start: 0.0,
            view_len: 60.0,
            prefix: "sequence".into(),
            format: 0,
            out_dir: None,
            exporter: None,
            notice: None,
            context_target: None,
            frame_numbers: HashMap::new(),
            frame_results: mpsc::channel(),
            frames_saving: 0,
            shot_path: shot,
            shot_frames: 0,
            shot_sent: false,
        };
        if app.ffmpeg.is_none() {
            app.notice = Some((
                "FFmpeg wasn't found. Cutlist uses it to read and write video: install it, or point to ffmpeg.exe with \"Locate FFmpeg…\".".into(),
                true,
            ));
        }
        if let Some(p) = open {
            app.load(ctx, p);
        }
        let (min, dur) = (app.frame_len(), app.duration());
        for (a, b) in marks {
            if let Ok(id) = app.seqs.add(a, b, min, dur) {
                app.selected = Some(id);
            }
        }
        app
    }

    /// The video is loaded and paused (not playing, not about to carry on playing).
    fn paused(&self) -> bool {
        self.media.is_some() && self.player.is_none() && !self.resume_play && !self.exporting()
    }

    /// Save the picture at the playhead as `<prefix>_<NN>.png`, one number higher each time.
    fn export_frame(&mut self, ctx: &egui::Context) {
        if !self.paused() {
            return;
        }
        let (Some(ff), Some(m)) = (self.ffmpeg.clone(), self.media.as_ref()) else { return };
        let Some(dir) = self.out_dir.clone() else { return };
        if !dir.is_dir() {
            self.notice = Some(("The \"Save to\" folder doesn't exist.".into(), true));
            return;
        }
        let key = (dir.clone(), export::clean_prefix(&self.prefix).to_lowercase());
        let last = self.frame_numbers.get(&key).copied().unwrap_or(0);
        let mut n = last.max(export::highest_frame_number(&dir, &self.prefix)) + 1;
        while export::frame_name(&dir, &self.prefix, n).exists() {
            n += 1;
        }
        self.frame_numbers.insert(key, n);
        let out = export::frame_name(&dir, &self.prefix, n);
        let (input, time) = (m.info.path.clone(), self.playhead);
        let tx = self.frame_results.0.clone();
        let ctx = ctx.clone();
        self.frames_saving += 1;
        self.notice = Some((format!("Saving frame {}…", out.file_name().unwrap_or_default().to_string_lossy()), false));
        std::thread::spawn(move || {
            let result = export::export_frame(&ff, &input, time, &out).map(|_| out);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn collect_frame_results(&mut self) {
        while let Ok(r) = self.frame_results.1.try_recv() {
            self.frames_saving = self.frames_saving.saturating_sub(1);
            self.notice = Some(match r {
                Ok(p) => (format!("Frame saved as {}", p.display()), false),
                Err(e) => (format!("Couldn't save the frame: {e}"), true),
            });
        }
    }

    fn exporting(&self) -> bool {
        self.exporter.as_ref().map(|e| e.progress.lock().unwrap().running).unwrap_or(false)
    }

    fn duration(&self) -> f64 {
        self.media.as_ref().map(|m| m.info.duration).unwrap_or(0.0)
    }

    fn frame_len(&self) -> f64 {
        self.media.as_ref().map(|m| m.info.frame()).unwrap_or(1.0 / 30.0)
    }

    fn snap(&self, t: f64) -> f64 {
        let f = self.frame_len();
        ((t / f).round() * f).clamp(0.0, self.duration())
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .set_title("Open a video")
            .add_filter(
                "Video files",
                &[
                    "mp4", "mov", "m4v", "mkv", "webm", "avi", "wmv", "flv", "mts", "m2ts", "ts",
                    "mpg", "mpeg", "vob", "mod", "tod", "m2v", "m1v", "mpv", "3gp", "mxf", "y4m", "ogv", "gif",
                ],
            )
            .add_filter("All files", &["*"])
            .pick_file();
        if let Some(p) = picked {
            self.load(ctx, p);
        }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = std::fs::canonicalize(&path)
            .map(|p| {
                // drop Windows' long-path prefix so paths read normally
                let s = p.to_string_lossy().to_string();
                PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
            })
            .unwrap_or(path);
        let Some(ff) = self.ffmpeg.clone() else {
            self.notice = Some(("FFmpeg is needed to open videos. Use \"Locate FFmpeg…\".".into(), true));
            return;
        };
        match media::probe(&ff, &path) {
            Ok(info) => {
                self.stop_playing();
                let grabber = FrameGrabber::new(ff.clone(), &info, ctx.clone());
                let thumbs = Thumbnails::start(ff, &info, ctx.clone());
                self.prefix = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "sequence".into());
                self.out_dir = path.parent().map(|p| p.to_path_buf());
                self.view_start = 0.0;
                self.view_len = info.duration;
                self.playhead = 0.0;
                self.requested = -1.0;
                self.frame_tex = None;
                self.frame_time = -1.0;
                self.seqs.clear();
                self.selected = None;
                self.pending_start = None;
                self.notice = None;
                self.media = Some(Loaded { info, grabber, thumbs, thumb_textures: Vec::new() });
            }
            Err(e) => self.notice = Some((format!("Couldn't open {}: {e}", path.display()), true)),
        }
    }

    fn seek(&mut self, t: f64) {
        let t = self.snap(t);
        if self.player.is_some() {
            self.stop_playing();
            self.resume_play = true;
        }
        self.playhead = t;
    }

    fn toggle_play(&mut self, ctx: &egui::Context) {
        if self.player.is_some() {
            self.stop_playing();
            return;
        }
        let (Some(ff), Some(m)) = (self.ffmpeg.clone(), self.media.as_ref()) else { return };
        let mut from = self.playhead;
        if from >= m.info.duration - m.info.frame() {
            from = 0.0;
            self.playhead = 0.0;
        }
        self.player = Some(Player::start(ff, &m.info, from, ctx.clone()));
        self.play_started = Some((from, ctx.input(|i| i.time)));
    }

    fn stop_playing(&mut self) {
        if let Some(p) = self.player.take() {
            p.stop();
        }
        self.play_started = None;
        self.requested = -1.0;
    }

    fn set_start_marker(&mut self) {
        if self.media.is_none() {
            return;
        }
        let t = self.playhead;
        if self.seqs.free_gap(t, self.duration(), None).is_none() || self.seqs.at(t).is_some() {
            self.notice = Some(("The start marker has to be outside the other sequences.".into(), true));
            return;
        }
        self.pending_start = Some(t);
        self.notice = Some(("Start marker placed. Move to where the sequence ends and press \"Set End\" (O).".into(), false));
    }

    fn set_end_marker(&mut self) {
        let Some(start) = self.pending_start else {
            self.notice = Some(("Place a start marker first (I).".into(), true));
            return;
        };
        let (min, dur) = (self.frame_len(), self.duration());
        match self.seqs.add(start, self.playhead, min, dur) {
            Ok(id) => {
                self.pending_start = None;
                self.selected = Some(id);
                let n = self.seqs.number_of(id).unwrap_or(0);
                self.notice = Some((format!("Sequence {n} added."), false));
            }
            Err(e) => self.notice = Some((e, true)),
        }
    }

    fn delete_selected(&mut self) {
        if let Some(id) = self.selected.take() {
            self.seqs.remove(id);
        } else if self.pending_start.take().is_some() {
            self.notice = None;
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let (Some(ff), Some(m)) = (self.ffmpeg.clone(), self.media.as_ref()) else { return };
        let (input, has_audio) = (m.info.path.clone(), m.info.has_audio);
        let Some(dir) = self.out_dir.clone() else { return };
        let chosen: Vec<(f64, f64)> =
            self.seqs.items().iter().filter(|s| s.enabled).map(|s| (s.start, s.end)).collect();
        if chosen.is_empty() {
            self.notice = Some(("Add at least one sequence (and tick it) before exporting.".into(), true));
            return;
        }
        if !dir.is_dir() {
            self.notice = Some(("The \"Save to\" folder doesn't exist.".into(), true));
            return;
        }
        let ext = FORMATS[self.format].extension;
        let total = chosen.len();
        let mut jobs = Vec::new();
        let mut taken: Vec<PathBuf> = Vec::new();
        for (i, (start, end)) in chosen.into_iter().enumerate() {
            let mut out = export::output_name(&dir, &self.prefix, i + 1, total, ext);
            let mut n = 2;
            while taken.contains(&out) {
                out = dir.join(format!("{}_{:02} ({n}).{ext}", export::clean_prefix(&self.prefix), i + 1));
                n += 1;
            }
            taken.push(out.clone());
            jobs.push(Job { start, end, output: out });
        }
        self.stop_playing();
        self.notice = None;
        self.exporter =
            Some(Exporter::start(ff, input, has_audio, self.format, jobs, ctx.clone()));
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.media.is_none() {
            return;
        }
        let (space, i, o, del, left, right, home, end, shift) = ctx.input(|inp| {
            (
                inp.key_pressed(Key::Space),
                inp.key_pressed(Key::I),
                inp.key_pressed(Key::O),
                inp.key_pressed(Key::Delete) || inp.key_pressed(Key::Backspace),
                inp.key_pressed(Key::ArrowLeft),
                inp.key_pressed(Key::ArrowRight),
                inp.key_pressed(Key::Home),
                inp.key_pressed(Key::End),
                inp.modifiers.shift,
            )
        });
        let step = if shift { 1.0 } else { self.frame_len() };
        if space {
            self.toggle_play(ctx);
        }
        if i {
            self.set_start_marker();
        }
        if o {
            self.set_end_marker();
        }
        if del {
            self.delete_selected();
        }
        if left {
            self.seek(self.playhead - step);
        }
        if right {
            self.seek(self.playhead + step);
        }
        if home {
            self.seek(0.0);
        }
        if end {
            self.seek(self.duration());
        }
    }

    /// Bring new pictures (preview, playback, thumbnails) onto the screen.
    fn pump_frames(&mut self, ctx: &egui::Context) {
        let Some(m) = self.media.as_mut() else { return };
        let mut new_frame = None;
        if let Some(p) = &self.player {
            if let Some(f) = p.slot.lock().unwrap().take() {
                self.playhead = f.time.min(m.info.duration);
                new_frame = Some(f);
            }
            if p.finished.load(std::sync::atomic::Ordering::SeqCst) {
                self.player = None;
                self.play_started = None;
                self.requested = -1.0;
            }
        } else {
            if (self.playhead - self.requested).abs() > 1e-6 {
                m.grabber.request(self.playhead);
                self.requested = self.playhead;
            }
            if let Some(f) = m.grabber.slot.lock().unwrap().take() {
                new_frame = Some(f);
            }
        }
        if let Some(f) = new_frame {
            let img = egui::ColorImage::from_rgba_unmultiplied([f.width, f.height], &f.rgba);
            match &mut self.frame_tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.frame_tex = Some(ctx.load_texture("frame", img, TextureOptions::LINEAR)),
            }
            self.frame_time = f.time;
        }
        let items = m.thumbs.items.lock().unwrap();
        while m.thumb_textures.len() < items.len() {
            let f = &items[m.thumb_textures.len()];
            let img = egui::ColorImage::from_rgba_unmultiplied([f.width, f.height], &f.rgba);
            let tex = ctx.load_texture(format!("thumb{}", m.thumb_textures.len()), img, TextureOptions::LINEAR);
            m.thumb_textures.push((f.time, tex));
        }
    }

    // ---------------------------------------------------------------- panels

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Cutlist").strong().size(17.0).color(Color32::WHITE));
            ui.add_space(10.0);
            let busy = self.exporting();
            if ui.add_enabled(!busy && self.ffmpeg.is_some(), egui::Button::new("📂  Open Video…")).clicked() {
                self.open_dialog(ui.ctx());
            }
            if self.ffmpeg.is_none() && ui.button("Locate FFmpeg…").clicked() {
                if let Some(p) = rfd::FileDialog::new().set_title("Find ffmpeg.exe").pick_file() {
                    if media::check_ffmpeg(&p) {
                        self.ffmpeg = Some(p);
                        self.notice = Some(("FFmpeg found. Open a video to begin.".into(), false));
                    } else {
                        self.notice = Some(("That file isn't a working FFmpeg.".into(), true));
                    }
                }
            }
            ui.add_space(8.0);
            if let Some(m) = &self.media {
                let name = m.info.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.label(egui::RichText::new(name).color(Color32::WHITE));
                ui.label(
                    egui::RichText::new(format!(
                        "{}×{}  ·  {:.3} fps  ·  {}  ·  {}{}",
                        m.info.width,
                        m.info.height,
                        m.info.fps,
                        timecode(m.info.duration),
                        m.info.video_codec,
                        if m.info.has_audio { "  ·  with sound" } else { "  ·  no sound" }
                    ))
                    .color(TEXT_DIM),
                );
            } else {
                ui.label(egui::RichText::new("No video loaded").color(TEXT_DIM));
            }
        });
    }

    fn sequence_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Sequences").strong().size(15.0).color(Color32::WHITE));
            let n = self.seqs.items().len();
            let on = self.seqs.items().iter().filter(|s| s.enabled).count();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{on} of {n} to export")).color(TEXT_DIM));
            });
        });
        ui.separator();
        if self.seqs.items().is_empty() {
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(
                    "No sequences yet.\n\nDrag along the marker lane of the timeline, or press I at the start and O at the end.\n\nSequences can't overlap.",
                )
                .color(TEXT_DIM),
            );
            return;
        }
        let items: Vec<_> = self.seqs.items().to_vec();
        let mut seek_to = None;
        let mut remove = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (idx, s) in items.iter().enumerate() {
                let color = SEQ_COLORS[(s.id as usize) % SEQ_COLORS.len()];
                let selected = self.selected == Some(s.id);
                let frame = egui::Frame::new()
                    .fill(if selected { Color32::from_rgb(0x33, 0x36, 0x40) } else { LANE })
                    .corner_radius(CornerRadius::same(6))
                    .stroke(if selected { Stroke::new(1.0, color) } else { Stroke::NONE })
                    .inner_margin(egui::Margin::symmetric(8, 6));
                let resp = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(6.0, 30.0), Sense::hover());
                            ui.painter().rect_filled(r, CornerRadius::same(3), color);
                            let mut on = s.enabled;
                            if ui.checkbox(&mut on, "").on_hover_text("Export this sequence").changed() {
                                self.seqs.set_enabled(s.id, on);
                            }
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(format!("Sequence {:02}", idx + 1)).strong().color(Color32::WHITE));
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} → {}   ({:.2} s)",
                                        timecode(s.start),
                                        timecode(s.end),
                                        s.len()
                                    ))
                                    .size(12.0)
                                    .color(TEXT_DIM),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("✕").on_hover_text("Delete this sequence").clicked() {
                                    remove = Some(s.id);
                                }
                            });
                        });
                    })
                    .response;
                if resp.interact(Sense::click()).clicked() {
                    self.selected = Some(s.id);
                    seek_to = Some(s.start);
                }
                ui.add_space(4.0);
            }
        });
        if let Some(id) = remove {
            self.seqs.remove(id);
            if self.selected == Some(id) {
                self.selected = None;
            }
        }
        if let Some(t) = seek_to {
            self.seek(t);
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        if let (Some(tex), Some(m)) = (&self.frame_tex, &self.media) {
            let aspect = m.info.width as f32 / m.info.height.max(1) as f32;
            let mut size = Vec2::new(rect.width(), rect.width() / aspect);
            if size.y > rect.height() {
                size = Vec2::new(rect.height() * aspect, rect.height());
            }
            let r = Rect::from_center_size(rect.center(), size);
            painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            if let Some(s) = self.seqs.at(self.playhead) {
                let n = self.seqs.number_of(s.id).unwrap_or(0);
                let color = SEQ_COLORS[(s.id as usize) % SEQ_COLORS.len()];
                let tag = Rect::from_min_size(r.min + Vec2::new(10.0, 10.0), Vec2::new(112.0, 24.0));
                painter.rect_filled(tag, CornerRadius::same(4), color.gamma_multiply(0.9));
                painter.text(tag.center(), Align2::CENTER_CENTER, format!("Sequence {n:02}"), FontId::proportional(13.0), Color32::BLACK);
            }
        } else {
            let c = rect.center();
            let card = Rect::from_center_size(c, Vec2::new(420.0, 150.0));
            painter.rect_filled(card, CornerRadius::same(12), Color32::from_rgb(0x1f, 0x20, 0x25));
            painter.rect_stroke(card, CornerRadius::same(12), Stroke::new(1.0, Color32::from_rgb(0x3a, 0x3b, 0x44)), StrokeKind::Inside);
            // simple film-frame icon
            let icon = Rect::from_center_size(c - Vec2::new(0.0, 34.0), Vec2::new(54.0, 36.0));
            painter.rect_stroke(icon, CornerRadius::same(5), Stroke::new(2.0, TEXT_DIM), StrokeKind::Inside);
            painter.add(egui::Shape::convex_polygon(
                vec![icon.center() + Vec2::new(-7.0, -9.0), icon.center() + Vec2::new(11.0, 0.0), icon.center() + Vec2::new(-7.0, 9.0)],
                TEXT_DIM,
                Stroke::NONE,
            ));
            let msg = if self.media.is_some() { "Loading picture…" } else { "Open a video to begin" };
            painter.text(c + Vec2::new(0.0, 14.0), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), Color32::WHITE);
            painter.text(
                c + Vec2::new(0.0, 42.0),
                Align2::CENTER_CENTER,
                "Mark sequences on the timeline, then export them all at once",
                FontId::proportional(13.0),
                TEXT_DIM,
            );
        }
        ui.allocate_rect(rect, Sense::hover());
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let has = self.media.is_some() && !self.exporting();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(has, |ui| {
                if ui.button("⏮").on_hover_text("Go to start (Home)").clicked() {
                    self.seek(0.0);
                }
                if ui.button("◀").on_hover_text("Back one frame (←)").clicked() {
                    self.seek(self.playhead - self.frame_len());
                }
                let label = if self.player.is_some() { "⏸  Pause" } else { "▶  Play" };
                if ui.add(egui::Button::new(label).min_size(Vec2::new(80.0, 0.0))).on_hover_text("Space").clicked() {
                    self.toggle_play(ui.ctx());
                }
                if ui.button("▶").on_hover_text("Forward one frame (→)").clicked() {
                    self.seek(self.playhead + self.frame_len());
                }
                if ui.button("⏭").on_hover_text("Go to end (End)").clicked() {
                    self.seek(self.duration());
                }
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("{}  /  {}", timecode(self.playhead), timecode(self.duration())))
                    .monospace()
                    .size(14.0)
                    .color(Color32::WHITE),
            );
            ui.add_space(12.0);
            ui.add_enabled_ui(has, |ui| {
                if ui.button("⟦  Set Start  (I)").on_hover_text("Place a start marker at the playhead").clicked() {
                    self.set_start_marker();
                }
                if ui
                    .add_enabled(self.pending_start.is_some(), egui::Button::new("Set End  (O)  ⟧"))
                    .on_hover_text("Place the end marker at the playhead and make the sequence")
                    .clicked()
                {
                    self.set_end_marker();
                }
                if ui
                    .add_enabled(self.selected.is_some() || self.pending_start.is_some(), egui::Button::new("🗑  Delete"))
                    .on_hover_text("Delete the selected sequence (Delete)")
                    .clicked()
                {
                    self.delete_selected();
                }
            });
            ui.add_space(6.0);
            let can_frame = self.paused() && self.ffmpeg.is_some();
            let frame_btn = ui
                .add_enabled(can_frame, egui::Button::new("📷  Export Frame"))
                .on_hover_text("Save the picture at the playhead as a PNG, numbered one higher each time")
                .on_disabled_hover_text(if self.media.is_none() {
                    "Open a video first"
                } else {
                    "Pause the video to export a frame"
                });
            if frame_btn.clicked() {
                self.export_frame(ui.ctx());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(self.media.is_some(), |ui| {
                    if ui.button("Fit").on_hover_text("Show the whole video").clicked() {
                        self.view_start = 0.0;
                        self.view_len = self.duration();
                    }
                    let dur = self.duration().max(0.001);
                    let mut zoom = (dur / self.view_len.max(0.001)) as f32;
                    let max_zoom = ((dur / (self.frame_len() * 20.0)).max(1.0)) as f32;
                    if ui
                        .add(egui::Slider::new(&mut zoom, 1.0..=max_zoom.max(1.01)).logarithmic(true).show_value(false))
                        .on_hover_text("Zoom (Ctrl + mouse wheel on the timeline)")
                        .changed()
                    {
                        let center = self.playhead;
                        self.view_len = dur / zoom as f64;
                        self.view_start = center - self.view_len / 2.0;
                        self.clamp_view();
                    }
                    ui.label(egui::RichText::new("Zoom").color(TEXT_DIM));
                });
            });
        });
    }

    fn clamp_view(&mut self) {
        let dur = self.duration().max(0.001);
        let min_len = (self.frame_len() * 20.0).min(dur);
        self.view_len = self.view_len.clamp(min_len, dur);
        self.view_start = self.view_start.clamp(0.0, (dur - self.view_len).max(0.0));
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let height = RULER_H + MARKER_H + VIDEO_H + 6.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(6), BG);
        let ruler = Rect::from_min_size(rect.min, Vec2::new(width, RULER_H));
        let marker = Rect::from_min_size(Pos2::new(rect.left(), ruler.bottom() + 2.0), Vec2::new(width, MARKER_H));
        let video = Rect::from_min_size(Pos2::new(rect.left(), marker.bottom() + 2.0), Vec2::new(width, VIDEO_H));
        painter.rect_filled(ruler, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, RULER);
        painter.rect_filled(marker, CornerRadius::ZERO, LANE);
        painter.rect_filled(video, CornerRadius { nw: 0, ne: 0, sw: 6, se: 6 }, Color32::from_rgb(0x26, 0x27, 0x2d));

        let Some(dur) = self.media.as_ref().map(|m| m.info.duration) else {
            painter.text(marker.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, "Markers", FontId::proportional(12.0), TEXT_DIM);
            painter.text(video.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, "Video", FontId::proportional(12.0), TEXT_DIM);
            painter.text(ruler.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, "0:00", FontId::monospace(11.0), TEXT_DIM);
            return;
        };
        self.clamp_view();
        let (vs, vl) = (self.view_start, self.view_len);
        let to_x = |t: f64| rect.left() + ((t - vs) / vl) as f32 * width;
        let to_t = |x: f32| vs + ((x - rect.left()) / width) as f64 * vl;

        // ruler ticks
        let steps = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0];
        let step = steps.iter().copied().find(|s| (*s / vl) as f32 * width >= 80.0).unwrap_or(3600.0);
        let mut t = (vs / step).floor() * step;
        while t <= vs + vl {
            let x = to_x(t);
            if x >= rect.left() - 1.0 {
                painter.line_segment([Pos2::new(x, ruler.bottom() - 8.0), Pos2::new(x, ruler.bottom())], Stroke::new(1.0, TEXT_DIM));
                painter.text(Pos2::new(x + 3.0, ruler.top() + 3.0), Align2::LEFT_TOP, short_time(t, step), FontId::monospace(10.5), TEXT_DIM);
                for k in 1..5 {
                    let xs = to_x(t + step * k as f64 / 5.0);
                    painter.line_segment([Pos2::new(xs, ruler.bottom() - 4.0), Pos2::new(xs, ruler.bottom())], Stroke::new(1.0, Color32::from_gray(70)));
                }
            }
            t += step;
        }

        // thumbnails, tiled along the video lane
        if let Some(m) = &self.media {
            if !m.thumb_textures.is_empty() {
                let (tw, th) = {
                    let s = m.thumb_textures[0].1.resolution_vec2();
                    (s.x * (VIDEO_H - 4.0) / s.y, VIDEO_H - 4.0)
                };
                let vclip = painter.with_clip_rect(video.shrink(1.0));
                let mut x = video.left();
                while x < video.right() {
                    let tc = to_t(x + tw / 2.0).clamp(0.0, dur);
                    let nearest = m
                        .thumb_textures
                        .iter()
                        .min_by(|a, b| (a.0 - tc).abs().total_cmp(&(b.0 - tc).abs()))
                        .map(|(_, t)| t.id());
                    if let Some(id) = nearest {
                        let r = Rect::from_min_size(Pos2::new(x, video.top() + 2.0), Vec2::new(tw, th));
                        vclip.image(id, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_gray(200));
                    }
                    x += tw;
                }
            } else {
                painter.text(video.center(), Align2::CENTER_CENTER, "Making thumbnails…", FontId::proportional(12.0), TEXT_DIM);
            }
            // end of video
            let xe = to_x(dur);
            if xe < rect.right() {
                painter.rect_filled(Rect::from_min_max(Pos2::new(xe, marker.top()), rect.right_bottom()), CornerRadius::ZERO, BG);
            }
        }

        // sequences: shaded across both lanes, flags in the marker lane
        let hover = resp.hover_pos();
        let mut hover_cursor = None;
        let mclip = painter.with_clip_rect(Rect::from_min_max(marker.min, video.max));
        let preview_create = if let Drag::Create { anchor, lo, hi } = self.drag {
            hover.or(resp.interact_pointer_pos()).map(|p| {
                let t = self.snap(to_t(p.x)).clamp(lo, hi);
                (anchor.min(t), anchor.max(t))
            })
        } else {
            None
        };
        for s in self.seqs.items() {
            let color = SEQ_COLORS[(s.id as usize) % SEQ_COLORS.len()];
            let (x0, x1) = (to_x(s.start), to_x(s.end));
            let selected = self.selected == Some(s.id);
            let band = Rect::from_min_max(Pos2::new(x0, marker.top()), Pos2::new(x1, video.bottom()));
            mclip.rect_filled(band, CornerRadius::ZERO, color.gamma_multiply(if selected { 0.28 } else { 0.16 }));
            let bar = Rect::from_min_max(Pos2::new(x0, marker.top() + 5.0), Pos2::new(x1, marker.bottom() - 5.0));
            mclip.rect_filled(bar, CornerRadius::same(4), color.gamma_multiply(if selected { 1.0 } else { 0.8 }));
            if selected {
                mclip.rect_stroke(bar, CornerRadius::same(4), Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
            }
            for (x, left) in [(x0, true), (x1, false)] {
                mclip.line_segment([Pos2::new(x, marker.top()), Pos2::new(x, video.bottom())], Stroke::new(2.0, color));
                let tip = if left { 8.0 } else { -8.0 };
                mclip.add(egui::Shape::convex_polygon(
                    vec![Pos2::new(x, marker.top()), Pos2::new(x + tip, marker.top()), Pos2::new(x, marker.top() + 9.0)],
                    color,
                    Stroke::NONE,
                ));
            }
            if x1 - x0 > 30.0 {
                let n = self.seqs.number_of(s.id).unwrap_or(0);
                mclip.text(bar.center(), Align2::CENTER_CENTER, format!("{n:02}"), FontId::proportional(13.0), Color32::BLACK);
            }
            if let Some(p) = hover {
                if marker.contains(p) && self.drag == Drag::None {
                    if (p.x - x0).abs() <= EDGE_GRAB || (p.x - x1).abs() <= EDGE_GRAB {
                        hover_cursor = Some(CursorIcon::ResizeHorizontal);
                    } else if p.x > x0 && p.x < x1 {
                        hover_cursor = Some(CursorIcon::Grab);
                    }
                }
            }
        }
        if let Some((a, b)) = preview_create {
            let r = Rect::from_min_max(Pos2::new(to_x(a), marker.top() + 5.0), Pos2::new(to_x(b), marker.bottom() - 5.0));
            mclip.rect_filled(r, CornerRadius::same(4), ACCENT.gamma_multiply(0.6));
            mclip.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }
        if let Some(ps) = self.pending_start {
            let x = to_x(ps);
            mclip.line_segment([Pos2::new(x, marker.top()), Pos2::new(x, video.bottom())], Stroke::new(2.0, ACCENT));
            mclip.add(egui::Shape::convex_polygon(
                vec![Pos2::new(x, marker.top()), Pos2::new(x + 10.0, marker.top() + 6.0), Pos2::new(x, marker.top() + 12.0)],
                ACCENT,
                Stroke::NONE,
            ));
            mclip.text(Pos2::new(x + 12.0, marker.center().y + 4.0), Align2::LEFT_CENTER, "start", FontId::proportional(11.0), ACCENT);
        }
        if self.seqs.items().is_empty() && self.pending_start.is_none() && self.drag == Drag::None {
            painter.text(marker.center(), Align2::CENTER_CENTER, "Drag here to mark a sequence", FontId::proportional(12.0), TEXT_DIM);
        }

        // playhead
        let xp = to_x(self.playhead);
        if xp >= rect.left() - 1.0 && xp <= rect.right() + 1.0 {
            painter.line_segment([Pos2::new(xp, ruler.top()), Pos2::new(xp, rect.bottom())], Stroke::new(1.5, PLAYHEAD));
            painter.add(egui::Shape::convex_polygon(
                vec![Pos2::new(xp - 6.0, ruler.top()), Pos2::new(xp + 6.0, ruler.top()), Pos2::new(xp, ruler.top() + 8.0)],
                PLAYHEAD,
                Stroke::NONE,
            ));
        }

        if self.exporting() {
            return;
        }

        // zoom and scroll with the wheel
        if resp.hovered() {
            let (scroll, zoom_delta, ctrl) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.ctrl));
            if let Some(p) = hover {
                let at = to_t(p.x);
                if zoom_delta != 1.0 {
                    let new_len = self.view_len / zoom_delta as f64;
                    let frac = (at - self.view_start) / self.view_len;
                    self.view_len = new_len;
                    self.clamp_view();
                    self.view_start = at - frac * self.view_len;
                    self.clamp_view();
                } else if !ctrl && (scroll.x != 0.0 || scroll.y != 0.0) && self.view_len < dur {
                    let d = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    self.view_start -= (d / width) as f64 * self.view_len;
                    self.clamp_view();
                }
            }
        }

        // pointer
        let (min_len, _) = (self.frame_len(), ());
        if resp.drag_started() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = to_t(p.x);
                self.drag = Drag::Scrub;
                if marker.contains(p) {
                    let mut hit = Drag::None;
                    for s in self.seqs.items() {
                        let (x0, x1) = (to_x(s.start), to_x(s.end));
                        if (p.x - x1).abs() <= EDGE_GRAB {
                            hit = Drag::End(s.id);
                        } else if (p.x - x0).abs() <= EDGE_GRAB {
                            hit = Drag::Start(s.id);
                        } else if p.x > x0 && p.x < x1 {
                            hit = Drag::Move { id: s.id, grab: t - s.start };
                        }
                        if hit != Drag::None {
                            self.selected = Some(s.id);
                            break;
                        }
                    }
                    if hit == Drag::None {
                        let st = self.snap(t);
                        if let Some((lo, hi)) = self.seqs.free_gap(st, dur, None) {
                            hit = Drag::Create { anchor: st, lo, hi };
                            self.pending_start = None;
                        }
                    }
                    if hit != Drag::None {
                        self.drag = hit;
                    }
                }
                if self.drag == Drag::Scrub {
                    self.seek(t);
                }
            }
        }
        if resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = self.snap(to_t(p.x));
                match self.drag {
                    Drag::Scrub => self.seek(to_t(p.x)),
                    Drag::Start(id) => {
                        self.seqs.set_start(id, t, min_len, dur);
                        if let Some(s) = self.seqs.get(id) {
                            self.seek(s.start);
                        }
                    }
                    Drag::End(id) => {
                        self.seqs.set_end(id, t, min_len, dur);
                        if let Some(s) = self.seqs.get(id) {
                            self.seek(s.end);
                        }
                    }
                    Drag::Move { id, grab } => {
                        let start = self.snap(to_t(p.x) - grab);
                        self.seqs.move_to(id, start, dur);
                        if let Some(s) = self.seqs.get(id) {
                            self.seek(s.start);
                        }
                    }
                    Drag::Create { lo, hi, .. } => self.seek(t.clamp(lo, hi)),
                    Drag::None => {}
                }
                // follow the pointer past the edges while dragging
                if p.x > rect.right() - 10.0 || p.x < rect.left() + 10.0 {
                    let dir = if p.x > rect.right() - 10.0 { 1.0 } else { -1.0 };
                    self.view_start += dir * self.view_len * 0.01;
                    self.clamp_view();
                    ui.ctx().request_repaint();
                }
            }
        }
        if resp.drag_stopped() {
            if let (Drag::Create { anchor, lo, hi }, Some(p)) = (self.drag, resp.interact_pointer_pos()) {
                let t = self.snap(to_t(p.x)).clamp(lo, hi);
                match self.seqs.add(anchor, t, min_len, dur) {
                    Ok(id) => {
                        self.selected = Some(id);
                        let n = self.seqs.number_of(id).unwrap_or(0);
                        self.notice = Some((format!("Sequence {n} added."), false));
                    }
                    Err(e) => self.notice = Some((e, true)),
                }
            }
            self.drag = Drag::None;
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = to_t(p.x);
                if marker.contains(p) {
                    self.selected = self.seqs.at(t).map(|s| s.id);
                }
                self.seek(t);
            }
        }
        if resp.secondary_clicked() {
            self.context_target = resp.interact_pointer_pos().and_then(|p| self.seqs.at(to_t(p.x)).map(|s| s.id));
            if let Some(id) = self.context_target {
                self.selected = Some(id);
            }
        }
        let target = self.context_target;
        let mut delete = None;
        resp.context_menu(|ui| {
            if let Some(id) = target {
                let n = self.seqs.number_of(id).unwrap_or(0);
                if ui.button(format!("Delete sequence {n:02}")).clicked() {
                    delete = Some(id);
                    ui.close();
                }
            } else {
                if ui.button("Set start marker here").clicked() {
                    self.set_start_marker();
                    ui.close();
                }
                if ui.add_enabled(self.pending_start.is_some(), egui::Button::new("Set end marker here")).clicked() {
                    self.set_end_marker();
                    ui.close();
                }
            }
        });
        if let Some(id) = delete {
            self.seqs.remove(id);
            self.selected = None;
        }
        match self.drag {
            Drag::Start(_) | Drag::End(_) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
            Drag::Move { .. } => ui.ctx().set_cursor_icon(CursorIcon::Grabbing),
            Drag::Create { .. } => ui.ctx().set_cursor_icon(CursorIcon::Crosshair),
            _ => {
                if let Some(c) = hover_cursor {
                    ui.ctx().set_cursor_icon(c);
                }
            }
        }
    }

    fn export_bar(&mut self, ui: &mut egui::Ui) {
        let busy = self.exporting();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                ui.label("Filename prefix");
                ui.add(egui::TextEdit::singleline(&mut self.prefix).desired_width(170.0).hint_text("e.g. holiday"));
                ui.add_space(10.0);
                ui.label("Format");
                egui::ComboBox::from_id_salt("format")
                    .width(250.0)
                    .selected_text(FORMATS[self.format].label)
                    .show_ui(ui, |ui| {
                        for (i, f) in FORMATS.iter().enumerate() {
                            ui.selectable_value(&mut self.format, i, f.label);
                        }
                    });
                ui.add_space(10.0);
                ui.label("Save to");
                let folder = self
                    .out_dir
                    .as_ref()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "(the video's folder)".into());
                // keep the end of a long path (the folder's own name matters most)
                let room = (ui.available_width() - 320.0).max(60.0);
                let max_chars = (room / 7.0) as usize;
                let chars: Vec<char> = folder.chars().collect();
                let shown = if chars.len() > max_chars {
                    format!("…{}", chars[chars.len() - max_chars.saturating_sub(1)..].iter().collect::<String>())
                } else {
                    folder.clone()
                };
                ui.add_sized(
                    [room, 20.0],
                    egui::Label::new(egui::RichText::new(shown).color(TEXT_DIM)).truncate(),
                )
                .on_hover_text(format!("Where the new videos are written:\n{folder}"));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count = self.seqs.items().iter().filter(|s| s.enabled).count();
                if busy {
                    if ui.button("Cancel").clicked() {
                        if let Some(e) = &self.exporter {
                            e.cancel();
                        }
                    }
                } else {
                    let label = match count {
                        0 => "⤓  Export".to_string(),
                        1 => "⤓  Export 1 sequence".to_string(),
                        n => format!("⤓  Export {n} sequences"),
                    };
                    let can = count > 0 && self.media.is_some() && self.ffmpeg.is_some();
                    let btn = egui::Button::new(egui::RichText::new(label).strong().color(Color32::WHITE))
                        .fill(if can { ACCENT } else { Color32::from_rgb(0x3a, 0x3b, 0x44) })
                        .min_size(Vec2::new(180.0, 30.0));
                    if ui.add_enabled(can, btn).clicked() {
                        self.start_export(ui.ctx());
                    }
                    if ui.add_enabled(self.media.is_some(), egui::Button::new("Change…")).clicked() {
                        let mut d = rfd::FileDialog::new().set_title("Save the sequences to…");
                        if let Some(o) = &self.out_dir {
                            d = d.set_directory(o);
                        }
                        if let Some(p) = d.pick_folder() {
                            self.out_dir = Some(p);
                        }
                    }
                }
            });
        });
        ui.add_space(4.0);
        // progress bar: always shown so its place doesn't jump
        let snapshot = self.exporter.as_ref().map(|e| e.progress.lock().unwrap().clone());
        let (frac, text) = match &snapshot {
            Some(p) if p.running => (
                p.overall,
                format!(
                    "Exporting {} of {}  —  {}  ({:.0}%)   ·   overall {:.0}%",
                    p.current + 1,
                    p.total,
                    p.current_name,
                    p.current_fraction * 100.0,
                    p.overall * 100.0
                ),
            ),
            Some(p) if p.finished => {
                let mut t = if p.cancelled {
                    format!("Export cancelled — {} of {} written", p.written.len(), p.total)
                } else {
                    format!("Done — {} of {} sequences exported", p.written.len(), p.total)
                };
                if !p.errors.is_empty() {
                    t.push_str(&format!("  ·  {} failed", p.errors.len()));
                }
                (if p.cancelled { p.overall } else { 1.0 }, t)
            }
            _ => (0.0, "Ready to export".to_string()),
        };
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_height(20.0)
                .text(egui::RichText::new(text).color(Color32::WHITE))
                .fill(if snapshot.as_ref().map(|p| !p.errors.is_empty()).unwrap_or(false) {
                    Color32::from_rgb(0xc0, 0x4a, 0x3a)
                } else if frac <= 0.0 {
                    Color32::TRANSPARENT
                } else {
                    ACCENT
                }),
        );
        if let Some(p) = &snapshot {
            if p.finished {
                ui.horizontal_wrapped(|ui| {
                    for e in p.errors.iter().take(3) {
                        ui.label(egui::RichText::new(e).color(Color32::from_rgb(0xff, 0x8a, 0x7a)).size(12.0));
                    }
                    if !p.written.is_empty() {
                        if let Some(dir) = p.written[0].parent() {
                            if ui.small_button("Show folder").clicked() {
                                open_folder(dir);
                            }
                        }
                    }
                });
            }
        }
    }
}

fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

impl eframe::App for CutApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // dropped files open too
        let dropped: Option<PathBuf> = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
        if let Some(p) = dropped {
            if !self.exporting() {
                self.load(&ctx, p);
            }
        }
        self.handle_keys(&ctx);
        // seeking while playing carries on playing from the new place once the pointer lets go
        if self.resume_play && self.drag == Drag::None && !ctx.input(|i| i.pointer.any_down()) {
            self.resume_play = false;
            if self.player.is_none() {
                self.toggle_play(&ctx);
            }
        }
        self.pump_frames(&ctx);
        self.collect_frame_results();

        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(Color32::from_rgb(0x1f, 0x20, 0x25)).inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ui, |ui| self.top_bar(ui));

        egui::Panel::bottom("export")
            .frame(egui::Frame::new().fill(Color32::from_rgb(0x1f, 0x20, 0x25)).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| self.export_bar(ui));

        egui::Panel::bottom("timeline")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| {
                self.transport(ui);
                ui.add_space(4.0);
                self.timeline(ui);
                if let Some((msg, err)) = &self.notice {
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(msg).size(12.0).color(if *err {
                        Color32::from_rgb(0xff, 0xb0, 0x5a)
                    } else {
                        TEXT_DIM
                    }));
                }
            });

        egui::Panel::right("list")
            .resizable(true)
            .default_size(300.0)
            .min_size(240.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ui, |ui| self.sequence_list(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::BLACK))
            .show(ui, |ui| self.preview(ui));

        if self.player.is_some() || self.exporting() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        // --screenshot: draw about 120 frames, save the window's picture and quit
        if let Some(path) = self.shot_path.clone() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            self.shot_frames += 1;
            if self.shot_frames >= 120 && !self.shot_sent {
                self.shot_sent = true;
                let c2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.resolution();
                    let mut bytes = Vec::with_capacity(w * h * 4);
                    for p in img.pixels() {
                        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
                    }
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Err(e) = image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
                        eprintln!("couldn't save screenshot: {e}");
                    }
                    c2.send_viewport_cmd(egui::ViewportCommand::Close);
                    c2.request_repaint();
                });
            }
            ctx.request_repaint();
        }
    }
}
