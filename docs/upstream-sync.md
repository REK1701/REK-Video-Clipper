# Syncing with upstream FilmCraft

REK Video Clipper is a fork of [FilmCraft](https://github.com/storytold/filmcraft). Upstream drops arrive as folders
(`Filmcraft-Main <date>`). The way to take one:

1. Put the drop on a branch of its own on top of the last upstream commit already merged
   (`upstream-0.13` is FilmCraft 0.13.0, 2026-10-27, on top of the stock 0.12.0 baseline `1ae6ba9`).
2. Merge that branch into a working branch and fix the conflicts. A conflict is almost always one of three things:
   upstream moved code into new files (take upstream's layout, then replay our edits onto the new files),
   a deprecated egui call upstream converted (`Id::new` became `Id::unique`), or our REK wording and look.
3. Build every crate with its tests, run the UI integration binary several times (some failures only show under the
   parallel runner), then fast-forward `main`.

## What differs from stock FilmCraft after the 0.13.0 sync

- **Docking and pop-out windows** are upstream's: the shared `craft-ui` dock with its native OS windows (the egui and
  winit forks it needs are git dependencies). Our own window system was dropped. REK keeps its panels (the YouTube panel),
  its default "REK Editing" workspace, and the pill tab look, which is painted over the dock's plain tabs
  (`paint_tab_pills` in `dock_ui.rs`) because the shared library has no pill option. The chamfered panel corners are not
  restored: the library draws a square border.
- **Updater.** `craft-update` and the Help ▸ Check for Updates command are in the build but left out of the menus, and the
  startup check is off, because they look at FilmCraft's own releases.
- **Timeline workers** (waveform peaks, duplicate frame markers) run on named threads with a 16 MB stack, and the global
  rayon pool has a 32 MB stack (`init_worker_pool`): both overflowed the 2 MB default under load in the UI tests.
- **Decoder turns** (`gop.rs`, ours): a request that waits more than 1.5 s for its turn goes ahead. Without the limit the
  multicam UI tests stalled in about a third of the full runs.
- Everything else REK-specific (Auto Proxy, Saved Looks, presets bins, Clear dialog, status bar, per-channel waveforms,
  HEVC 4:2:2, the REK header) was re-applied on top of upstream's file layout.

## Drop 2026-10-28 (scanned, not merged)

Branch `upstream-2026-10-28` holds the drop on top of `upstream-0.13`. It is a lint-compliance refactor, not a feature
release: 314 files, about 21,000 changed lines, new workspace lints (`cognitive_complexity`, `too_many_arguments`,
`wildcard_imports` set to deny), 124 wildcard imports removed, long functions split into pieces and argument lists
turned into option structs (`DragOptions`, `Matrix`), and `ItemKind::Media` now holds a `Box<MediaClip>`.

What a trial merge showed (scratch worktree, `main` untouched):

- A full merge conflicts in 14 files (the whole `hevc` decoder where our 4:2:2 work lives, `timeline`, `monitor`,
  `render/plan.rs`, `aaf/write.rs`, `nvdec/cuvid.rs`) and the files that merge cleanly still do not compile against our
  side: the refactor changes function signatures and re-export paths that our edits rely on.
- Taking only the encoder work (`h264enc`, `export`, `frame`) builds and passes, bar two known failures: `gpu_hook_scenarios`
  (fails on `main` too) and the new `pinned_decisions` hash for the VBR case (upstream's value is machine specific: the
  old and the new encoder give identical hashes here). The H.264 output is byte identical. Upstream's measured 22 %
  faster CPU export did not show on this machine (4.59 to 4.64 s, old and new).
- The new NVENC / VA-API / NVDEC ABI layout tests (test only) apply cleanly except `nvdec`.
- The Windows MSI install policy (`packaging/windows`) is for FilmCraft's MSI; REK Video Clipper uses Inno Setup.

Decision: nothing merged. Do not adopt the new lint levels. A later drop goes on top of `upstream-2026-10-28`.

## Drop 2026-10-30 (FilmCraft 0.14.0, scanned, not merged)

Branch `upstream-0.14` holds the drop on top of `upstream-2026-10-28` (141 files, about 5,000 lines, no more lint
refactor). Branch `sync-0.14-trial` is a scratch trial: the 10-28 to 10-30 changes applied to `main` (`git apply --3way`),
17 files conflicted, ours kept where we had edited the file. It compiles; 4,092 tests pass and 7 fail, four of them
already failing on `main` (`gpu_hook_scenarios`, `gpu_effect_chains_match_cpu`, `gpu_effects_match_cpu_exactly`, the NVENC
HEVC HDR factory test) and three that need parts we left out (the CLI single-frame warning test, the render shortcut
test, the Effect Controls drop test).

What it brings: pause-aware word times in transcripts (`speech::vad`), the Caption Export Settings dialog (SRT, WebVTT,
SCC, MCC, EBU STL, TTML, DFXP; the formats were already written by `captions.export`), MP4 faststart and GIF binary
transparency export options, a single-frame In/Out export warning, audio decoder panics contained, WAV extensible,
LUT BOM, timescale rounding, grouped clip selection, source range placement, strikethrough text, and monitor bytes
straight from the video frame (less conversion work in playback).

Left out, because they need the newer shared library (`craft-libs` moved from 92d392c to 04aa170, not fetched or
inspected): Effect Controls font/style drop-downs, effects dropped on Effect Controls, the update prompt accent.

### 2026-10-30 merge: what went in, and the one thing taken back out

`main` took the 0.14 changes except the Effect Controls drop-downs, the Effect Controls drop and the update prompt accent
(they need craft-libs 04aa170), and except the pause-aware word times (`crates/speech/src/vad.rs`, `whisper.rs`).
The word-time change was merged, measured and taken out again: on three real Scene 8 dialogue takes (6A take 2, 5A take 2,
12 take 1) it made words fit the sound more tightly (share of word time with sound 66-84% to 94-100%) but it also
placed the quiet first line of 6A take 2 about 11 s early ("How you doing there, hun?" at 14.8 s where the speech is at
29-30 s; the old code had it at 26-30 s), and covered less of the sound (73-82% against 83-94%). The upstream version is
still on branch `upstream-0.14`; try it again after a later drop changes `vad.rs`.
