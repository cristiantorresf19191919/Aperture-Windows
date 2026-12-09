use crate::{
    model::{Asset, Download, Preferences},
    platform::command,
};
use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
#[derive(Clone, Debug)]
pub enum Event {
    Progress(f32, String),
    Done(Result<String, String>),
}
pub struct Job {
    pub rx: mpsc::Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
    pub kind: String,
    pub download: Option<u64>,
}
impl Job {
    pub fn start(
        program: String,
        args: Vec<String>,
        duration: f64,
        kind: &str,
        download: Option<u64>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let mut child = command(&program)
                    .args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("Could not run {program}: {e}"))?;
                let err = child.stderr.take().ok_or("No stderr")?;
                let errors = thread::spawn(move || {
                    let mut tail = String::new();
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        tail.push_str(&line);
                        tail.push('\n');
                        if tail.len() > 8192 {
                            let cut = tail
                                .char_indices()
                                .rev()
                                .nth(4096)
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            tail = tail[cut..].to_owned();
                        }
                    }
                    tail
                });
                let out = child.stdout.take().ok_or("No stdout")?;
                let progress = tx.clone();
                let reader = thread::spawn(move || {
                    let mut path = String::new();
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if let Some(value) = line.strip_prefix("out_time_us=") {
                            let f = value.parse::<f64>().unwrap_or(0.)
                                / 1_000_000.
                                / duration.max(0.01);
                            let _ = progress
                                .send(Event::Progress(f.clamp(0., 1.) as f32, "Rendering".into()));
                        } else if let Some(value) = line.strip_prefix("PROGRESS:") {
                            let p = value
                                .trim()
                                .trim_end_matches('%')
                                .parse::<f32>()
                                .unwrap_or(0.)
                                / 100.;
                            let _ = progress.send(Event::Progress(p, "Downloading".into()));
                        } else if !line.trim().is_empty() {
                            path = line;
                        }
                    }
                    path
                });
                let status = loop {
                    if stop.load(Ordering::Relaxed) {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        let _ = errors.join();
                        return Err(
                            "Stopped — partial download files are retained for resume".into()
                        );
                    }
                    if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                        break status;
                    }
                    thread::sleep(Duration::from_millis(100));
                };
                let path = reader.join().unwrap_or_default();
                let errors = errors.join().unwrap_or_default();
                if status.success() {
                    Ok(path)
                } else {
                    Err(errors)
                }
            })();
            let _ = tx.send(Event::Done(result));
        });
        Self {
            rx,
            cancel,
            kind: kind.into(),
            download,
        }
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
pub fn download_args(p: &Preferences, d: &Download) -> Result<Vec<String>, String> {
    d.validate()?;
    let mut args = vec![
        "--progress".into(),
        "--no-playlist".into(),
        "--newline".into(),
        "--continue".into(),
        "--progress-template".into(),
        "download:PROGRESS:%(progress._percent_str)s".into(),
        "--print".into(),
        "after_move:filepath".into(),
        "--no-simulate".into(),
        "--merge-output-format".into(),
        "mp4".into(),
        "--ffmpeg-location".into(),
        p.ffmpeg.clone(),
        "-P".into(),
        p.output.to_string_lossy().into_owned(),
        "-o".into(),
        format!("{}-%(title).100B.%(ext)s", d.id),
    ];
    if d.start > 0. || d.end.is_some() {
        args.extend([
            "--download-sections".into(),
            format!(
                "*{}-{}",
                d.start,
                d.end.map(|v| v.to_string()).unwrap_or("inf".into())
            ),
            "--force-keyframes-at-cuts".into(),
        ]);
    }
    args.extend(["--".into(), d.url.clone()]);
    Ok(args)
}
pub struct FrameWorker {
    tx: mpsc::SyncSender<(Asset, f64, u64)>,
    pub rx: mpsc::Receiver<(u64, Result<image::RgbaImage, String>)>,
}
impl FrameWorker {
    pub fn new(ffmpeg: String) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(Asset, f64, u64)>(1);
        let (out, result) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(mut request) = rx.recv() {
                for newer in rx.try_iter() {
                    request = newer;
                }
                let result = crate::media::frame(&ffmpeg, &request.0, request.1);
                if out.send((request.2, result)).is_err() {
                    break;
                }
            }
        });
        Self { tx, rx: result }
    }
    pub fn request(&self, asset: Asset, time: f64, generation: u64) -> bool {
        self.tx.try_send((asset, time, generation)).is_ok()
    }
}
pub fn available(program: &str) -> bool {
    command(program)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
pub fn import_async(ffprobe: String, paths: Vec<PathBuf>) -> mpsc::Receiver<Result<Asset, String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for path in paths {
            let _ = tx.send(crate::media::probe(&ffprobe, &path));
        }
    });
    rx
}
pub fn read_small(path: &std::path::Path, max: u64) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > max {
        return Err("File exceeds size limit".into());
    }
    Ok(data)
}
