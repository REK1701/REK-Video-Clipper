//! Premiere Pro legacy titles, read from a project file.
//!
//! A legacy title is a `Media` object whose `ImporterPrefs` holds a 32-byte header (ending in `CompressedTitle` and a
//! zero), then a zlib stream. That inflates to a UTF-16 XML layout (`Adobe_Root`): the size of the layout in pixels
//! (`pXPIXELS`, `pYLINES`), the text blocks (`TextChain`: `ChainProperty` with the block's `Position` and `Size`, and one
//! `TextLine` per line with its `TRString`, `Alignment` and the baseline `txBase`), the type of each run
//! (`TextDescription`: `size`, `fifontFamilyName`, `fifontStyle`, small caps) and the colours (`Shader` / `ColorSpec`).
//!
//! What is read is the text, its font, size, alignment, position, the fill colour (a four-corner colour becomes a top to
//! bottom ramp), outlines and a shadow, and the rectangles of a title (a letterbox is two); bevels, textures and shapes other than
//! rectangles are not (the caller reports that). Everything is bounded: the stream may inflate to at most
//! [`MAX_XML`] bytes and a title has at most [`MAX_BLOCKS`] blocks.

use roxmltree::Node;

use crate::xml::{child, child_f64, child_text, children, parse};

/// Most bytes a title's layout may inflate to.
const MAX_XML: usize = 8 << 20;
/// Most text blocks (runs of one look) read from one title.
const MAX_BLOCKS: usize = 96;
/// Most shapes read from one title.
const MAX_SHAPES: usize = 64;

/// The size of a run of type in pixels: `txHeight` (the height of the line, which is also the height of a box of one line),
/// else `size`.
fn pixel_size(ty: Option<Node>) -> f64 {
    let get = |tag: &str| ty.and_then(|t| child_f64(t, tag)).filter(|v| v.is_finite() && *v > 0.0);
    get("txHeight").or_else(|| get("size")).unwrap_or(100.0)
}

/// One block of text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Block {
    pub text: String,
    /// Where the text starts horizontally for its alignment (the block's left edge, centre or right edge), in layout pixels.
    pub x: f64,
    /// The baseline of the first line, in layout pixels.
    pub baseline: f64,
    /// The distance between the baselines of its lines (several lines), in layout pixels.
    pub pitch: Option<f64>,
    /// 0 left, 1 centre, 2 right.
    pub align: u32,
    pub font: String,
    pub style: String,
    pub size: f64,
    pub small_caps: bool,
    /// The face colour, straight sRGB, 0..1 (alpha from the shader's transparency).
    pub fill: [f32; 4],
    /// Outlines, at most two (inner and outer).
    pub strokes: Vec<Stroke>,
    pub shadow: Option<Shadow>,
    /// A face whose four corner colours differ: its (top, bottom) colours.
    pub gradient: Option<([f32; 4], [f32; 4])>,
}

/// A rectangle of the layout (a letterbox bar, a lower-third background).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    /// The top left corner and the size, in layout pixels.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub fill: [f32; 4],
    pub gradient: Option<([f32; 4], [f32; 4])>,
}

/// An outline.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stroke {
    /// Width in layout pixels.
    pub width: f64,
    pub colour: [f32; 4],
    /// An inner stroke (else an outer one).
    pub inner: bool,
}

/// A drop shadow.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shadow {
    pub colour: [f32; 4],
    /// Premiere's angle in degrees (0 to the right, counter-clockwise: 315 is down and to the right).
    pub angle: f64,
    /// Distance in layout pixels.
    pub distance: f64,
    /// Softness (spread), 0..100.
    pub softness: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Title {
    /// The layout's size in pixels.
    pub width: f64,
    pub height: f64,
    pub blocks: Vec<Block>,
    /// The rectangles, behind the text.
    pub shapes: Vec<Shape>,
    /// Shapes of another kind (an ellipse, a polygon, a path), which are not read.
    pub shapes_skipped: usize,
    /// The lowest baseline: a title whose text runs below the layout is a roll.
    pub extent: f64,
    /// Roll settings: the roll starts with its top on screen / ends with its last line off the top.
    /// (Premiere's `Start_on_Screen` tag, despite its name, is its "Start Off Screen" box: a default roll has both it and End Off Screen set.)
    pub start_off_screen: bool,
    pub end_off_screen: bool,
    /// Roll timing from the title's motion settings, in frames: hold before and after, ease in and out.
    pub pre_roll: f64,
    pub post_roll: f64,
    pub ease_in: f64,
    pub ease_out: f64,
}

