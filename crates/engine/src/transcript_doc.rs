//! A transcript as a document to hand on: plain text, Rich Text Format, and Word's `.doc` and `.docx`.
//!
//! The same paragraphs (a speaker, where it starts and what was said) go to every format:
//! - `.txt`: UTF-8 with Windows line ends,
//! - `.rtf`: Rich Text Format 1.9, which Word, Pages, LibreOffice and WordPad open,
//! - `.doc`: the same Rich Text content under Word's own extension, which Word opens as a Word document
//!   (a binary `.doc` is a format of its own that nothing else here needs),
//! - `.docx`: an Office Open XML package (a zip of a few XML parts) with a title, a heading line for each speaker and
//!   a paragraph of text.

use std::fmt::Write as _;

/// Where the document goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocFormat {
    Txt,
    Rtf,
    /// Rich Text content in a file Word opens as `.doc`.
    Doc,
    Docx,
}

impl DocFormat {
    #[cfg(test)]
    pub(crate) const ALL: [DocFormat; 4] = [DocFormat::Docx, DocFormat::Doc, DocFormat::Rtf, DocFormat::Txt];

    pub(crate) fn from_name(name: &str) -> Option<DocFormat> {
        match name.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "txt" | "text" => Some(DocFormat::Txt),
            "rtf" => Some(DocFormat::Rtf),
            "doc" => Some(DocFormat::Doc),
            "docx" => Some(DocFormat::Docx),
            _ => None,
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        match self {
            DocFormat::Txt => "txt",
            DocFormat::Rtf => "rtf",
            DocFormat::Doc => "doc",
            DocFormat::Docx => "docx",
        }
    }
}

/// One paragraph of the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Para {
    pub(crate) speaker: Option<String>,
    /// Where it starts (a timecode), if shown.
    pub(crate) time: Option<String>,
    pub(crate) text: String,
}

impl Para {
    /// The line above the text: `Speaker  00:00:12:05`, or none when it has neither.
    fn heading(&self) -> Option<String> {
        match (&self.speaker, &self.time) {
            (Some(s), Some(t)) => Some(format!("{s}  {t}")),
            (Some(s), None) => Some(s.clone()),
            (None, Some(t)) => Some(t.clone()),
            (None, None) => None,
        }
    }
}

/// The document as bytes.
pub(crate) fn write(format: DocFormat, title: &str, paras: &[Para]) -> Vec<u8> {
    match format {
        DocFormat::Txt => txt(title, paras).into_bytes(),
        DocFormat::Rtf | DocFormat::Doc => rtf(title, paras).into_bytes(),
        DocFormat::Docx => docx(title, paras),
    }
}

// ---- plain text

fn txt(title: &str, paras: &[Para]) -> String {
    let mut out = String::new();
    if !title.is_empty() {
        out.push_str(title);
        out.push_str("\r\n\r\n");
    }
    for p in paras {
        if let Some(h) = p.heading() {
            out.push_str(&h);
            out.push_str("\r\n");
        }
        out.push_str(&p.text);
        out.push_str("\r\n\r\n");
    }
    out
}

// ---- Rich Text Format

/// RTF-escape `s`: `\ { }` and everything outside ASCII (as `\uN?` with N a signed 16-bit unit, so a letter outside
/// the Basic Multilingual Plane goes as its two surrogates).
fn rtf_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\line "),
            '\r' => {}
            '\t' => out.push_str("\\tab "),
            c if (' '..='~').contains(&c) => out.push(c),
            c if c.is_control() => {}
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{}?", *u as i16);
                }
            }
        }
    }
}

fn rtf(title: &str, paras: &[Para]) -> String {
    let mut out = String::from(
        "{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1\\deflang1033{\\fonttbl{\\f0\\fswiss\\fcharset0 Calibri;}}{\\colortbl;\\red110\\green110\\blue110;}\\viewkind4\n",
    );
    if !title.is_empty() {
        out.push_str("\\pard\\sa240\\f0\\b\\fs36 ");
        rtf_escape(title, &mut out);
        out.push_str("\\b0\\fs22\\par\n");
    }
    for p in paras {
        if p.speaker.is_some() || p.time.is_some() {
            out.push_str("\\pard\\keepn\\sb120\\sa40\\f0\\fs20 ");
            if let Some(s) = &p.speaker {
                out.push_str("\\b ");
                rtf_escape(s, &mut out);
                out.push_str("\\b0 ");
            }
            if let Some(t) = &p.time {
                if p.speaker.is_some() {
                    out.push_str("  ");
                }
                out.push_str("\\cf1 ");
                rtf_escape(t, &mut out);
                out.push_str("\\cf0 ");
            }
            out.push_str("\\par\n");
        }
        out.push_str("\\pard\\sa200\\f0\\fs22 ");
        rtf_escape(&p.text, &mut out);
        out.push_str("\\par\n");
    }
    out.push('}');
    out
}

