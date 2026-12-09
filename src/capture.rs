//! Recording never runs on the UI thread. Every pause finalizes a recoverable segment.
#[cfg_attr(not(windows), allow(unused_imports))]
use crate::{model::Preferences, platform::command};
#[cfg_attr(not(windows), allow(unused_imports))]
use std::{
    io::Write,
    path::PathBuf,
    process::{Child, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
pub struct Recorder {
    child: Child,
    stop: Arc<AtomicBool>,
    audio: Vec<thread::JoinHandle<Result<(), String>>>,
    pub video: PathBuf,
    pub sound: Vec<PathBuf>,
    pub started: Instant,
    log: Option<thread::JoinHandle<String>>,
}
#[cfg(windows)]
fn audio(
    path: PathBuf,
    loopback: bool,
    stop: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    use std::collections::VecDeque;
    use wasapi::*;
    let result = (|| -> Result<(), String> {
        initialize_mta().ok().map_err(|e| e.to_string())?;
        let enumerator = DeviceEnumerator::new().map_err(|e| e.to_string())?;
        let device = enumerator
            .get_default_device(if loopback {
                Direction::Render
            } else {
                Direction::Capture
            })
            .map_err(|e| e.to_string())?;
        let mut client = device.get_iaudioclient().map_err(|e| e.to_string())?;
        let format = WaveFormat::new(32, 32, SampleType::Float, 48000, 2, None);
        let (_, minimum) = client.get_device_period().map_err(|e| e.to_string())?;
        client
            .initialize_client(
                &format,
                Direction::Capture,
                StreamMode::EventsShared {
                    autoconvert: true,
                    buffer_duration_hns: minimum,
                },
                None,
            )
            .map_err(|e| e.to_string())?;
        let event = client.set_get_eventhandle().map_err(|e| e.to_string())?;
        let capture = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
        let mut writer = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .map_err(|e| e.to_string())?;
        let mut queue = VecDeque::with_capacity(384000);
        client.start_stream().map_err(|e| e.to_string())?;
        let started = Instant::now();
        let _ = ready.send(Ok(()));
        let mut written = 0u64;
        while !stop.load(Ordering::Relaxed) {
            let _ = event.wait_for_event(100);
            capture
                .read_from_device_to_deque(&mut queue)
                .map_err(|e| e.to_string())?;
            if queue.len() > 4 * 48000 * 2 * 10 {
                return Err("Audio capture buffer overrun".into());
            }
            while queue.len() >= 4 {
                let mut bytes = [0; 4];
                for b in &mut bytes {
                    *b = queue.pop_front().unwrap_or(0);
                }
                writer
                    .write_sample(f32::from_le_bytes(bytes).clamp(-1., 1.))
                    .map_err(|e| e.to_string())?;
                written += 1;
            }
        }
        client.stop_stream().map_err(|e| e.to_string())?;
        let target = (started.elapsed().as_secs_f64() * 48000. * 2.) as u64;
        for _ in written..target {
            writer.write_sample(0f32).map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = &result {
        let _ = ready.send(Err(e.clone()));
    }
    result
}
impl Recorder {
    pub fn start(
        p: &Preferences,
        folder: PathBuf,
        index: usize,
        system: bool,
        mic: bool,
        fps: u32,
    ) -> Result<Self, String> {
        #[cfg(not(windows))]
        {
            let _ = (p, folder, index, system, mic, fps);
            Err("Screen and audio recording require Windows".into())
        }
        #[cfg(windows)]
        {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let video = folder.join(format!("segment-{index:04}.mkv"));
            let stop = Arc::new(AtomicBool::new(false));
            let mut audio_threads: Vec<thread::JoinHandle<Result<(), String>>> = vec![];
            let mut sounds = vec![];
            for (loopback, enabled) in [(true, system), (false, mic)] {
                if enabled {
                    let path = folder.join(format!(
                        "segment-{index:04}-{}.wav",
                        if loopback { "system" } else { "mic" }
                    ));
                    let flag = stop.clone();
                    let dest = path.clone();
                    let (tx, rx) = std::sync::mpsc::channel();
                    let handle = thread::spawn(move || audio(dest, loopback, flag, tx));
                    match rx.recv_timeout(Duration::from_secs(8)) {
                        Ok(Ok(())) => {}
                        other => {
                            stop.store(true, Ordering::Relaxed);
                            for thread in audio_threads {
                                let _: Result<(), String> = thread
                                    .join()
                                    .unwrap_or_else(|_| Err("Audio thread failed".into()));
                            }
                            let _ = handle.join();
                            return Err(format!("Audio capture did not start: {other:?}"));
                        }
                    }
                    audio_threads.push(handle);
                    sounds.push(path);
                }
            }
            let child=command(&p.ffmpeg).args(["-hide_banner","-n","-f","gdigrab","-framerate",&fps.to_string(),"-draw_mouse","1","-i","desktop","-vf","scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2","-c:v","libx264","-preset","ultrafast","-crf","23","-pix_fmt","yuv420p"]).arg(&video).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(e) => {
                    stop.store(true, Ordering::Relaxed);
                    for h in audio_threads {
                        let _ = h.join();
                    }
                    return Err(format!("Recording could not start: {e}"));
                }
            };
            let stderr = child.stderr.take().ok_or("Missing capture log")?;
            let log = thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                let mut lines = std::collections::VecDeque::new();
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    lines.push_back(line);
                    if lines.len() > 40 {
                        lines.pop_front();
                    }
                }
                lines.into_iter().collect::<Vec<_>>().join("\n")
            });
            Ok(Self {
                child,
                stop,
                audio: audio_threads,
                video,
                sound: sounds,
                started: Instant::now(),
                log: Some(log),
            })
        }
    }
    pub fn finish(mut self) -> Result<(PathBuf, Vec<PathBuf>), String> {
        if let Some(stdin) = &mut self.child.stdin {
            let _ = stdin.write_all(b"q\n");
        }
        let deadline = Instant::now() + Duration::from_secs(12);
        let status = loop {
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                break self.child.wait().map_err(|e| e.to_string())?;
            }
            thread::sleep(Duration::from_millis(30));
        };
        self.stop.store(true, Ordering::Relaxed);
        for h in self.audio.drain(..) {
            h.join().map_err(|_| "Audio worker failed")??;
        }
        let log = self
            .log
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if !status.success() {
            return Err(format!(
                "Capture stopped with an error; recoverable files remain in {}\n{log}",
                self.video
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .display()
            ));
        }
        Ok((self.video.clone(), self.sound.clone()))
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if self.child.try_wait().ok().flatten().is_none() {
            if let Some(stdin) = &mut self.child.stdin {
                let _ = stdin.write_all(b"q\n");
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
pub fn finalize_args(
    video: &std::path::Path,
    sounds: &[PathBuf],
    out: &std::path::Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-n".into(),
        "-i".into(),
        video.to_string_lossy().into_owned(),
    ];
    for sound in sounds {
        args.extend(["-i".into(), sound.to_string_lossy().into_owned()]);
    }
    if sounds.len() > 1 {
        args.extend([
            "-filter_complex".into(),
            "[1:a][2:a]amix=inputs=2:normalize=0,alimiter=limit=0.95[a]".into(),
            "-map".into(),
            "0:v".into(),
            "-map".into(),
            "[a]".into(),
        ]);
    } else if sounds.len() == 1 {
        args.extend(["-map".into(), "0:v".into(), "-map".into(), "1:a".into()]);
    }
    args.extend([
        "-c:v".into(),
        "copy".into(),
        "-c:a".into(),
        "aac".into(),
        "-shortest".into(),
        out.to_string_lossy().into_owned(),
    ]);
    args
}
