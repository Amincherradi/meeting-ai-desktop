# Meeting AI (desktop)

Tauri (Rust) app: pick a meeting video/audio, it converts to audio with ffmpeg, transcribes with Gemini
(Moroccan Darija / French / English / mixed) and writes a summary and action items.

## Build
1. Put a Windows ffmpeg build at `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe`.
2. `npm install`
3. `TAURI_SIGNING_PRIVATE_KEY=<path to private key> npx tauri build`

The updater checks the latest GitHub release for `latest.json`. Releases must be signed with the private key
matching the `pubkey` in `src-tauri/tauri.conf.json`. Never commit the private key.

## License
MIT (see `LICENSE`). Bundled FFmpeg is GPLv3, see `THIRD_PARTY_LICENSES.md`.