impl Title {
    /// Whether the text runs past the bottom of the layout: Premiere scrolls such a title up the screen over its clip.
    pub fn is_roll(&self) -> bool {
        self.extent > self.height
    }
}

pub(crate) fn base64(s: &str) -> Option<Vec<u8>> {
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

/// The title a `Media` object's `ImporterPrefs` holds, if it reads.
pub(crate) fn read(prefs: &str) -> Option<Title> {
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
    let shaders: Vec<Node> = root.descendants().filter(|n| n.has_tag_name("Shader")).collect();
    // the colour a shader paints with: its first colour (a gradient or bevel keeps more, which are not read), with the
    // transparency Premiere gives it
    let colour_of = |cref: &str| -> Option<[f32; 4]> {
        let shader = shaders.iter().copied().find(|s| child_text(*s, "cReference") == Some(cref) && child_text(*s, "shaderOn") != Some("false"))?;
        let spec = children(shader, "ColorSpec").find(|c| c.attribute("index") == Some("0"))?;
        let mut c = rgb(spec)?;
        c[3] = (1.0 - child_f64(spec, "xpar").unwrap_or(0.0) / 100.0).clamp(0.0, 1.0) as f32;
        Some(c)
    };
    // a shader whose four corner colours (ColorSpec 0 to 3) differ paints a gradient: its (top, bottom) colours, taking corners
    // 0 and 1 as the top (nothing in the files seen says which corners are which; the difference in them was a slight one)
    let gradient_of = |cref: &str| -> Option<([f32; 4], [f32; 4])> {
        let shader = shaders.iter().copied().find(|s| child_text(*s, "cReference") == Some(cref) && child_text(*s, "shaderOn") != Some("false"))?;
        if child_f64(shader, "colorOption") != Some(0.0) {
            return None;
        }
        let corner = |i: usize| children(shader, "ColorSpec").find(|c| c.attribute("index").and_then(|v| v.parse::<usize>().ok()) == Some(i)).and_then(rgb);
        let (c0, c1, c2, c3) = (corner(0)?, corner(1)?, corner(2)?, corner(3)?);
        let mix = |a: [f32; 4], b: [f32; 4]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0, 1.0];
        let (top, bottom) = (mix(c0, c1), mix(c2, c3));
        let apart = (0..3).any(|i| (top[i] - bottom[i]).abs() > 1.0 / 255.0);
        apart.then_some((top, bottom))
    };
    // the old guess, for a title without a readable style: the colour a shader of the text picks
    let fallback_fill = |reference: &str| -> [f32; 4] {
        let on: Vec<Node> = shaders.iter().copied().filter(|s| child_text(*s, "shaderOn") != Some("false")).collect();
        let shader = on.iter().copied().find(|s| child_text(*s, "cReference") == Some(reference)).or_else(|| on.first().copied());
        let colour = shader.and_then(|s| {
            let option = child_f64(s, "colorOption")? as usize;
            let spec = children(s, "ColorSpec").find(|c| c.attribute("index").and_then(|i| i.parse::<usize>().ok()) == Some(option))?;
            rgb(spec)
        });
        colour.unwrap_or([1.0, 1.0, 1.0, 1.0])
    };
    // a style: its fragments (the face, outlines and shadow) name painters, a painter names a shader, a shader a colour
    let look_of = |style_ref: &str, reference: &str| -> (Vec<Stroke>, Option<Shadow>, [f32; 4], Option<([f32; 4], [f32; 4])>) {
        let style = root.descendants().find(|n| n.has_tag_name("Style") && n.attribute("ID") == Some(style_ref));
        let Some(style) = style else { return (Vec::new(), None, fallback_fill(reference), None) };
        let painters: Vec<(&str, &str)> = style
            .descendants()
            .filter(|n| n.has_tag_name("ShaderRef"))
            .filter_map(|n| Some((n.attribute("PainterNumber")?, child_text(n, "shaderRef")?)))
            .collect();
        let shader_of = |painter: &str| painters.iter().find(|(p, _)| *p == painter).map(|(_, s)| *s);
        let softness = style.descendants().find(|n| n.has_tag_name("StyleBase")).and_then(|b| child_f64(b, "shadow_softness")).unwrap_or(30.0);
        let (mut face, mut strokes, mut shadow, mut gradient) = (None, Vec::new(), None, None);
        for frag in style.descendants().filter(|n| n.has_tag_name("Fragment")) {
            if child_text(frag, "placeHolder") == Some("true") || child_text(frag, "fragmentOff") == Some("true") {
                continue;
            }
            let (kind, size, offset) =
                (child_f64(frag, "eFragmentType").unwrap_or(-1.0) as i64, child_f64(frag, "size").unwrap_or(0.0), child_f64(frag, "offset").unwrap_or(0.0));
            let painter = child_text(frag, "painterMix").and_then(|m| m.split_whitespace().next()).unwrap_or("");
            match kind {
                // the face (the last one is on top), or a drop shadow when it is offset
                0 if offset > 0.0 => {
                    // a shadow's own painter is -1 when its fragment names none
                    let colour = shader_of(painter).or_else(|| shader_of("-1")).and_then(colour_of);
                    shadow = colour.map(|colour| Shadow { colour, angle: child_f64(frag, "angle").unwrap_or(315.0), distance: offset, softness });
                }
                0 => {
                    let shader = shader_of(painter);
                    if let Some(c) = shader.and_then(colour_of) {
                        face = Some(c);
                        gradient = shader.and_then(gradient_of);
                    }
                }
                1 | 2 if size > 0.0 && strokes.len() < 2 => {
                    if let Some(colour) = shader_of(painter).and_then(colour_of) {
                        strokes.push(Stroke { width: size, colour, inner: kind == 1 });
                    }
                }
                _ => {}
            }
        }
        (strokes, shadow, face.unwrap_or_else(|| fallback_fill(reference)), gradient)
    };
    // The lines of each chain, grouped into runs of one look (alignment, font, size): a roll is hundreds of lines at one pitch,
    // which become a few layers whose leading is that pitch.
    let mut blocks: Vec<Block> = Vec::new();
    let mut extent = 0.0f64;
    for chain in root.descendants().filter(|n| n.has_tag_name("TextChain")) {
        let props = child(chain, "ChainProperty");
        let at = |tag: &str, axis: &str| props.and_then(|p| child(p, tag)).and_then(|v| child_f64(v, axis));
        let (bx, bw, by) = (at("Position", "x").unwrap_or(0.0), at("Size", "x").unwrap_or(0.0), at("Position", "y").unwrap_or(0.0));
        struct Line<'a> {
            base: f64,
            text: String,
            align: u32,
            reference: &'a str,
            style: &'a str,
        }
        let mut lines: Vec<Line> = children(chain, "TextLine")
            .map(|l| {
                let attrs = l.descendants().find(|n| n.has_tag_name("CharacterAttributes"));
                Line {
                    base: child(l, "BaseProperties").and_then(|b| child_f64(b, "txBase")).unwrap_or(by),
                    text: child_text(l, "TRString").unwrap_or("").to_string(),
                    align: match child_text(l, "Alignment") {
                        Some("center") => 1,
                        Some("right") => 2,
                        _ => 0,
                    },
                    reference: attrs.and_then(|a| a.attribute("TextRef")).unwrap_or(""),
                    style: attrs.and_then(|a| a.attribute("StyleRef")).unwrap_or(""),
                }
            })
            .collect();
        // a text block has one alignment: Premiere stores it on the first line of the block (the lines after it say "left" by default)
        let chain_align = lines.iter().find(|l| !l.text.trim().is_empty()).map_or(0, |l| l.align);
        for l in &mut lines {
            l.align = chain_align;
        }
        // the look of a line: its alignment and type
        let type_key = |l: &Line| {
            let ty = type_of(l.reference);
            let get = |tag: &str| ty.and_then(|t| child_text(t, tag)).unwrap_or("");
            (l.align, get("fifontFamilyName").to_string(), get("fifontStyle").to_string(), pixel_size(ty), get("txSCapsOn") == "true")
        };
        let mut i = 0;
        while i < lines.len() && blocks.len() < MAX_BLOCKS {
            let Some(first) = lines.get(i).filter(|l| !l.text.trim().is_empty()) else {
                i += 1;
                continue;
            };
            let key = type_key(first);
            // up to the next line of another look (blank lines belong to the run, they keep the pitch)
            let mut end = i + 1;
            let mut last_text = i;
            while let Some(l) = lines.get(end) {
                if l.text.trim().is_empty() {
                    end += 1;
                } else if l.reference.is_empty() || type_key(l) == key {
                    last_text = end;
                    end += 1;
                } else {
                    break;
                }
            }
            let run = lines.get(i..=last_text).unwrap_or_default();
            let Some(last_line) = run.last() else { break };
            let pitch = (run.len() > 1).then(|| (last_line.base - first.base) / (run.len() - 1) as f64).filter(|p| *p > 0.0);
            let ty = type_of(first.reference);
            let get = |tag: &str| ty.and_then(|t| child_text(t, tag)).unwrap_or("");
            let (strokes, shadow, fill, gradient) = look_of(first.style, first.reference);
            extent = extent.max(last_line.base);
            blocks.push(Block {
                text: run.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
                x: match first.align {
                    1 => bx + bw / 2.0,
                    2 => bx + bw,
                    _ => bx,
                },
                baseline: first.base,
                pitch,
                align: first.align,
                font: get("fifontFamilyName").to_string(),
                style: get("fifontStyle").to_string(),
                size: pixel_size(ty),
                small_caps: get("txSCapsOn") == "true",
                fill,
                strokes,
                shadow,
                gradient,
            });
            i = end;
        }
    }
    // the rectangles of the title (primitive 1); the position is the top left corner
    let (mut shapes, mut shapes_skipped) = (Vec::new(), 0);
    for obj in root.descendants().filter(|n| n.has_tag_name("DrawObject")).take(MAX_SHAPES) {
        let geometry = child(obj, "GraphicGeometry");
        let at = |tag: &str| geometry.and_then(|g| child_f64(g, tag)).filter(|v| v.is_finite());
        let primitive = child(obj, "GraphicSpec").and_then(|g| child_f64(g, "gPrimitive"));
        let (Some((x, y)), Some((w, h))) = (at("gCrsrX").zip(at("gCrsrY")), at("gSizeX").zip(at("gSizeY"))) else {
            shapes_skipped += 1;
            continue;
        };
        if primitive != Some(1.0) || w <= 0.0 || h <= 0.0 {
            shapes_skipped += 1;
            continue;
        }
        let style_ref = child(obj, "BaseID").and_then(|b| child_text(b, "styleRef")).unwrap_or("");
        let (_, _, fill, gradient) = look_of(style_ref, "");
        shapes.push(Shape { x, y, w, h, fill, gradient });
    }
    let motion = desc("Motion_Settings");
    let flag = |tag: &str| motion.and_then(|m| child_text(m, tag)) == Some("true");
    let number = |tag: &str| motion.and_then(|m| child_f64(m, tag)).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
    (!blocks.is_empty() || !shapes.is_empty()).then_some(Title {
        width,
        height,
        blocks,
        shapes,
        shapes_skipped,
        extent,
        start_off_screen: flag("Start_on_Screen"),
        end_off_screen: flag("End_off_Screen"),
        pre_roll: number("Pre_Roll"),
        post_roll: number("Post_Roll"),
        ease_in: number("Ease_In"),
        ease_out: number("Ease_Out"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The title of a `Media` element that holds its own data.
    fn read(media: Node) -> Option<Title> {
        super::read(child(media, "ImporterPrefs")?.text()?)
    }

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
    fn a_styles_face_outline_and_shadow_are_found_through_its_painters() {
        let layout = LAYOUT
            .replace(r#"TextRef="4096"/>"#, r#"TextRef="4096" StyleRef="4098"/>"#)
            .replace(
                "<Shaders>",
                r#"<Styles><Style ID="4098"><StyleBase><shadow_softness>40</shadow_softness></StyleBase><FragmentList>
<Fragment><size>12</size><offset>0</offset><eFragmentType>2</eFragmentType><placeHolder>false</placeHolder><painterMix>12 12</painterMix></Fragment>
<Fragment><size>0</size><offset>0</offset><eFragmentType>0</eFragmentType><placeHolder>false</placeHolder><painterMix>15 15</painterMix></Fragment>
<Fragment><size>0</size><offset>8</offset><angle>315</angle><eFragmentType>0</eFragmentType><placeHolder>false</placeHolder><painterMix>0 0</painterMix></Fragment>
<Fragment><size>6</size><offset>0</offset><eFragmentType>2</eFragmentType><placeHolder>true</placeHolder><painterMix>13</painterMix></Fragment></FragmentList>
<ShaderList><ShaderRef PainterNumber="12"><shaderRef>5001</shaderRef></ShaderRef><ShaderRef PainterNumber="15"><shaderRef>5002</shaderRef></ShaderRef><ShaderRef PainterNumber="-1"><shaderRef>5003</shaderRef></ShaderRef></ShaderList></Style></Styles><Shaders>
<Shader><cReference>5001</cReference><shaderOn>true</shaderOn><ColorSpec index="0"><red>100</red><green>50</green><blue>0</blue><xpar>0</xpar></ColorSpec></Shader>
<Shader><cReference>5002</cReference><shaderOn>true</shaderOn><ColorSpec index="0"><red>253</red><green>235</green><blue>188</blue><xpar>0</xpar></ColorSpec></Shader>
<Shader><cReference>5003</cReference><shaderOn>true</shaderOn><ColorSpec index="0"><red>16</red><green>16</green><blue>17</blue><xpar>75</xpar></ColorSpec></Shader>"#,
            );
        let xml = media(&layout);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let b = &read(doc.root_element()).expect("a title").blocks[0];
        assert_eq!(b.fill, [253.0 / 255.0, 235.0 / 255.0, 188.0 / 255.0, 1.0]);
        assert_eq!(b.strokes, vec![Stroke { width: 12.0, colour: [100.0 / 255.0, 50.0 / 255.0, 0.0, 1.0], inner: false }]);
        let s = b.shadow.as_ref().expect("a shadow");
        assert_eq!((s.angle, s.distance, s.softness), (315.0, 8.0, 40.0));
        assert!((s.colour[3] - 0.25).abs() < 1e-6, "75 % transparent is 25 % opaque");
    }

    /// The layout of the first title with `shaders` as its Shaders and `draw` as its drawn objects (and the style 4098 on its text).
    fn styled(shaders: &str, draw: &str) -> String {
        LAYOUT
            .replace(r#"TextRef="4096"/>"#, r#"TextRef="4096" StyleRef="4098"/>"#)
            .replace("<Layers><Layer>", &format!("<Layers><Layer><DrawPage>{draw}</DrawPage>"))
            .replace(
                "<Shaders>",
                &format!(
                    r#"<Styles><Style ID="4098"><StyleBase><shadow_softness>40</shadow_softness></StyleBase><FragmentList>
<Fragment><size>0</size><offset>0</offset><eFragmentType>0</eFragmentType><placeHolder>false</placeHolder><painterMix>15 15</painterMix></Fragment></FragmentList>
<ShaderList><ShaderRef PainterNumber="15"><shaderRef>5002</shaderRef></ShaderRef></ShaderList></Style>
<Style ID="4099"><FragmentList><Fragment><size>0</size><offset>0</offset><eFragmentType>0</eFragmentType><placeHolder>false</placeHolder><painterMix>16 16</painterMix></Fragment></FragmentList>
<ShaderList><ShaderRef PainterNumber="16"><shaderRef>5004</shaderRef></ShaderRef></ShaderList></Style></Styles><Shaders>{shaders}"#
                ),
            )
    }

    fn corners(cref: u32, option: u32, specs: [(u8, u8, u8); 4]) -> String {
        let spec =
            |i: usize, (r, g, b): (u8, u8, u8)| format!(r#"<ColorSpec index="{i}"><red>{r}</red><green>{g}</green><blue>{b}</blue><xpar>0</xpar></ColorSpec>"#);
        let specs: String = specs.iter().enumerate().map(|(i, c)| spec(i, *c)).collect();
        format!("<Shader><cReference>{cref}</cReference><colorOption>{option}</colorOption><shaderOn>true</shaderOn>{specs}</Shader>")
    }

    fn title_of(layout: &str) -> Title {
        let xml = media(layout);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        read(doc.root_element()).expect("a title")
    }

    #[test]
    fn a_four_corner_face_becomes_a_ramp_from_its_top_pair_to_its_bottom_pair() {
        // the cream to gold of a real title: corners 0 and 1 one colour, 2 and 3 a deeper one
        let shader = corners(5002, 0, [(253, 235, 188), (253, 235, 188), (253, 226, 156), (253, 226, 156)]);
        let t = title_of(&styled(&shader, ""));
        let (top, bottom) = t.blocks[0].gradient.expect("a ramp");
        assert_eq!(top, [253.0 / 255.0, 235.0 / 255.0, 188.0 / 255.0, 1.0]);
        assert_eq!(bottom, [253.0 / 255.0, 226.0 / 255.0, 156.0 / 255.0, 1.0]);
        // four equal corners are a plain colour, and so is the single-colour option
        let solid = corners(5002, 0, [(102, 61, 7); 4]);
        assert_eq!(title_of(&styled(&solid, "")).blocks[0].gradient, None);
        let single = corners(5002, 4, [(134, 103, 74), (0, 0, 0), (0, 0, 0), (0, 0, 0)]);
        let t = title_of(&styled(&single, ""));
        assert_eq!((t.blocks[0].gradient, t.blocks[0].fill), (None, [134.0 / 255.0, 103.0 / 255.0, 74.0 / 255.0, 1.0]));
    }

    #[test]
    fn the_rectangles_of_a_letterbox_title_are_read_with_their_corner_and_size() {
        let bar = |y: f64| {
            format!(
                r#"<DrawObject objectID="3"><BaseID><ID>3</ID><styleRef>4099</styleRef></BaseID><GraphicSpec Version="2"><gPrimitive>1</gPrimitive></GraphicSpec><GraphicGeometry Version="3"><gRotate>0</gRotate><gCrsrX>0</gCrsrX><gCrsrY>{y}</gCrsrY><gSizeX>1920</gSizeX><gSizeY>200</gSizeY></GraphicGeometry></DrawObject>"#
            )
        };
        let ellipse = bar(0.0).replace("<gPrimitive>1<", "<gPrimitive>2<");
        let shaders = format!(
            "{}{}",
            corners(5002, 4, [(253, 235, 188), (0, 0, 0), (0, 0, 0), (0, 0, 0)]),
            corners(5004, 4, [(0, 0, 0), (0, 0, 0), (0, 0, 0), (0, 0, 0)])
        );
        let t = title_of(&styled(&shaders, &format!("{}{}{ellipse}", bar(0.0), bar(880.0))));
        assert_eq!(t.shapes.len(), 2);
        assert_eq!((t.shapes[1].x, t.shapes[1].y, t.shapes[1].w, t.shapes[1].h), (0.0, 880.0, 1920.0, 200.0));
        assert_eq!(t.shapes[0].fill, [0.0, 0.0, 0.0, 1.0], "black bars");
        assert_eq!(t.shapes_skipped, 1, "the ellipse is counted, not drawn");
        assert_eq!(t.blocks.len(), 1, "the text is still there");
    }

    #[test]
    fn a_title_that_is_only_rectangles_is_still_a_title_and_empty_ones_are_not() {
        let layout = LAYOUT.replace(r#"<TextLine><BaseProperties><txBase>550</txBase></BaseProperties><Alignment>right</Alignment><TRString>Hello</TRString><RunLengthEncodedCharacterAttributes><CharacterAttributes RunCount="5" TextRef="4096"/></RunLengthEncodedCharacterAttributes></TextLine>
<TextLine><Alignment>right</Alignment><TRString>World</TRString></TextLine>"#, "");
        let draw = r#"<DrawObject><BaseID><styleRef>4099</styleRef></BaseID><GraphicSpec><gPrimitive>1</gPrimitive></GraphicSpec><GraphicGeometry><gCrsrX>10</gCrsrX><gCrsrY>20</gCrsrY><gSizeX>300</gSizeX><gSizeY>40</gSizeY></GraphicGeometry></DrawObject>"#;
        let with = layout.replace("<Layers><Layer>", &format!("<Layers><Layer><DrawPage>{draw}</DrawPage>"));
        let t = title_of(&with);
        assert_eq!((t.blocks.len(), t.shapes.len()), (0, 1));
        let doc_xml = media(&layout);
        let doc = roxmltree::Document::parse(&doc_xml).unwrap();
        assert!(read(doc.root_element()).is_none(), "no text and no shape: nothing to make");
        // a damaged rectangle (no size) is skipped, not a panic
        let broken = with.replace("<gSizeX>300</gSizeX>", "<gSizeX>x</gSizeX>");
        let doc_xml = media(&broken);
        let doc = roxmltree::Document::parse(&doc_xml).unwrap();
        assert!(read(doc.root_element()).is_none());
    }

    #[test]
    fn rolling_credits_become_runs_at_their_line_pitch() {
        let line = |base: u32, text: &str, align: &str| {
            format!(
                r#"<TextLine><BaseProperties><txBase>{base}</txBase></BaseProperties><Alignment>{align}</Alignment><TRString>{text}</TRString><RunLengthEncodedCharacterAttributes><CharacterAttributes RunCount="1" TextRef="4096"/></RunLengthEncodedCharacterAttributes></TextLine>"#
            )
        };
        let lines = [line(900, "Cast", "left"), line(1000, "", "left"), line(1100, "Crew", "left"), line(1200, "Thanks", "right")].concat();
        let layout = LAYOUT
            .replace("<Alignment>right</Alignment><TRString>Hello</TRString>", "")
            .replace("<TextLine><Alignment>right</Alignment><TRString>World</TRString></TextLine>", "")
            .replace(
                r#"<TextLine><BaseProperties><txBase>550</txBase></BaseProperties>"#,
                &format!("{lines}<TextLine><BaseProperties><txBase>550</txBase></BaseProperties>"),
            )
            .replace("<Layers>", "<Motion_Settings><Start_on_Screen>true</Start_on_Screen><End_off_Screen>true</End_off_Screen></Motion_Settings><Layers>");
        let xml = media(&layout);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let t = read(doc.root_element()).expect("a title");
        assert!(t.is_roll(), "text runs below the 1080 px layout");
        assert!(t.start_off_screen && t.end_off_screen);
        let first = &t.blocks[0];
        // a blank line keeps the pitch inside its run; another alignment starts another run
        assert_eq!((first.text.as_str(), first.baseline, first.pitch, first.align), ("Cast\n\nCrew\nThanks", 900.0, Some(100.0), 0));
        // one alignment for the whole block: its first line's (the later line said "right")
        assert_eq!(t.blocks.len(), 1);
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
