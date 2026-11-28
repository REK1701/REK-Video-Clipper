//! The Format menu, with the names and the order REK Media Converter Lite lists its formats in, so a format is called the same
//! thing in both programs. One line per way of writing a file: the container is part of the name (`MP4 / H.264 (Most Common)`,
//! `QuickTime / MOV H.264`), as is the MXF codec and the APV profile.
//!
//! A line is either something this crate's own (Rust) encoders write ([`Choice::Rust`]) or something only ffmpeg writes
//! ([`Choice::FfmpegOnly`]): those are listed too, greyed out, so the two programs show the same list. Lite keeps the same
//! names in its `rek-core/src/tables.rs`; a test there compares the two, so a name or the order cannot change in one program
//! alone.

use crate::settings::{Multiplexer, MxfVideoCodec};
use crate::{ExportSettings, Format};

/// How a menu line writes its file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    /// With this crate's encoders: the format and the secondary choices that make the line.
    Rust { format: Format, multiplexer: Multiplexer, mxf_codec: MxfVideoCodec, apv_profile: &'static str },
    /// Only ffmpeg writes it (shown greyed out here).
    FfmpegOnly,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuEntry {
    pub name: &'static str,
    pub choice: Choice,
}

const fn rust(format: Format) -> Choice {
    Choice::Rust { format, multiplexer: Multiplexer::Mp4, mxf_codec: MxfVideoCodec::Dnxhr, apv_profile: "422-10" }
}

const fn entry(name: &'static str, choice: Choice) -> MenuEntry {
    MenuEntry { name, choice }
}

/// The Format menu, in order.
pub const FORMAT_MENU: [MenuEntry; 33] = [
    entry("Direct Source (Same as Original)", Choice::FfmpegOnly),
    entry("MP4 / H.264 (Most Common)", rust(Format::H264)),
    entry("MP4 / H265 HEVC", rust(Format::Hevc)),
    entry("MP4 / AV1", rust(Format::Av1)),
    entry("MKV / H.264", Choice::FfmpegOnly),
    entry("MKV / H265 HEVC", Choice::FfmpegOnly),
    entry(
        "QuickTime / MOV H.264",
        Choice::Rust { format: Format::H264, multiplexer: Multiplexer::Mov, mxf_codec: MxfVideoCodec::Dnxhr, apv_profile: "422-10" },
    ),
    entry("QuickTime / MOV ProRes", rust(Format::ProRes)),
    entry("QuickTime / MOV DNxHR", rust(Format::DnxHr)),
    entry("QuickTime / MOV CineForm", Choice::FfmpegOnly),
    entry("QuickTime / MOV Motion-JPEG", rust(Format::Mjpeg)),
    entry("QuickTime / APV 422-10", rust(Format::Apv)),
    entry(
        "QuickTime / APV 422-12",
        Choice::Rust { format: Format::Apv, multiplexer: Multiplexer::Mp4, mxf_codec: MxfVideoCodec::Dnxhr, apv_profile: "422-12" },
    ),
    entry(
        "MXF OP1a / ProRes",
        Choice::Rust { format: Format::MxfOp1a, multiplexer: Multiplexer::Mp4, mxf_codec: MxfVideoCodec::ProRes, apv_profile: "422-10" },
    ),
    entry("MXF OP1a / DNxHR", rust(Format::MxfOp1a)),
    entry("MXF OP1a / H.264", Choice::Rust { format: Format::MxfOp1a, multiplexer: Multiplexer::Mp4, mxf_codec: MxfVideoCodec::H264, apv_profile: "422-10" }),
    entry("MXF OP-Atom / DNxHR", rust(Format::MxfOpAtom)),
    entry("MPEG-2", Choice::FfmpegOnly),
    entry("Animated GIF", rust(Format::Gif)),
    entry("Image Sequence / PNG", rust(Format::PngSequence)),
    entry("Image Sequence / TIFF", rust(Format::TiffSequence)),
    entry("Image Sequence / BMP", rust(Format::BmpSequence)),
    entry("Image Sequence / JPEG", rust(Format::JpegSequence)),
    entry("Image Sequence / Targa", rust(Format::TgaSequence)),
    entry("Image Sequence / DPX", rust(Format::DpxSequence)),
    entry("Image Sequence / OpenEXR", rust(Format::ExrSequence)),
    entry("Windows Media / WMV", Choice::FfmpegOnly),
    entry("AVI / Uncompressed", Choice::FfmpegOnly),
    entry("WAV / PCM", rust(Format::Wav)),
    entry("MP3", rust(Format::Mp3)),
    entry("AAC Audio", rust(Format::Aac)),
    entry("AIFF Audio", rust(Format::Aiff)),
    entry("FLAC Audio", rust(Format::Flac)),
];

impl MenuEntry {
    /// Whether this crate can write the line (a Rust line whose encoder exists on this machine).
    pub fn available(&self) -> bool {
        matches!(self.choice, Choice::Rust { format, .. } if crate::available(format))
    }
}

/// The menu line `settings` is on (`None` when it matches no line, e.g. an unusual combination).
pub fn entry_of(settings: &ExportSettings) -> Option<&'static MenuEntry> {
    FORMAT_MENU.iter().find(|e| match e.choice {
        Choice::FfmpegOnly => false,
        Choice::Rust { format, multiplexer, mxf_codec, apv_profile } => {
            settings.format == format
                && (!format.is_h26x() || format == Format::Av1 || settings.multiplexer == multiplexer)
                && (format != Format::MxfOp1a || settings.mxf_video_codec == mxf_codec)
                && (format != Format::Apv || settings.apv_profile == apv_profile || (settings.apv_profile.is_empty() && apv_profile == "422-10"))
        }
    })
}

/// Whether `preset` writes what the Format menu line of `current` writes: what the Preset menu offers once a format is chosen.
/// (Settings on no menu line are compared by format.)
pub fn same_line(preset: &ExportSettings, current: &ExportSettings) -> bool {
    match entry_of(current) {
        Some(line) => entry_of(preset).is_some_and(|p| p.name == line.name),
        None => preset.format == current.format,
    }
}

/// Put the line's format and secondary choices into `settings` (a format switch starts from that format's defaults, keeping what
/// the caller keeps; the caller does that).
pub fn apply(entry: &MenuEntry, settings: &mut ExportSettings) {
    if let Choice::Rust { format, multiplexer, mxf_codec, apv_profile } = entry.choice {
        settings.format = format;
        if format.is_h26x() && format != Format::Av1 {
            settings.multiplexer = multiplexer;
        }
        if format == Format::MxfOp1a {
            settings.mxf_video_codec = mxf_codec;
        }
        if format == Format::Apv {
            settings.apv_profile = apv_profile.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_clipper_format_has_a_line_and_names_are_unique() {
        for f in Format::ALL {
            assert!(FORMAT_MENU.iter().any(|e| matches!(e.choice, Choice::Rust { format, .. } if format == f)), "{f:?} has no line");
        }
        for (i, e) in FORMAT_MENU.iter().enumerate() {
            assert!(FORMAT_MENU[..i].iter().all(|o| o.name != e.name), "{} twice", e.name);
        }
    }

    #[test]
    fn a_line_applies_and_is_found_again() {
        for e in &FORMAT_MENU {
            if let Choice::Rust { .. } = e.choice {
                let mut s = ExportSettings::default();
                apply(e, &mut s);
                assert_eq!(entry_of(&s).map(|x| x.name), Some(e.name), "{}", e.name);
            }
        }
    }
}
