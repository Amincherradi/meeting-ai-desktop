# Third-party software

Meeting AI is MIT licensed (see LICENSE). It bundles or uses:

## FFmpeg (bundled executable, `ffmpeg.exe`)
Used only to convert recordings to audio. It is run as a separate program, not linked into the app.
The bundled build is "ffmpeg 6.1.1 essentials build" by gyan.dev, configured with `--enable-gpl --enable-version3`,
so it is licensed under the **GNU GPL v3**. Source code and build information:
- https://ffmpeg.org/download.html
- https://www.gyan.dev/ffmpeg/builds/
License text: https://www.gnu.org/licenses/gpl-3.0.html

## Tauri (MIT or Apache-2.0) and its plugins
https://github.com/tauri-apps/tauri

## Rust crates (reqwest, tokio, serde, futures-util and others)
Mostly MIT or Apache-2.0. Full list: `cargo license` in `src-tauri`.

## Google Gemini API
Audio is sent to Google's Gemini API for transcription and summarisation. Use is subject to Google's terms:
https://ai.google.dev/gemini-api/terms
