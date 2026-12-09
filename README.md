# Aperture for Windows · Rust studio preview

Native Rust desktop recording and editing studio: dark egui interface, persistent
video-download queue, independent preview/capture/export workers, a layered
timeline, exact speed controls, project persistence and FFmpeg compositing.

This is an initial Windows implementation, **not complete Mac feature parity**.
See [feature status](docs/FEATURES.md). You will test real Windows capture hardware;
automated checks verify compilation, pure models and command construction.

## Install on Windows

Download the ZIP from **Releases**, unzip it, then install FFmpeg (including
`ffprobe`) and yt-dlp from their official projects or a trusted package manager.
For example, in an administrative PowerShell with Chocolatey installed:

```powershell
choco install ffmpeg yt-dlp -y
```

Open `Aperture.exe`. Set executable paths in Settings if tools are not on PATH.
YouTube may also require a JavaScript runtime such as Deno, as documented by
yt-dlp. Tools are external and retain their own licenses; they are not bundled.
This preview is not code-signed. Windows x64 and an OpenGL-capable display driver
are required. Microphone access must be permitted in Windows privacy settings.

## Build

Install Rust stable and Visual Studio Build Tools with Desktop development with
C++ and the Windows SDK:

```powershell
git clone https://github.com/cristiantorresf19191919/Aperture-Windows.git
cd Aperture-Windows
cargo test --locked
cargo run --release --locked
powershell -File scripts/package.ps1
```

## Main workflows

- **Record:** desktop video via FFmpeg's native Windows GDI capture; WASAPI system
  sound and optional default microphone. Three-second countdown minimizes the
  app. Return to Record to pause, resume or finish. Pausing finalizes an MKV/WAV
  segment and muxes it into MP4; resuming minimizes again after the countdown.
  Segments are added to the timeline. Keep the session folder for recovery.
- **Studio:** import/drop local video, audio and stills; move clips, split at the
  playhead, set trim ranges, layers, 0.25–4× speed in 0.01× steps, volume and picture
  effects. Reset removes effects and restores 1× speed. Save a project JSON and
  retain its source media. Relative paths are used when possible; relink after moves.
- **Export:** black canvas + ordered video layers + mixed audio, consistent speed
  and timestamps, scale/position, basic color, monochrome, full-frame blur and
  video fades. MP4/H.264/AAC; portrait and landscape canvases. Original media is
  never overwritten. Exports use a fresh filename.
- **Downloads:** paste multiple HTTP(S) links, set per-video start/end times before
  downloading, and pause/resume/cancel. Queue state and trims survive reopening.
  yt-dlp's `.part` files are retained for resume; exact resumability depends on the
  site, server and protocol. Completed files import into the timeline.

**Preview is currently silent source-frame playback**, not real-time compositing
of effects/mixed tracks. Final compositing happens during export. Rapid scrubbing
uses a bounded asynchronous frame worker and keeps the previous picture visible.
Do not confuse source preview with final export validation.

Do not close the app mid-recording; finish first to finalize the segment. The
partial MKV/WAV files are deliberately retained if a job fails or is interrupted.
When resuming a session, audio clocks and permissions should be checked on your
Windows setup; this preview has not been physically validated on your devices.

## Safety, privacy and performance

No telemetry or cloud uploads. Paths and URLs are passed as process arguments,
never through a shell. Media is decoded by FFmpeg; Rust does not magically make
external codec libraries memory-safe. Preview is bounded to 960px and runs off
the UI thread; only one long export/download job is started at a time. Downloads
obey the site's access controls; no DRM/private-content bypass is implemented.

Settings and queue data are local to the current user. GitHub syncs source, not
media or sessions. Projects can contain private local paths: review before sharing.
Use `git pull --ff-only` and rebuild for source updates.

## License

Original code: all rights reserved. Dependencies and external tools retain their
own licenses. Public source availability is not an open-source license grant.

## Windows glass refresh

App-selected dark/light themes now remain consistent when Windows uses another
appearance. Glass capsules have short hover, press and selection transitions;
reduced-motion preferences disable them. Filled slider tracks and readable value
controls improve precision. Original app icons are embedded in the executable
and window, with `app.ico` included for shortcuts. No idle decorative animation.

### Interface polish

Layered canvas lighting, illuminated native brand marks, animated tab indicators and finite content reveals share the app family design. Windows reduced-motion preference is respected; content reveals stop repainting after 320 ms.
