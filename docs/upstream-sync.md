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
