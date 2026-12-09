use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Effects {
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub grayscale: bool,
    pub blur: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
}
impl Default for Effects {
    fn default() -> Self {
        Self {
            brightness: 0.,
            contrast: 1.,
            saturation: 1.,
            grayscale: false,
            blur: 0.,
            fade_in: 0.,
            fade_out: 0.,
            scale: 1.,
            x: 0,
            y: 0,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Asset {
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub video: bool,
    pub audio: bool,
    pub still: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub id: u64,
    pub asset: Asset,
    pub start: f64,
    pub source_in: f64,
    pub source_out: f64,
    pub speed: f64,
    pub volume: f64,
    pub track: u32,
    pub effects: Effects,
    pub muted: bool,
}
impl Default for Clip {
    fn default() -> Self {
        Self {
            id: 0,
            asset: Asset::default(),
            start: 0.,
            source_in: 0.,
            source_out: 1.,
            speed: 1.,
            volume: 1.,
            track: 0,
            effects: Effects::default(),
            muted: false,
        }
    }
}
impl Clip {
    pub fn duration(&self) -> f64 {
        (self.source_out - self.source_in).max(0.) / self.speed.clamp(0.25, 4.)
    }
    pub fn end(&self) -> f64 {
        self.start + self.duration()
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.asset.path.is_file() {
            return Err(format!(
                "Relink missing media: {}",
                self.asset.path.display()
            ));
        }
        if [
            self.start,
            self.source_in,
            self.source_out,
            self.speed,
            self.volume,
            self.effects.brightness,
            self.effects.contrast,
            self.effects.saturation,
            self.effects.blur,
            self.effects.fade_in,
            self.effects.fade_out,
            self.effects.scale,
        ]
        .iter()
        .any(|v| !v.is_finite())
        {
            return Err("Clip contains invalid numeric values".into());
        }
        if self.start < 0.
            || self.source_in < 0.
            || self.source_out <= self.source_in
            || !(0.25..=4.).contains(&self.speed)
            || !(0.0..=5.).contains(&self.volume)
        {
            return Err("Invalid clip range, speed or volume".into());
        }
        if !self.asset.still && self.source_out > self.asset.duration + 0.05 {
            return Err("Clip ends after source media".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub schema: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub clips: Vec<Clip>,
}
impl Default for Project {
    fn default() -> Self {
        Self {
            schema: 1,
            name: "Untitled project".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            clips: vec![],
        }
    }
}
impl Project {
    pub fn duration(&self) -> f64 {
        self.clips.iter().map(Clip::end).fold(0., f64::max)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != 1 {
            return Err("Unsupported project version".into());
        }
        if !(64..=7680).contains(&self.width)
            || !(64..=4320).contains(&self.height)
            || !self.width.is_multiple_of(2)
            || !self.height.is_multiple_of(2)
            || !(1..=120).contains(&self.fps)
        {
            return Err("Choose even canvas dimensions from 64px to 8K and 1–120 fps".into());
        }
        if self.clips.is_empty() || self.duration() > 86400. {
            return Err("Project must contain clips and be shorter than 24 hours".into());
        }
        for c in &self.clips {
            c.validate()?;
        }
        Ok(())
    }
    pub fn add(&mut self, asset: Asset) {
        let start = if asset.video || asset.still {
            self.clips
                .iter()
                .filter(|c| c.asset.video || c.asset.still)
                .map(Clip::end)
                .fold(0., f64::max)
        } else {
            0.
        };
        let duration = if asset.still { 5. } else { asset.duration };
        self.clips.push(Clip {
            id: next_id(),
            asset,
            start,
            source_out: duration,
            ..Default::default()
        });
    }
    pub fn split(&mut self, id: u64, time: f64) -> bool {
        let Some(index) = self.clips.iter().position(|c| c.id == id) else {
            return false;
        };
        let c = &self.clips[index];
        if time <= c.start + 0.02 || time >= c.end() - 0.02 {
            return false;
        }
        let source = c.source_in + (time - c.start) * c.speed;
        let mut right = c.clone();
        right.id = next_id();
        right.start = time;
        right.source_in = source;
        self.clips[index].source_out = source;
        self.clips.insert(index + 1, right);
        true
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut portable = self.clone();
        if let Some(parent) = path.parent() {
            for c in &mut portable.clips {
                if let Ok(relative) = c.asset.path.strip_prefix(parent) {
                    c.asset.path = relative.to_owned();
                }
            }
        }
        write_json(path, &portable)
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() > 16 * 1024 * 1024 {
            return Err("Project is too large".into());
        }
        let mut p: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if p.schema != 1 {
            return Err("Project needs a newer Aperture".into());
        }
        for c in &mut p.clips {
            if c.asset.path.is_relative() {
                c.asset.path = path.parent().unwrap_or(Path::new(".")).join(&c.asset.path);
            }
        }
        Ok(p)
    }
}
pub fn next_id() -> u64 {
    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default() as u64
}
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let temp = path.with_extension("tmp");
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    if path.exists() {
        std::fs::copy(path, path.with_extension("backup.json")).map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    {
        crate::platform::replace_file(&temp, path)?;
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(temp, path).map_err(|e| e.to_string())?;
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum DownloadState {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Download {
    pub id: u64,
    pub url: String,
    pub start: f64,
    pub end: Option<f64>,
    pub state: DownloadState,
    pub progress: f32,
    pub message: String,
}
impl Download {
    pub fn new(url: &str) -> Result<Self, String> {
        let parsed = url::Url::parse(url).map_err(|_| "Invalid video URL")?;
        if !["http", "https"].contains(&parsed.scheme())
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err("Use a public HTTP(S) video URL without embedded credentials".into());
        }
        Ok(Self {
            id: next_id(),
            url: parsed.to_string(),
            start: 0.,
            end: None,
            state: DownloadState::Queued,
            progress: 0.,
            message: String::new(),
        })
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.start.is_finite()
            || self.start < 0.
            || self.end.is_some_and(|e| !e.is_finite() || e <= self.start)
        {
            return Err("Trim end must follow the start".into());
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub ffmpeg: String,
    pub ffprobe: String,
    pub downloader: String,
    pub output: PathBuf,
    pub queue: Vec<Download>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            downloader: "yt-dlp".into(),
            output: directories::UserDirs::new()
                .and_then(|d| d.video_dir().map(Path::to_owned))
                .unwrap_or_else(|| PathBuf::from("."))
                .join("Aperture"),
            queue: vec![],
        }
    }
}
pub fn config_dir() -> PathBuf {
    directories::ProjectDirs::from("com", "CristianScript", "ApertureWindows")
        .map(|d| d.config_dir().to_owned())
        .unwrap_or_else(|| PathBuf::from("aperture-settings"))
}
