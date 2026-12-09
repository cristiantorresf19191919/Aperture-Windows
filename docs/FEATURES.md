# Windows feature status

Implemented in this preview: native Rust UI; desktop capture; WASAPI loopback and
microphone recording; pause/resume as recoverable segments; auto-minimize after
countdown; import/drop; relative-path projects; multi-layer clips; split, trim,
move; precise speed and reset; volume/mute; picture adjustments; monochrome;
full-frame blur; scale/position; fades; portrait export; cancelable background
export; multi-link yt-dlp queue; trim before download; progress and persisted state.

Not yet implemented: window/region-specific capture; camera picture-in-picture;
live processed sequence playback with audio; region privacy masks; crop and rotate
controls; reverse; FFT noise reduction; captions/transcription; transitions beyond
basic fades; recording presets; native timeline undo/redo; export hardware-encoder
selection; direct in-app remote video preview before download. Trim times are
entered explicitly. Frame previews do not show export effects.

The Rust app orchestrates mature native FFmpeg codecs and Windows capture APIs.
It does not promise a measured speedup over the Mac implementation. Benchmarks
and Windows hardware validation remain separate work. Do not describe this
preview as full feature parity or production-ready.