// ---- Office Open XML

fn xml_escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML 1.0 cannot carry most control characters at all
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
}

fn run(text: &str, props: &str, out: &mut String) {
    out.push_str("<w:r>");
    if !props.is_empty() {
        let _ = write!(out, "<w:rPr>{props}</w:rPr>");
    }
    out.push_str("<w:t xml:space=\"preserve\">");
    xml_escape(text, out);
    out.push_str("</w:t></w:r>");
}

fn document_xml(title: &str, paras: &[Para]) -> String {
    let mut b = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>",
    );
    if !title.is_empty() {
        b.push_str("<w:p><w:pPr><w:pStyle w:val=\"Title\"/></w:pPr>");
        run(title, "", &mut b);
        b.push_str("</w:p>");
    }
    for p in paras {
        if p.speaker.is_some() || p.time.is_some() {
            b.push_str("<w:p><w:pPr><w:pStyle w:val=\"Speaker\"/></w:pPr>");
            if let Some(s) = &p.speaker {
                run(s, "<w:b/>", &mut b);
            }
            if let Some(t) = &p.time {
                let text = if p.speaker.is_some() { format!("  {t}") } else { t.clone() };
                run(&text, "<w:color w:val=\"6E6E6E\"/>", &mut b);
            }
            b.push_str("</w:p>");
        }
        b.push_str("<w:p>");
        run(&p.text, "", &mut b);
        b.push_str("</w:p>");
    }
    b.push_str("<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>");
    b
}

const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>";

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>";

const DOCUMENT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>";

const STYLES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"en-US\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"200\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style><w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"240\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"36\"/><w:szCs w:val=\"36\"/></w:rPr></w:style><w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"Speaker\"><w:name w:val=\"Speaker\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"120\" w:after=\"40\"/></w:pPr><w:rPr><w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr></w:style></w:styles>";

fn core_xml(title: &str) -> String {
    let mut t = String::new();
    xml_escape(title, &mut t);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>{t}</dc:title><dc:creator>REK Video Clipper</dc:creator></cp:coreProperties>"
    )
}

fn docx(title: &str, paras: &[Para]) -> Vec<u8> {
    let document = document_xml(title, paras);
    let core = core_xml(title);
    zip_stored(&[
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", DOCUMENT_RELS.as_bytes()),
        ("word/styles.xml", STYLES.as_bytes()),
        ("docProps/core.xml", core.as_bytes()),
    ])
}

// ---- zip (entries stored, not compressed: a transcript is small and every reader takes it)

/// CRC-32 (IEEE) of `data`.
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    !data.iter().fold(!0u32, |c, b| table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8))
}

