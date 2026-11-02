# REK Video Clipper

A Premiere-style video editor for clipping: download a YouTube video (the original MP4, best quality) into a
self-contained project folder, read its captions as a transcript, find the part you want by dragging across the
transcript or by asking the local AI, edit it on the timeline, add titles, and export.

It is built on **FilmCraft** (MIT / Apache-2.0, pure-Rust egui editor). The FilmCraft README is kept in
`docs/FilmCraft-README.md`; its licences are `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE`.

## What is where

| Folder | What it is |
| --- | --- |
| `apps/filmcraft` | the program (window title "REK Video Clipper") |
| `crates/` | the editor. REK's own parts: `rek-clipper` (YouTube, captions, subtitles, local AI), `engine/src/rek.rs` (the `rek.*` commands), `ui-egui/src/panels/rek*.rs` and `titler.rs` (project dialogs, the Transcript tab and its target bar (`transcript_scope.rs`: a clip, several clips or the sequence), AI Transcript Scanner, CC button, Legacy Title Designer) |
| `Installer/` | everything the installer needs. `payload/tools` (ffmpeg, yt-dlp, llama-server), `LLM/` (the Gemma model, **not** bundled: the installer copies a `.gguf` found beside Setup.exe or in `LLM\` to `%APPDATA%\REK App Shared\LLM`) |
| `tools/` | dev helpers: `agent-run.ps1` (build + run a test copy on control port 9877 without closing your open app), `fc-run.ps1` (rebuild and relaunch the main dev copy), `fcctl.mjs` (drive the app from the command line), `capped.ps1` (run builds capped to 8 cores) |
| `_Archive - Tauri prototype (Oct 2026)` | the first version (Tauri + React). Reference only; safe to delete once nothing is needed from it |

## Build and run (dev)

```
powershell -NoProfile -ExecutionPolicy Bypass -File tools\capped.ps1 cargo build --release -p filmcraft
```

then `Launch Dev.bat` (starts the newest of `target\release` and `target-agent\release`).
The program finds ffmpeg / yt-dlp / llama-server in `Installer\payload\tools` when run from the build folders.

## Project folders

`New REK project...` makes `<name>\Project Files`, `Master Videos` (downloads, never modified) and
`Finished Videos` (default export folder). The folder can be moved to another drive: the project finds its media again.

## Notes

- The installer scripts in `Installer\` (`REK_Video_Clipper.iss`, `build_installer.ps1`) and the payload
  `REK Video Clipper.exe` still belong to the Tauri prototype and need updating for this program before the next installer build.
- Shared REK folder: `%APPDATA%\REK App Shared\LLM` (Roaming).

## AI models and graphics card
AI Transcript Scanner ▸ **Models and graphics card** chooses where the AI runs (Automatic, one of the detected graphics cards, or the CPU; saved in `%APPDATA%\REK Video Clipper\ai-settings.json`) and downloads models into `%APPDATA%\REK App Shared\LLM` from a recommended list or a Hugging Face search/link. Downloads resume and are checked against Hugging Face's SHA-256. Code: `rek-clipper` `gpu.rs` and `models.rs`, UI in `ui-egui/src/panels/rek_models.rs`.
The same page also picks the graphics card for **video editing and rendering** (window, Program monitor effects, GPU export); it is saved in `video-gpu.json` and used the next time the app starts (`filmcraft_gpu::adapter::set_preferred`, read in `apps/filmcraft/src/main.rs`).

## Branding
`REK Video Clipper Main Graphic.png` is the master picture. `assets/rek-brand/` holds what is made from it: `REK_Video_Clipper.ico` (the .exe icon, via `apps/filmcraft/build.rs`), `rek-video-clipper-256.png` (window/taskbar icon and the Home screen logo) and `rek-video-clipper-64.png` (the Home button in the header). Regenerate them from the master picture if it changes.
