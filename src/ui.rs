// Intent: a responsive, readable editing desk; charcoal layers, violet focus,
// one-pixel boundaries, system sans and tabular timing. Spacing follows 8px units.
use aperture_windows::{
    capture::Recorder,
    jobs::{self, Event, FrameWorker, Job},
    media,
    model::*,
    platform,
};
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
const BG: Color32 = crate::design::CANVAS;
const SURFACE: Color32 = crate::design::SURFACE;
const ACCENT: Color32 = Color32::from_rgb(0, 210, 255);
const MUTED: Color32 = Color32::from_rgb(153, 161, 178);
#[derive(PartialEq)]
enum Page {
    Studio,
    Record,
    Downloads,
    Settings,
}
pub struct Studio {
    prefs: Preferences,
    project: Project,
    project_path: String,
    page: Page,
    selected: Option<u64>,
    playhead: f64,
    playing: bool,
    last_frame: Instant,
    pixels_per_second: f32,
    import_path: String,
    import_rx: Option<mpsc::Receiver<Result<Asset, String>>>,
    frame_worker: FrameWorker,
    generation: u64,
    last_request: f64,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
    job: Option<Job>,
    job_progress: f32,
    job_message: String,
    job_output: Option<PathBuf>,
    links: String,
    queue_dirty: bool,
    last_save: Instant,
    record_system: bool,
    record_mic: bool,
    record_fps: u32,
    record_folder: Option<PathBuf>,
    record_index: usize,
    recorder: Option<Recorder>,
    record_start: Option<mpsc::Receiver<Result<Recorder, String>>>,
    record_finish: Option<mpsc::Receiver<Result<Asset, String>>>,
    countdown: Option<Instant>,
    paused_recording: bool,
    finishing_all: bool,
}
impl Studio {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SURFACE;
        style.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        style.spacing.item_spacing = Vec2::new(10., 10.);
        style.spacing.button_padding = Vec2::new(12., 8.);
        cc.egui_ctx.set_style(style);
        crate::design::configure(&cc.egui_ctx, ACCENT, true);
        crate::design::chrome(cc, true);
        let path = config_dir().join("settings.json");
        let mut prefs: Preferences = std::fs::read(path)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        for d in &mut prefs.queue {
            if matches!(d.state, DownloadState::Running | DownloadState::Queued) {
                d.state = DownloadState::Paused;
                d.message = "Resume when ready".into();
            }
        }
        let frame_worker = FrameWorker::new(prefs.ffmpeg.clone());
        Self {
            prefs,
            project: Project::default(),
            project_path: String::new(),
            page: Page::Studio,
            selected: None,
            playhead: 0.,
            playing: false,
            last_frame: Instant::now(),
            pixels_per_second: 72.,
            import_path: String::new(),
            import_rx: None,
            frame_worker,
            generation: 0,
            last_request: -1.,
            texture: None,
            error: None,
            job: None,
            job_progress: 0.,
            job_message: String::new(),
            job_output: None,
            links: String::new(),
            queue_dirty: false,
            last_save: Instant::now(),
            record_system: true,
            record_mic: false,
            record_fps: 30,
            record_folder: None,
            record_index: 0,
            recorder: None,
            record_start: None,
            record_finish: None,
            countdown: None,
            paused_recording: false,
            finishing_all: false,
        }
    }
    fn persist(&mut self) {
        if let Err(e) = write_json(&config_dir().join("settings.json"), &self.prefs) {
            self.error = Some(e);
        }
        self.queue_dirty = false;
        self.last_save = Instant::now();
    }
    fn import(&mut self, paths: Vec<PathBuf>) {
        self.import_rx = Some(jobs::import_async(self.prefs.ffprobe.clone(), paths));
    }
    fn busy(&self) -> bool {
        self.job.is_some()
            || self.recorder.is_some()
            || self.record_start.is_some()
            || self.record_finish.is_some()
    }
    fn start_download(&mut self, id: u64) {
        if self.busy() {
            self.error = Some("Finish or pause the current job first".into());
            return;
        }
        let preferences = self.prefs.clone();
        if let Some(d) = self.prefs.queue.iter_mut().find(|d| d.id == id) {
            match jobs::download_args(&preferences, &d.clone()) {
                Ok(args) => {
                    d.state = DownloadState::Running;
                    d.message = "Connecting…".into();
                    self.job = Some(Job::start(
                        self.prefs.downloader.clone(),
                        args,
                        1.,
                        "Download",
                        Some(id),
                    ));
                    self.queue_dirty = true;
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
    fn export(&mut self) {
        if self.busy() {
            return;
        }
        let out = self.prefs.output.join(format!(
            "{}-{}.mp4",
            self.project
                .name
                .replace(|c: char| !c.is_alphanumeric() && c != '-' && c != '_', "_"),
            next_id()
        ));
        match media::export_args(&self.project, &out) {
            Ok(args) => {
                if let Err(e) = std::fs::create_dir_all(&self.prefs.output) {
                    self.error = Some(e.to_string());
                    return;
                }
                self.job_output = Some(out);
                self.job = Some(Job::start(
                    self.prefs.ffmpeg.clone(),
                    args,
                    self.project.duration(),
                    "Export",
                    None,
                ));
            }
            Err(e) => self.error = Some(e),
        }
    }
    fn stop_segment(&mut self, finish: bool) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.finishing_all = finish;
        self.paused_recording = !finish;
        let (tx, rx) = mpsc::channel();
        let p = self.prefs.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<Asset, String> {
                let (video, sounds) = recorder.finish()?;
                let out = video.with_extension("mp4");
                let args = aperture_windows::capture::finalize_args(&video, &sounds, &out);
                let output = platform::command(&p.ffmpeg)
                    .args(args)
                    .output()
                    .map_err(|e| e.to_string())?;
                if !output.status.success() {
                    return Err(String::from_utf8_lossy(&output.stderr)
                        .chars()
                        .take(2000)
                        .collect());
                }
                media::probe(&p.ffprobe, &out)
            })();
            let _ = tx.send(result);
        });
        self.record_finish = Some(rx);
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let imports: Vec<_> = self
            .import_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for result in imports {
            match result {
                Ok(a) => self.project.add(a),
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(rx) = &self.record_start {
            match rx.try_recv() {
                Ok(Ok(recorder)) => {
                    self.recorder = Some(recorder);
                    self.record_start = None;
                }
                Ok(Err(e)) => {
                    self.error = Some(e);
                    self.record_start = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                Err(_) => {}
            }
        }
        if let Some(rx) = &self.record_finish
            && let Ok(result) = rx.try_recv()
        {
            match result {
                Ok(a) => {
                    self.project.add(a);
                    self.error=Some(if self.finishing_all{"Recording saved and added to the timeline. Save the project to retain the session."}else{"Segment saved. Resume starts a new segment after the countdown."}.into());
                }
                Err(e) => self.error = Some(e),
            }
            self.record_finish = None;
        }
        if let Some(deadline) = self.countdown
            && Instant::now() >= deadline
        {
            self.countdown = None;
            let folder = self
                .record_folder
                .clone()
                .unwrap_or_else(|| self.prefs.output.join(format!("Capture-{}", next_id())));
            self.record_folder = Some(folder.clone());
            self.record_index += 1;
            let index = self.record_index;
            let p = self.prefs.clone();
            let system = self.record_system;
            let mic = self.record_mic;
            let fps = self.record_fps;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(Recorder::start(&p, folder, index, system, mic, fps));
            });
            self.record_start = Some(rx);
            self.paused_recording = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let events: Vec<_> = self
            .job
            .as_ref()
            .map(|j| j.rx.try_iter().collect())
            .unwrap_or_default();
        for event in events {
            match event {
                Event::Progress(progress, message) => {
                    self.job_progress = progress;
                    self.job_message = message;
                    if let Some(id) = self.job.as_ref().and_then(|j| j.download)
                        && let Some(d) = self.prefs.queue.iter_mut().find(|d| d.id == id)
                    {
                        d.progress = progress;
                    }
                }
                Event::Done(result) => {
                    let id = self.job.as_ref().and_then(|j| j.download);
                    if let Some(id) = id {
                        if let Some(d) = self.prefs.queue.iter_mut().find(|d| d.id == id) {
                            match result {
                                Ok(path) => {
                                    d.state = DownloadState::Done;
                                    d.progress = 1.;
                                    d.message = path.clone();
                                    if PathBuf::from(&path).is_file() {
                                        self.import(vec![PathBuf::from(path)]);
                                    }
                                }
                                Err(e) => {
                                    if d.state == DownloadState::Running {
                                        d.state = DownloadState::Failed;
                                    }
                                    d.message = e;
                                }
                            }
                            self.queue_dirty = true;
                        }
                    } else {
                        self.error = Some(match result {
                            Ok(_) => format!(
                                "Export saved: {}",
                                self.job_output
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default()
                            ),
                            Err(e) => e,
                        });
                    }
                    self.job = None;
                    self.job_progress = 0.;
                }
            }
        }
        if self.queue_dirty && self.last_save.elapsed() > Duration::from_secs(1) {
            self.persist();
        }
        let dt = self.last_frame.elapsed().as_secs_f64();
        self.last_frame = Instant::now();
        if self.playing {
            self.playhead += dt;
            if self.playhead >= self.project.duration() {
                self.playhead = 0.;
                self.playing = false;
            }
        }
        if (self.playhead - self.last_request).abs() > 0.07
            && let Some(c) = self
                .project
                .clips
                .iter()
                .filter(|c| {
                    c.asset.video
                        && !c.asset.still
                        && self.playhead >= c.start
                        && self.playhead < c.end()
                })
                .max_by_key(|c| c.track)
        {
            let generation = self.generation + 1;
            let time = c.source_in + (self.playhead - c.start) * c.speed;
            if self.frame_worker.request(c.asset.clone(), time, generation) {
                self.generation = generation;
                self.last_request = self.playhead;
            }
        }
        for (generation, result) in self.frame_worker.rx.try_iter() {
            if generation + 1 >= self.generation
                && let Ok(image) = result
            {
                let size = [image.width() as usize, image.height() as usize];
                self.texture = Some(ctx.load_texture(
                    "preview",
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
    }
    fn heading(ui: &mut egui::Ui, title: &str, detail: &str) {
        ui.label(RichText::new(title).size(27.).strong());
        ui.label(RichText::new(detail).color(MUTED));
        ui.add_space(12.);
    }
    fn record(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Record without distractions",
            "Desktop capture with native WASAPI system sound and microphone. Three-second countdown, then automatic minimization.",
        );
        ui.checkbox(&mut self.record_system, "System sound (WASAPI loopback)");
        ui.checkbox(&mut self.record_mic, "Microphone (default Windows input)");
        ui.add(egui::Slider::new(&mut self.record_fps, 15..=60).text("Frames per second"));
        ui.label("Captures the Windows desktop at a 1920×1080 canvas. Keep private windows off the captured desktop.");
        ui.add_space(24.);
        if let Some(recorder) = &self.recorder {
            ui.label(
                RichText::new(format!(
                    "Recording · {:.0}s",
                    recorder.started.elapsed().as_secs_f64()
                ))
                .size(32.)
                .color(Color32::LIGHT_RED),
            );
            ui.horizontal(|ui| {
                if ui.button("Pause & save segment").clicked() {
                    self.stop_segment(false);
                }
                if ui.button("Finish recording").clicked() {
                    self.stop_segment(true);
                }
            });
        } else if let Some(deadline) = self.countdown {
            ui.label(
                RichText::new(format!(
                    "Starting in {}",
                    deadline.saturating_duration_since(Instant::now()).as_secs() + 1
                ))
                .size(40.),
            );
            if ui.button("Cancel countdown").clicked() {
                self.countdown = None;
            }
        } else if self.record_start.is_some() || self.record_finish.is_some() {
            ui.spinner();
            ui.label("Finalizing capture safely…");
        } else if ui
            .add_enabled(
                self.job.is_none(),
                egui::Button::new(if self.paused_recording {
                    "Resume recording"
                } else {
                    "Start recording"
                }),
            )
            .clicked()
        {
            if !self.paused_recording {
                self.record_folder = None;
                self.record_index = 0;
            }
            self.countdown = Some(Instant::now() + Duration::from_secs(3));
        }
        ui.add_space(24.);
        ui.label(RichText::new("Each pause produces an independent recoverable segment. The recording page remains the place to pause/resume—there is no floating recording bar.").color(MUTED));
        if let Some(folder) = &self.record_folder {
            ui.label(format!("Session files: {}", folder.display()));
        }
    }
    fn downloads(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            "Bring your references in",
            "Paste several YouTube, Instagram, TikTok or Facebook video links. Access depends on the site's permissions and yt-dlp support.",
        );
        ui.add(
            egui::TextEdit::multiline(&mut self.links)
                .desired_rows(3)
                .hint_text("One video URL per line"),
        );
        if ui.button("Add links to queue").clicked() {
            for link in self.links.split_whitespace() {
                match Download::new(link) {
                    Ok(d) => self.prefs.queue.push(d),
                    Err(e) => self.error = Some(e),
                }
            }
            self.links.clear();
            self.queue_dirty = true;
        }
        let mut start = None;
        for d in &mut self.prefs.queue {
            egui::Frame::new()
                .fill(SURFACE)
                .corner_radius(12)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.label(RichText::new(&d.url).strong());
                    ui.horizontal(|ui| {
                        ui.label("Start (s)");
                        self.queue_dirty |= ui
                            .add(
                                egui::DragValue::new(&mut d.start)
                                    .range(0.0..=86400.0)
                                    .speed(0.1),
                            )
                            .changed();
                        let mut trimmed = d.end.is_some();
                        if ui.checkbox(&mut trimmed, "Trim end").changed() {
                            d.end = trimmed.then_some(d.start + 30.);
                            self.queue_dirty = true;
                        }
                        if let Some(end) = &mut d.end {
                            self.queue_dirty |= ui
                                .add(egui::DragValue::new(end).range(0.1..=86400.0).speed(0.1))
                                .changed();
                        }
                    });
                    ui.add(egui::ProgressBar::new(d.progress).text(format!("{:?}", d.state)));
                    ui.label(&d.message);
                    ui.horizontal(|ui| {
                        if matches!(
                            d.state,
                            DownloadState::Queued | DownloadState::Paused | DownloadState::Failed
                        ) && ui.button("Download / resume").clicked()
                        {
                            start = Some(d.id);
                        }
                        if d.state == DownloadState::Running {
                            if ui.button("Pause").clicked() {
                                if let Some(job) = &self.job {
                                    job.stop();
                                }
                                d.state = DownloadState::Paused;
                                self.queue_dirty = true;
                            }
                            if ui.button("Cancel").clicked() {
                                if let Some(job) = &self.job {
                                    job.stop();
                                }
                                d.state = DownloadState::Cancelled;
                                self.queue_dirty = true;
                            }
                        }
                    });
                });
            ui.add_space(10.);
        }
        if let Some(id) = start {
            self.start_download(id);
        }
    }
    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().slider_width = (ui.available_width() - 180.).clamp(60., 260.);
        ui.heading("Inspector");
        let Some(id) = self.selected else {
            ui.label("Select a timeline clip");
            return;
        };
        let mut split = false;
        let mut delete = false;
        let mut relink = false;
        if let Some(c) = self.project.clips.iter_mut().find(|c| c.id == id) {
            ui.label(
                c.asset
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
            );
            ui.add(
                egui::DragValue::new(&mut c.start)
                    .range(0.0..=86400.0)
                    .prefix("Timeline: ")
                    .suffix(" s"),
            );
            ui.add(
                egui::DragValue::new(&mut c.source_in)
                    .range(0.0..=c.source_out - 0.01)
                    .prefix("In: ")
                    .suffix(" s"),
            );
            ui.add(
                egui::DragValue::new(&mut c.source_out)
                    .range(
                        c.source_in + 0.01..=if c.asset.still {
                            3600.
                        } else {
                            c.asset.duration
                        },
                    )
                    .prefix("Out: ")
                    .suffix(" s"),
            );
            ui.add(
                egui::Slider::new(&mut c.speed, 0.25..=4.)
                    .step_by(0.01)
                    .text("Speed ×"),
            );
            ui.add(egui::Slider::new(&mut c.volume, 0.0..=5.0).text("Volume ×"));
            ui.checkbox(&mut c.muted, "Mute clip audio");
            ui.add(egui::Slider::new(&mut c.track, 0..=5).text("Track / layer"));
            ui.separator();
            ui.add(egui::Slider::new(&mut c.effects.brightness, -1.0..=1.0).text("Brightness"));
            ui.add(egui::Slider::new(&mut c.effects.contrast, 0.0..=3.0).text("Contrast"));
            ui.add(egui::Slider::new(&mut c.effects.saturation, 0.0..=3.0).text("Saturation"));
            ui.checkbox(&mut c.effects.grayscale, "Monochrome");
            ui.add(egui::Slider::new(&mut c.effects.blur, 0.0..=20.0).text("Full-frame blur"));
            ui.add(egui::Slider::new(&mut c.effects.scale, 0.1..=4.0).text("Picture scale"));
            ui.add(egui::DragValue::new(&mut c.effects.x).prefix("X "));
            ui.add(egui::DragValue::new(&mut c.effects.y).prefix("Y "));
            ui.add(egui::Slider::new(&mut c.effects.fade_in, 0.0..=5.0).text("Fade in"));
            ui.add(egui::Slider::new(&mut c.effects.fade_out, 0.0..=5.0).text("Fade out"));
            if ui.button("Reset effects & speed").clicked() {
                c.effects = Effects::default();
                c.speed = 1.;
            }
            split = ui.button("Split at playhead").clicked();
            delete = ui.button("Remove clip").clicked();
            relink = ui.button("Relink missing source").clicked();
        }
        if split {
            self.project.split(id, self.playhead);
        }
        if delete {
            self.project.clips.retain(|c| c.id != id);
            self.selected = None;
        }
        if relink
            && let Some(path) = platform::pick_file()
            && let Some(c) = self.project.clips.iter_mut().find(|c| c.id == id)
        {
            c.asset.path = path;
        }
    }
    fn timeline(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Sequence");
            ui.label(format!(
                "{:.2}s / {:.2}s",
                self.playhead,
                self.project.duration()
            ));
            ui.add(egui::Slider::new(&mut self.pixels_per_second, 12.0..=240.0).text("Zoom"));
            if ui.button("Split").clicked()
                && let Some(id) = self.selected
            {
                self.project.split(id, self.playhead);
            }
        });
        let total = self.project.duration().max(10.);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            let width = (total as f32 * self.pixels_per_second + 180.).max(ui.available_width());
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, 240.), egui::Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8, SURFACE);
            for second in 0..=total.ceil() as u32 {
                let x = rect.left() + second as f32 * self.pixels_per_second;
                if second % 5 == 0 {
                    painter.line_segment(
                        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                        Stroke::new(1_f32, Color32::from_gray(44)),
                    );
                    painter.text(
                        egui::pos2(x + 4., rect.top() + 8.),
                        egui::Align2::LEFT_TOP,
                        format!("{second}s"),
                        egui::FontId::monospace(11.),
                        MUTED,
                    );
                }
            }
            if (response.clicked() || response.dragged())
                && let Some(pointer) = response.interact_pointer_pos()
            {
                self.playhead = ((pointer.x - rect.left()) / self.pixels_per_second) as f64;
                self.playhead = self.playhead.clamp(0., total);
                self.playing = false;
            }
            let mut hit = None;
            let mut moved = None;
            for c in &self.project.clips {
                let y = rect.top() + 35. + c.track as f32 * 31.;
                let r = egui::Rect::from_min_size(
                    egui::pos2(rect.left() + c.start as f32 * self.pixels_per_second, y),
                    Vec2::new((c.duration() as f32 * self.pixels_per_second).max(8.), 27.),
                );
                let interact = ui.interact(r, egui::Id::new(c.id), egui::Sense::click_and_drag());
                let color = if self.selected == Some(c.id) {
                    ACCENT
                } else if c.asset.video {
                    Color32::from_rgb(69, 87, 124)
                } else {
                    Color32::from_rgb(47, 111, 98)
                };
                painter.rect_filled(r, 5, color);
                painter.text(
                    r.left_center() + Vec2::new(7., 0.),
                    egui::Align2::LEFT_CENTER,
                    c.asset
                        .path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    egui::FontId::proportional(11.),
                    Color32::WHITE,
                );
                if interact.clicked() {
                    hit = Some(c.id);
                }
                if interact.dragged() {
                    hit = Some(c.id);
                    let delta = interact.drag_delta().x / self.pixels_per_second;
                    moved = Some((c.id, delta));
                    break;
                }
            }
            if let Some((id, delta)) = moved
                && let Some(clip) = self.project.clips.iter_mut().find(|c| c.id == id)
            {
                clip.start = (clip.start + delta as f64).max(0.);
            }
            if let Some(id) = hit {
                self.selected = Some(id);
            }
            let x = rect.left() + self.playhead as f32 * self.pixels_per_second;
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                Stroke::new(2_f32, Color32::WHITE),
            );
        });
    }
    fn studio(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Import media…").clicked()
                && let Some(path) = platform::pick_file()
            {
                self.import(vec![path]);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.import_path)
                    .hint_text("Or paste a local media path"),
            );
            if ui.button("Add path").clicked() {
                self.import(vec![PathBuf::from(self.import_path.trim())]);
            }
            if ui.button("Export MP4").clicked() {
                self.export();
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.project_path)
                    .hint_text("Full .aperture.json project path"),
            );
            if ui.button("Save project").clicked()
                && let Err(e) = self.project.save(std::path::Path::new(&self.project_path))
            {
                self.error = Some(e);
            }
            if ui.button("Open project").clicked() {
                let path =
                    platform::pick_file().unwrap_or_else(|| PathBuf::from(&self.project_path));
                match Project::load(&path) {
                    Ok(p) => {
                        self.project = p;
                        self.project_path = path.display().to_string();
                        self.selected = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        });
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.project.name);
            if ui.button("16:9").clicked() {
                self.project.width = 1920;
                self.project.height = 1080;
            }
            if ui.button("9:16 status").clicked() {
                self.project.width = 1080;
                self.project.height = 1920;
            }
            ui.label(format!("{}×{}", self.project.width, self.project.height));
        });
        ui.add_space(8.);
        let available = ui.available_width();
        egui::Frame::new()
            .fill(Color32::BLACK)
            .corner_radius(12)
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(available, 260.));
                if let Some(texture) = &self.texture {
                    ui.add(
                        egui::Image::new(texture)
                            .fit_to_exact_size(Vec2::new(available.min(800.), 260.)),
                    );
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("Your next story starts here")
                                .size(24.)
                                .color(MUTED),
                        );
                    });
                }
            });
        ui.horizontal(|ui| {
            if ui
                .button(if self.playing {
                    "Pause preview"
                } else {
                    "Play silent source preview"
                })
                .clicked()
            {
                self.playing = !self.playing;
            }
            ui.label(
                RichText::new(
                    "Preview shows source frames; effects and mixed audio are rendered on export.",
                )
                .small()
                .color(MUTED),
            );
        });
        self.timeline(ui);
    }
}
impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        let dropped: Vec<_> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            self.import(dropped);
        }
        if ctx.input(|i| i.viewport().close_requested())
            && (self.recorder.is_some()
                || self.record_finish.is_some()
                || self.record_start.is_some())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.page = Page::Record;
            self.error =
                Some("Finish the recording before closing so its segment can be saved.".into());
        }
        egui::TopBottomPanel::top("top")
            .frame(crate::design::glass().inner_margin(16))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    crate::design::brand(ui, "Aperture", "RECORD · EDIT · CREATE", ACCENT);
                    ui.add_space(24.);
                    for (page, title) in [
                        (Page::Studio, "Studio"),
                        (Page::Record, "Record"),
                        (Page::Downloads, "Downloads"),
                        (Page::Settings, "Settings"),
                    ] {
                        if crate::design::tab(ui, title, self.page == page, ACCENT).clicked() {
                            self.page = page;
                        }
                    }
                });
            });
        if self.page == Page::Studio {
            egui::SidePanel::right("inspector")
                .default_width(260.)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
                });
        }
        egui::TopBottomPanel::bottom("jobs").show(ctx, |ui| {
            if let Some(job) = &self.job {
                ui.horizontal(|ui| {
                    ui.label(&job.kind);
                    ui.add(
                        egui::ProgressBar::new(self.job_progress)
                            .desired_width(250.)
                            .text(&self.job_message),
                    );
                    if ui.button("Stop job").clicked() {
                        job.stop();
                    }
                });
            } else {
                ui.label(
                    RichText::new("Native Rust UI · background media workers · local files")
                        .small()
                        .color(MUTED),
                );
            }
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(20)).show(ctx,|ui|{crate::design::atmosphere(ui,ACCENT);crate::design::reveal(ui,std::mem::discriminant(&self.page));egui::ScrollArea::vertical().show(ui,|ui|{if let Some(error)=self.error.clone(){egui::Frame::new().fill(SURFACE).corner_radius(8).inner_margin(12).show(ui,|ui|{ui.label(error);if ui.button("Dismiss").clicked(){self.error=None;}});ui.add_space(12.);}match self.page{Page::Studio=>self.studio(ui),Page::Record=>self.record(ui),Page::Downloads=>self.downloads(ui),Page::Settings=>{Self::heading(ui,"Your studio tools","Install FFmpeg and yt-dlp on Windows, then choose their executable paths if they are not on PATH.");let mut c=false;ui.label("ffmpeg.exe");c|=ui.text_edit_singleline(&mut self.prefs.ffmpeg).changed();ui.label("ffprobe.exe");c|=ui.text_edit_singleline(&mut self.prefs.ffprobe).changed();ui.label("yt-dlp.exe");c|=ui.text_edit_singleline(&mut self.prefs.downloader).changed();let mut out=self.prefs.output.display().to_string();ui.label("Output folder");if ui.text_edit_singleline(&mut out).changed(){self.prefs.output=PathBuf::from(out);c=true;}
if ui.button("Apply tool settings").clicked(){self.frame_worker=FrameWorker::new(self.prefs.ffmpeg.clone());self.persist();}self.queue_dirty|=c;ui.label("No shell command interpolation. No cloud uploads. Website authentication, DRM, and private-video access are not bypassed.");ui.label("This first Windows version has silent source preview and export-time compositing. Camera overlays, transcription, denoise and full Mac editing parity are not implemented.");}}});});
        ctx.request_repaint_after(if self.playing || self.countdown.is_some() {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(150)
        });
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(job) = &self.job {
            job.stop();
        }
        self.persist();
    }
}