/// A zip archive holding `files` as they are.
fn zip_stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    // 1980-01-01 00:00, so that the same transcript is the same bytes
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = 0x0021;
    let mut out: Vec<u8> = Vec::new();
    let mut directory: Vec<u8> = Vec::new();
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let (size, name_len) = (data.len() as u32, name.len() as u16);
        // local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // flags: names are UTF-8
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // central directory entry
        directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        directory.extend_from_slice(&20u16.to_le_bytes()); // made by
        directory.extend_from_slice(&20u16.to_le_bytes()); // needed
        directory.extend_from_slice(&0x0800u16.to_le_bytes());
        directory.extend_from_slice(&0u16.to_le_bytes());
        directory.extend_from_slice(&DOS_TIME.to_le_bytes());
        directory.extend_from_slice(&DOS_DATE.to_le_bytes());
        directory.extend_from_slice(&crc.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&name_len.to_le_bytes());
        directory.extend_from_slice(&0u16.to_le_bytes()); // extra
        directory.extend_from_slice(&0u16.to_le_bytes()); // comment
        directory.extend_from_slice(&0u16.to_le_bytes()); // disk
        directory.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        directory.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let (start, count) = (out.len() as u32, files.len() as u16);
    out.extend_from_slice(&directory);
    // end of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Para> {
        vec![
            Para { speaker: Some("Pastor Dan".into()), time: Some("00:00:01:00".into()), text: "Good morning & welcome <everyone>.".into() },
            Para { speaker: None, time: Some("00:00:09:12".into()), text: "Café – “quoted” 😀 {braces} back\\slash".into() },
            Para { speaker: Some("Ann".into()), time: None, text: "Amen.".into() },
            Para { speaker: None, time: None, text: "No heading.".into() },
        ]
    }

    #[test]
    fn crc32_is_the_standard_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn formats_are_found_by_name_and_extension() {
        for f in DocFormat::ALL {
            assert_eq!(DocFormat::from_name(f.extension()), Some(f));
        }
        assert_eq!(DocFormat::from_name(".DOCX"), Some(DocFormat::Docx));
        assert_eq!(DocFormat::from_name("pdf"), None);
    }

    #[test]
    fn plain_text_has_a_heading_line_for_each_paragraph_that_has_one() {
        let t = String::from_utf8(write(DocFormat::Txt, "Sunday", &sample())).unwrap();
        assert_eq!(
            t,
            "Sunday\r\n\r\nPastor Dan  00:00:01:00\r\nGood morning & welcome <everyone>.\r\n\r\n00:00:09:12\r\nCafé – “quoted” 😀 {braces} back\\slash\r\n\r\nAnn\r\nAmen.\r\n\r\nNo heading.\r\n\r\n"
        );
    }

    #[test]
    fn rtf_is_ascii_and_balanced_and_escapes_what_it_must() {
        let r = String::from_utf8(write(DocFormat::Rtf, "Sunday", &sample())).unwrap();
        assert!(r.is_ascii(), "every non-ASCII letter goes as an escape");
        assert!(r.starts_with("{\\rtf1"));
        assert!(r.contains("Caf\\u233?"), "e acute: {r}");
        assert!(r.contains("\\u-10179?\\u-8704?"), "the emoji as its surrogate pair: {r}");
        assert!(r.contains("\\{braces\\}") && r.contains("back\\\\slash"));
        // braces balance (an escaped one does not count)
        let (mut depth, mut prev_backslashes) = (0i32, 0usize);
        for c in r.chars() {
            match c {
                '{' if prev_backslashes % 2 == 0 => depth += 1,
                '}' if prev_backslashes % 2 == 0 => depth -= 1,
                _ => {}
            }
            prev_backslashes = if c == '\\' { prev_backslashes + 1 } else { 0 };
            assert!(depth >= 0);
        }
        assert_eq!(depth, 0, "{r}");
        assert_eq!(write(DocFormat::Doc, "Sunday", &sample()), write(DocFormat::Rtf, "Sunday", &sample()));
    }

    /// Read the parts back out of a stored zip (the reader a test needs, not the one an app does).
    fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        let end = bytes.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50);
        let (count, mut at) = (u16_at(end + 10), u32_at(end + 16) as usize);
        let mut out = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(at), 0x0201_4b50);
            let (crc, size, name_len, extra, comment, local) =
                (u32_at(at + 16), u32_at(at + 24) as usize, u16_at(at + 28), u16_at(at + 30), u16_at(at + 32), u32_at(at + 42) as usize);
            let name = String::from_utf8(bytes[at + 46..at + 46 + name_len].to_vec()).unwrap();
            assert_eq!(u32_at(local), 0x0403_4b50);
            let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            let data = bytes[data_at..data_at + size].to_vec();
            assert_eq!(crc32(&data), crc, "{name}");
            out.push((name, data));
            at += 46 + name_len + extra + comment;
        }
        out
    }

    #[test]
    fn docx_is_a_zip_of_well_formed_parts_with_the_text_in_it() {
        let bytes = write(DocFormat::Docx, "Sunday & more", &sample());
        let parts = unzip(&bytes);
        let names: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["[Content_Types].xml", "_rels/.rels", "word/document.xml", "word/_rels/document.xml.rels", "word/styles.xml", "docProps/core.xml"]);
        let document = String::from_utf8(parts[2].1.clone()).unwrap();
        assert!(document.contains("Good morning &amp; welcome &lt;everyone&gt;."), "{document}");
        assert!(document.contains("Café – “quoted” 😀 {braces} back\\slash"));
        assert!(document.contains("Sunday &amp; more") && document.contains("w:val=\"Title\""));
        // every part is XML with matching tags
        for (name, data) in &parts {
            let x = String::from_utf8(data.clone()).unwrap();
            assert!(x.starts_with("<?xml"), "{name}");
            let (mut depth, mut i) = (0i32, 0usize);
            let b = x.as_bytes();
            while i < b.len() {
                if b[i] == b'<' {
                    let close = x[i..].find('>').unwrap() + i;
                    let tag = &x[i..=close];
                    if tag.starts_with("<?") || tag.ends_with("/>") {
                    } else if tag.starts_with("</") {
                        depth -= 1;
                    } else {
                        depth += 1;
                    }
                    assert!(depth >= 0, "{name}");
                    i = close;
                }
                i += 1;
            }
            assert_eq!(depth, 0, "{name} is balanced");
        }
        // the same transcript is the same bytes
        assert_eq!(bytes, write(DocFormat::Docx, "Sunday & more", &sample()));
    }

    #[test]
    fn an_empty_transcript_still_makes_a_document() {
        for f in [DocFormat::Docx, DocFormat::Doc, DocFormat::Rtf] {
            assert!(!write(f, "", &[]).is_empty());
        }
        assert!(write(DocFormat::Txt, "", &[]).is_empty());
        assert_eq!(unzip(&write(DocFormat::Docx, "", &[])).len(), 6);
    }
}
