use crate::{
    model::{Asset, Clip, Project},
    platform::command,
};
use std::path::Path;
pub fn probe(ffprobe: &str, path: &Path) -> Result<Asset, String> {
    if !path.is_file() {
        return Err("Media file not found".into());
    }
    let output = command(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration:stream=codec_type,width,height,duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("FFprobe unavailable: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(1500)
            .collect());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let mut asset = Asset {
        path: path.to_owned(),
        duration: json["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.),
        ..Default::default()
    };
    if let Some(streams) = json["streams"].as_array() {
        for stream in streams {
            match stream["codec_type"].as_str() {
                Some("video") => {
                    asset.video = true;
                    asset.width = stream["width"].as_u64().unwrap_or(0) as u32;
                    asset.height = stream["height"].as_u64().unwrap_or(0) as u32;
                }
                Some("audio") => asset.audio = true,
                _ => {}
            }
        }
    }
    asset.still = path.extension().is_some_and(|e| {
        ["png", "jpg", "jpeg", "webp", "bmp"].contains(&e.to_string_lossy().to_lowercase().as_str())
    });
    if asset.still {
        asset.duration = 5.;
    }
    if !asset.video && !asset.audio {
        return Err("No playable stream found".into());
    }
    if !asset.duration.is_finite() || asset.duration <= 0. {
        return Err("Source has no finite duration; live streams are not timeline assets".into());
    }
    Ok(asset)
}
pub fn atempo(mut speed: f64) -> String {
    let mut values = vec![];
    while speed > 2. {
        values.push("atempo=2".to_owned());
        speed /= 2.;
    }
    while speed < 0.5 {
        values.push("atempo=0.5".to_owned());
        speed /= 0.5;
    }
    values.push(format!("atempo={speed:.6}"));
    values.join(",")
}
pub fn clip_video(c: &Clip, width: u32, height: u32, fps: u32) -> String {
    let e = &c.effects;
    let d = c.duration();
    let scale = e.scale.clamp(0.1, 4.);
    let w = ((width as f64 * scale).round() as u32 / 2 * 2).max(2);
    let h = ((height as f64 * scale).round() as u32 / 2 * 2).max(2);
    let mut chain = format!(
        "trim=start={:.6}:end={:.6},setpts=(PTS-STARTPTS)/{:.6},fps={},scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,eq=brightness={:.4}:contrast={:.4}:saturation={:.4}",
        c.source_in,
        c.source_out,
        c.speed,
        fps,
        w,
        h,
        w,
        h,
        e.brightness.clamp(-1., 1.),
        e.contrast.clamp(0., 3.),
        if e.grayscale {
            0.
        } else {
            e.saturation.clamp(0., 3.)
        }
    );
    if e.blur > 0. {
        chain += &format!(",boxblur={:.0}:1", e.blur.clamp(1., 20.));
    }
    if e.fade_in > 0. {
        chain += &format!(",fade=t=in:st=0:d={:.4}", e.fade_in.min(d));
    }
    if e.fade_out > 0. {
        chain += &format!(
            ",fade=t=out:st={:.4}:d={:.4}",
            (d - e.fade_out).max(0.),
            e.fade_out.min(d)
        );
    }
    chain += &format!(",format=rgba,setpts=PTS+{:.6}/TB", c.start);
    chain
}
pub fn export_args(project: &Project, output: &Path) -> Result<Vec<String>, String> {
    project.validate()?;
    if output.exists() {
        return Err("Export already exists; choose a new filename".into());
    }
    let d = project.duration();
    let mut args = vec!["-hide_banner".into(), "-n".into()];
    for c in &project.clips {
        if c.asset.still {
            args.extend([
                "-loop".into(),
                "1".into(),
                "-t".into(),
                format!("{:.6}", c.source_out),
            ]);
        }
        args.extend(["-i".into(), c.asset.path.to_string_lossy().into_owned()]);
    }
    let mut graph = vec![format!(
        "color=c=black:s={}x{}:r={}:d={d:.6},format=rgba[base]",
        project.width, project.height, project.fps
    )];
    let mut previous = "base".to_owned();
    let mut videos: Vec<_> = project
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.asset.video || c.asset.still)
        .collect();
    videos.sort_by_key(|(_, c)| c.track);
    for (i, c) in videos {
        graph.push(format!(
            "[{i}:v]{}[v{i}]",
            clip_video(c, project.width, project.height, project.fps)
        ));
        let name = format!("mix{i}");
        graph.push(format!("[{previous}][v{i}]overlay=x=(W-w)/2+{}:y=(H-h)/2+{}:enable='between(t,{:.6},{:.6})':eof_action=pass:repeatlast=0[{name}]",c.effects.x,c.effects.y,c.start,c.end()));
        previous = name;
    }
    let mut audio = vec![];
    for (i, c) in project
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.asset.audio && !c.muted)
    {
        let name = format!("a{i}");
        graph.push(format!("[{i}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,{},volume={:.4},adelay={:.0}|{:.0}[{name}]",c.source_in,c.source_out,atempo(c.speed),c.volume,c.start*1000.,c.start*1000.));
        audio.push(name);
    }
    if !audio.is_empty() {
        graph.push(format!(
            "{}amix=inputs={}:normalize=0,alimiter=limit=0.95[aout]",
            audio.iter().map(|s| format!("[{s}]")).collect::<String>(),
            audio.len()
        ));
    }
    graph.push(format!("[{previous}]format=yuv420p[vout]"));
    args.extend([
        "-filter_complex".into(),
        graph.join(";"),
        "-map".into(),
        "[vout]".into(),
    ]);
    if !audio.is_empty() {
        args.extend(["-map".into(), "[aout]".into()]);
    }
    args.extend([
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        "20".into(),
        "-c:a".into(),
        "aac".into(),
        "-t".into(),
        format!("{d:.6}"),
        "-movflags".into(),
        "+faststart".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
        output.to_string_lossy().into_owned(),
    ]);
    Ok(args)
}
pub fn frame(ffmpeg: &str, asset: &Asset, time: f64) -> Result<image::RgbaImage, String> {
    let output = command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{:.4}", time.max(0.)),
            "-i",
        ])
        .arg(&asset.path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=960:-2",
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "pipe:1",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Preview frame unavailable".into());
    }
    if output.stdout.len() > 16 * 1024 * 1024 {
        return Err("Frame exceeds preview limit".into());
    }
    image::load_from_memory(&output.stdout)
        .map(|i| i.into_rgba8())
        .map_err(|e| e.to_string())
}
