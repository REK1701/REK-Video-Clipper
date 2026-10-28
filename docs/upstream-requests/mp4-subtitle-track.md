# Feature request for FilmCraft: write subtitle tracks in MP4 / QuickTime exports

**From:** REK Video Clipper (a fork of FilmCraft 0.13.0)
**For:** `craft-libs` `crates/media` (`isobmff::mux`), used by FilmCraft's exporter

## What we need

A way to put the sequence's caption tracks **inside** an exported MP4 / MOV as soft subtitle tracks, so that
video players (VLC, mpv, QuickTime, phones, browsers) list them and the viewer can switch them on.

Today Export ▸ Captions offers only *None*, *Burn Captions Into Video* and *Create Sidecar File*. A sidecar file
gets separated from the video; burning cannot be switched off. Soft tracks are what Premiere's own
"Embed in output file" and most converters write.

## What is missing

`Mp4Writer` / `FragmentedWriter` can write video, audio, timecode and metadata tracks only
(`isobmff/mux.rs`: `Handler::{Video, Audio, Timecode, Other}`; `hdlr` is `vide`, `soun`, `tmcd` or `meta`).
The demuxer already recognises subtitle handlers (`text`, `sbtl`, `subt`, `clcp`), and the Matroska writer already
writes subtitle tracks (`TrackKind::Subtitle`, `S_TEXT/UTF8`), so the pieces on the read side and in the other
container exist.

## Proposed change

1. A `Handler::Subtitle` that writes `hdlr` = `sbtl`, with a `SampleEntry` codec for **timed text** (`tx3g`, the
   MP4 / 3GPP text sample entry; 3GPP TS 26.245, carried in ISO/IEC 14496-12). `TrackConfig` already has the
   language (ISO 639-2/T) and handler name.
2. `write_sample` for a subtitle track: one sample per caption, the 16-bit text length followed by UTF-8 text,
   duration in the track's timescale (1000 is customary). Gaps between captions are written as **empty samples**
   (length 0), as players expect a continuous track.
3. Mark the track enabled, and optionally the default one, in `tkhd` flags.
4. The same for the QuickTime brand, where the track is `text` / `sbtl` with a `tx3g` entry (QuickTime plays
   it) so that ProRes / DNxHR `.mov` exports can carry captions too.

## Follow-ups (separate requests are fine)

- WebVTT in ISO BMFF (`wvtt`, ISO/IEC 14496-30) for browsers and streaming players.
- CEA-608 / CEA-708 closed captions: a QuickTime `c608` / `c708` track, and ATSC A/53 caption data in the
  H.264 / HEVC SEI for the sequence's broadcast-style captions. This one also needs the encoders to take the data.

## How to test

- Round trip with the existing demuxer: write cues, read them back as a `TrackKind::Subtitle` track, compare
  text and timing.
- External oracle (allowed by the repo rules): `ffprobe` should list a `mov_text` subtitle stream in the written
  file, and `ffmpeg -i out.mp4 -map 0:s:0 out.srt` should reproduce the cues.
- A caption in every language the captions crate handles (including right-to-left and multi-line).

## Our side, once it exists

Export ▸ Captions gains a fourth choice, **Embed in File** (MP4 / MOV; MKV once the exporter writes it), using
the caption tracks the sequence already has. We would pull it in with the next library revision rather than
patching a private copy.
