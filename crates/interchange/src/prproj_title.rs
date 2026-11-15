//! Premiere Pro legacy titles, read from a project file.
//!
//! A legacy title is a `Media` object whose `ImporterPrefs` holds a 32-byte header (ending in `CompressedTitle` and a
//! zero), then a zlib stream. That inflates to a UTF-16 XML layout (`Adobe_Root`): the size of the layout in pixels
//! (`pXPIXELS`, `pYLINES`), the text blocks (`TextChain`: `ChainProperty` with the block's `Position` and `Size`, and one
//! `TextLine` per line with its `TRString`, `Alignment` and the baseline `txBase`), the type of each run
//! (`TextDescription`: `size`, `fifontFamilyName`, `fifontStyle`, small caps) and the colours (`Shader` / `ColorSpec`).
//!
//! What is read is the text, its font, size, alignment, position and the fill colour; shadows, outlines, gradients, bevels
//! and textures are not (the caller reports that). Everything is bounded: the stream may inflate to at most
//! [`MAX_XML`] bytes and a title has at most [`MAX_BLOCKS`] blocks.

use roxmltree::Node;

use crate::xml::{child, child_f64, child_text, children, parse};

/// Most bytes a title's layout may inflate to.
const MAX_XML: usize = 8 << 20;
/// Most text blocks read from one title.
const MAX_BLOCKS: usize = 16;

