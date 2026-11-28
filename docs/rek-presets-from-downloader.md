# REK's export presets (from REK Video Downloader 2)

**Status (2026-11-27): added.** Clipper 1.5 and Media Converter Lite 1.6 carry the list built for
REK Video Downloader 2.0.

## Owner's decision

The owner chose, on 2026-11-27, to have **all** of the list in both programs, having been told that
only 12 of its entries are their own presets:

| Kind | In the list | In Clipper | Where the settings came from |
|---|---|---|---|
| `REK Presets` | 12 | 11 | The owner's own custom presets |
| Everything else | 196 (7 listed for both video and audio) | 178 | Settings read from the preset files installed with Media Encoder 2022. Names and descriptions were generated from the settings; no files or text were copied |

This is an exception to the clean-room rules for this list only (see [AGENTS.md](../AGENTS.md),
section 1). The Downloader's Adobe file reader (`rek-core/src/adobe.rs`) was **not** brought over to
Clipper or Converter Lite.

Left out of Clipper, because only ffmpeg writes them: the DVD preset in `REK Presets`, the MPEG-2
group and the CineForm preset. Converter Lite has all of them.

## Where it lives

| What | Where |
|---|---|
| The list (Downloader job settings) | `rek-core/src/catalog.json` in the Downloader and in Converter Lite |
| Clipper's copy (Clipper preset file) | `crates/export/src/rek_presets.json`, appended by `crates/export/src/presets.rs` |
| Generator of Clipper's copy | Converter Lite, `crates/rek-handoff/tests/export_clipper_presets.rs` |

After changing `catalog.json`, copy it to Converter Lite and run the generator (its file header has
the command) on a machine with a hardware H.265 encoder, then update the count in the
`rek_tests` of `presets.rs`.

## Behaviour

- The Preset menu of the Export tab holds only the presets for the Format chosen
  (`filmcraft_export::format_menu::same_line`). The Preset Manager lists every preset by category.
- The presets are built in: they cannot be deleted, and a user preset cannot take one of their names.

## Checked

- `every_rek_preset_exports_what_it_says` (engine): each preset exports three frames; ffprobe checks
  codec, frame size, frame rate and audio channels. H.265 presets need a hardware encoder, which the
  engine tests do not register; they were checked with `filmcraft-cli export` on the owner's machine.