/// One block of text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Block {
    pub text: String,
    /// Where the text starts horizontally for its alignment (the block's left edge, centre or right edge), in layout pixels.
    pub x: f64,
    /// The baseline of the first line, in layout pixels.
    pub baseline: f64,
    /// 0 left, 1 centre, 2 right.
    pub align: u32,
    pub font: String,
    pub style: String,
    pub size: f64,
    pub small_caps: bool,
    /// Straight sRGB, 0..1.
    pub fill: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Title {
    /// The layout's size in pixels.
    pub width: f64,
    pub height: f64,
    pub blocks: Vec<Block>,
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The layout XML of a `Media` object's `ImporterPrefs`.
fn layout_xml(prefs: &str) -> Option<String> {
    let bytes = base64(prefs)?;
    let marker = b"CompressedTitle\0";
    let at = bytes.windows(marker.len()).position(|w| w == marker)? + marker.len();
    // a zlib stream: two header bytes, the DEFLATE data
    let z = bytes.get(at..)?;
    if z.first() != Some(&0x78) {
        return None;
    }
    let raw = filmcraft_media::still::exr::inflate::inflate(z.get(2..)?, MAX_XML).ok()?;
    let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect();
    let text = String::from_utf16_lossy(&units);
    // (the declaration says UTF-16; the text is already decoded)
    Some(text.trim_start_matches('\u{feff}').replacen("encoding=\"UTF-16\"", "encoding=\"UTF-8\"", 1))
}

fn rgb(spec: Node) -> Option<[f32; 4]> {
    let c = |n: &str| child_f64(spec, n).map(|v| (v / 255.0).clamp(0.0, 1.0) as f32);
    Some([c("red")?, c("green")?, c("blue")?, 1.0])
}

/// The title a `Media` object holds, if its data reads.
pub(crate) fn read(media: Node) -> Option<Title> {
    let prefs = child(media, "ImporterPrefs")?.text()?;
    let xml = layout_xml(prefs)?;
    let doc = parse(&xml).ok()?;
    let root = doc.root_element();
    let desc = |tag: &str| root.descendants().find(|n| n.is_element() && n.has_tag_name(tag));
    let dim = desc("LayoutDimension");
    let width = dim.and_then(|d| child_f64(d, "pXPIXELS")).filter(|w| *w > 0.0)?;
    let height = dim.and_then(|d| child_f64(d, "pYLINES")).filter(|h| *h > 0.0)?;
    // the type of each run, by the reference the runs name
    let type_of = |reference: &str| {
        root.descendants().find(|n| n.has_tag_name("TextDescription") && n.attribute("Reference") == Some(reference)).and_then(|d| child(d, "TypeSpec"))
    };
    // the fill: the colour a shader of the text picks from its five (the one whose reference is the text's, else the first that is on)
    let shaders: Vec<Node> = root.descendants().filter(|n| n.has_tag_name("Shader")).collect();
    let fill_of = |reference: &str| -> [f32; 4] {
        let on: Vec<Node> = shaders.iter().copied().filter(|s| child_text(*s, "shaderOn") != Some("false")).collect();
        let shader = on.iter().copied().find(|s| child_text(*s, "cReference") == Some(reference)).or_else(|| on.first().copied());
        let colour = shader.and_then(|s| {
            let option = child_f64(s, "colorOption")? as usize;
            let spec = children(s, "ColorSpec").find(|c| c.attribute("index").and_then(|i| i.parse::<usize>().ok()) == Some(option))?;
            rgb(spec)
        });
        colour.unwrap_or([1.0, 1.0, 1.0, 1.0])
    };
    let mut blocks = Vec::new();
    for chain in root.descendants().filter(|n| n.has_tag_name("TextChain")).take(MAX_BLOCKS) {
        let props = child(chain, "ChainProperty");
        let at = |tag: &str, axis: &str| props.and_then(|p| child(p, tag)).and_then(|v| child_f64(v, axis));
        let (bx, bw) = (at("Position", "x").unwrap_or(0.0), at("Size", "x").unwrap_or(0.0));
        let lines: Vec<Node> = children(chain, "TextLine").collect();
        let text = lines.iter().filter_map(|l| child_text(*l, "TRString")).collect::<Vec<_>>().join("\n");
        if text.trim().is_empty() {
            continue;
        }
        let Some(first) = lines.first() else { continue };
        let align = match child_text(*first, "Alignment") {
            Some("center") => 1,
            Some("right") => 2,
            _ => 0,
        };
        let reference = first.descendants().find(|n| n.has_tag_name("CharacterAttributes")).and_then(|a| a.attribute("TextRef")).unwrap_or("");
        let ty = type_of(reference);
        let get = |tag: &str| ty.and_then(|t| child_text(t, tag)).unwrap_or("");
        let baseline = child(*first, "BaseProperties").and_then(|b| child_f64(b, "txBase")).or_else(|| at("Position", "y")).unwrap_or(0.0);
        blocks.push(Block {
            text,
            x: match align {
                1 => bx + bw / 2.0,
                2 => bx + bw,
                _ => bx,
            },
            baseline,
            align,
            font: get("fifontFamilyName").to_string(),
            style: get("fifontStyle").to_string(),
            size: get("size").parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(100.0),
            small_caps: get("txSCapsOn") == "true",
            fill: fill_of(reference),
        });
    }
    (!blocks.is_empty()).then_some(Title { width, height, blocks })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &str = r#"<?xml version="1.0" encoding="UTF-16" ?><Adobe_Root><InscriberLayouts><Layout><LayoutDimension><pXPIXELS>1920</pXPIXELS><pYLINES>1080</pYLINES></LayoutDimension>
<Layers><Layer><TextPage><TextChain><ChainProperty><Position><x>100</x><y>400</y></Position><Size><x>1000</x><y>200</y></Size></ChainProperty>
<TextLine><BaseProperties><txBase>550</txBase></BaseProperties><Alignment>right</Alignment><TRString>Hello</TRString><RunLengthEncodedCharacterAttributes><CharacterAttributes RunCount="5" TextRef="4096"/></RunLengthEncodedCharacterAttributes></TextLine>
<TextLine><Alignment>right</Alignment><TRString>World</TRString></TextLine></TextChain></TextPage></Layer></Layers>
<TextDescriptions><TextDescription Reference="4096"><TypeSpec><size>120</size><txSCapsOn>true</txSCapsOn><fifontFamilyName>Inter</fifontFamilyName><fifontStyle>Bold</fifontStyle></TypeSpec></TextDescription></TextDescriptions>
<Shaders><Shader><cReference>4096</cReference><colorOption>1</colorOption><shaderOn>true</shaderOn><ColorSpec index="0"><red>0</red><green>0</green><blue>0</blue></ColorSpec><ColorSpec index="1"><red>255</red><green>51</green><blue>0</blue></ColorSpec></Shader></Shaders>
</Layout></InscriberLayouts></Adobe_Root>"#;

    fn encode(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in bytes.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= c.len() {
                    s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    /// The `ImporterPrefs` of a title: the header, then a zlib stream (stored blocks) of the UTF-16 layout.
    fn prefs(layout: &str) -> String {
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(layout.encode_utf16().flat_map(u16::to_le_bytes));
        let mut z = vec![0x78, 0x01];
        let mut chunks = utf16.chunks(60_000).peekable();
        while let Some(c) = chunks.next() {
            z.push(u8::from(chunks.peek().is_none()));
            z.extend_from_slice(&(c.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            z.extend_from_slice(c);
        }
        let mut all = vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        all.extend_from_slice(b"CompressedTitle\0");
        all.extend(z);
        encode(&all)
    }

    fn media(layout: &str) -> String {
        format!("<Media><ImporterPrefs Encoding=\"base64\">{}</ImporterPrefs></Media>", prefs(layout))
    }

    #[test]
    fn a_titles_text_font_position_and_fill_are_read() {
        let xml = media(LAYOUT);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let t = read(doc.root_element()).expect("a title");
        assert_eq!((t.width, t.height), (1920.0, 1080.0));
        let b = &t.blocks[0];
        assert_eq!(b.text, "Hello\nWorld");
        assert_eq!((b.align, b.x, b.baseline, b.size), (2, 1100.0, 550.0, 120.0), "right aligned: the block's right edge");
        assert_eq!((b.font.as_str(), b.style.as_str(), b.small_caps), ("Inter", "Bold", true));
        assert_eq!(b.fill, [1.0, 0.2, 0.0, 1.0]);
    }

    #[test]
    fn damaged_titles_are_not_read_and_never_panic() {
        for xml in [
            "<Media/>".to_string(),
            "<Media><ImporterPrefs>!!!</ImporterPrefs></Media>".to_string(),
            "<Media><ImporterPrefs>AAAA</ImporterPrefs></Media>".to_string(),
            media("<Adobe_Root/>"),
            media(&LAYOUT.replace("<TRString>Hello</TRString>", "").replace("<TRString>World</TRString>", "")),
        ] {
            let doc = roxmltree::Document::parse(&xml).unwrap();
            assert!(read(doc.root_element()).is_none(), "{xml}");
        }
        // every truncation of a good one
        let good = prefs(LAYOUT);
        for n in (0..good.len()).step_by(37) {
            let xml = format!("<Media><ImporterPrefs>{}</ImporterPrefs></Media>", &good[..n]);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let _ = read(doc.root_element());
        }
    }
}
