//! Premiere Pro project (`.prproj`) import.

use filmcraft_interchange::{Format, detect, import};
use filmcraft_project::{AudioChannels, ItemId, ItemKind, SILENT_CHANNEL, TrackKind, find_effect};

/// A Premiere project file of the shape Premiere writes (gzip around the XML), cut down to a bin with
/// one media file, a sequence with a video clip (sped up, with Motion and Lumetri), its audio, an
/// adjustment layer and a dissolve.
fn gzip_stored(text: &str) -> Vec<u8> {
    // a gzip member holding stored (uncompressed) DEFLATE blocks
    let data = text.as_bytes();
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
    let mut chunks = data.chunks(60_000).peekable();
    if chunks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(c) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        out.extend_from_slice(&(c.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        out.extend_from_slice(c);
    }
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

#[test]
fn a_project_file_is_recognised_by_extension_and_text() {
    let packed = gzip_stored("<PremiereData Version=\"3\"/>");
    assert_eq!(detect(&packed, Some("prproj")), Some(Format::Prproj));
    assert_eq!(detect(&packed, Some("xml")), None);
    assert_eq!(detect(b"<?xml version=\"1.0\"?>\n<PremiereData Version=\"3\">", Some("prproj")), Some(Format::Prproj));
    assert_eq!(Format::from_extension("PRPROJ"), Some(Format::Prproj));
    assert!(!Format::Prproj.can_export());
}

#[test]
fn a_damaged_project_file_is_an_error() {
    assert!(import(b"\x1f\x8b\x08\x00garbage", Format::Prproj, None).is_err());
    assert!(import(b"<xmeml/>", Format::Prproj, None).is_err());
    assert!(import(&gzip_stored("<PremiereData Version=\"3\"/>"), Format::Prproj, None).is_err());
}

/// The user's real project, read-only (it names media on a master drive that this never opens).
#[test]
#[ignore = "reads a local file"]
fn real_project_overview() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let t = std::time::Instant::now();
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    println!("imported in {:?}", t.elapsed());
    for (i, s) in imp.sequences.iter().enumerate() {
        let item = imp.project.item(*s).unwrap();
        let seq = imp.project.sequence(*s).unwrap();
        let (v, a): (usize, usize) = (seq.video_tracks.iter().map(|t| t.items.len()).sum(), seq.audio_tracks.iter().map(|t| t.items.len()).sum());
        let tr: usize = seq.video_tracks.iter().chain(&seq.audio_tracks).map(|t| t.transitions.len()).sum();
        println!(
            "seq {i}: {} {}x{} {} fps; V tracks {} ({v} clips) A tracks {} ({a} clips) transitions {tr} markers {}",
            item.name,
            seq.settings.width,
            seq.settings.height,
            seq.settings.frame_rate.as_f64(),
            seq.video_tracks.len(),
            seq.audio_tracks.len(),
            seq.markers.len()
        );
    }
    let (mut files, mut generators, mut adjustments, mut seqs) = (0, 0, 0, 0);
    for it in imp.project.items.values() {
        match &it.kind {
            ItemKind::Media(m) if matches!(m.media, filmcraft_project::MediaRef::File { .. }) => files += 1,
            ItemKind::Media(_) => generators += 1,
            ItemKind::AdjustmentLayer { .. } => adjustments += 1,
            ItemKind::Sequence(_) => seqs += 1,
            _ => {}
        }
    }
    println!("items: {files} files, {generators} generators, {adjustments} adjustment layers, {seqs} sequences");
    let main = imp.sequences.first().and_then(|s| imp.project.sequence(*s)).unwrap();
    let mut speeds = 0;
    let mut effects: std::collections::BTreeMap<String, usize> = Default::default();
    for t in main.video_tracks.iter().chain(&main.audio_tracks) {
        for c in &t.items {
            speeds += usize::from((c.speed - 1.0).abs() > 1e-9);
            for e in &c.effects {
                *effects.entry(e.effect.clone()).or_default() += 1;
            }
        }
    }
    println!("main sequence: {speeds} clips with a changed speed; effects {effects:?}");
    println!("report:");
    for e in &report.entries {
        println!("  {} (x{})", e.message, e.count);
    }
    let _ = TrackKind::Video;
}

/// The same edit exported by Premiere as XML (read-only): the two imports should agree clip by clip.
#[test]
#[ignore = "reads local files"]
fn real_project_agrees_with_its_xml_export() {
    use std::collections::HashMap;
    let dir = r"G:\REK Video Clipper Test\Project Files";
    let Ok(pr) = std::fs::read(format!(r"{dir}\Survivors test Edit.prproj")) else { return };
    let Ok(xml) = std::fs::read(format!(r"{dir}\The Survivors 9th Edit (Sins of the Father) (2026 Anthology Version).xml")) else { return };
    let (a, _) = import(&pr, Format::Prproj, None).unwrap();
    let (b, _) = import(&xml, Format::Fcp7Xml, None).unwrap();
    let sa = a.project.sequence(a.sequences[1]).unwrap();
    let sb = b.project.sequence(b.sequences[0]).unwrap();
    for kind in [TrackKind::Video, TrackKind::Audio] {
        let key = |p: &filmcraft_project::Project, c: &filmcraft_project::TrackItem| {
            (c.name.clone(), c.start.0 / 1_000_000, p.item(c.item).map(|i| i.name.clone()).unwrap_or_default())
        };
        let mut theirs: HashMap<(String, i64, String), Vec<&filmcraft_project::TrackItem>> = HashMap::new();
        for t in sb.tracks(kind) {
            for c in &t.items {
                theirs.entry(key(&b.project, c)).or_default().push(c);
            }
        }
        let (mut total, mut found, mut same_len, mut same_in, mut same_speed) = (0, 0, 0, 0, 0);
        let mut shown = 0;
        for t in sa.tracks(kind) {
            for c in &t.items {
                total += 1;
                let Some(o) = theirs.get(&key(&a.project, c)).and_then(|v| v.first()) else {
                    if shown < 6 {
                        println!("{kind:?} only in prproj: {} @ {}", c.name, c.start.0 as f64 / 254_016_000_000.0);
                        shown += 1;
                    }
                    continue;
                };
                found += 1;
                if ((c.duration.0 - o.duration.0).abs() >= 100_000_000
                    || (c.source_in.0 - o.source_in.0).abs() >= 100_000_000
                    || (c.speed - o.speed).abs() >= 1e-3)
                    && shown < 14
                {
                    shown += 1;
                    let f = |x: i64| x as f64 / 254_016_000_000.0;
                    println!(
                        "{kind:?} DIFF {} @ {:.3}: len {:.3}/{:.3} in {:.3}/{:.3} speed {}/{}",
                        c.name,
                        f(c.start.0),
                        f(c.duration.0),
                        f(o.duration.0),
                        f(c.source_in.0),
                        f(o.source_in.0),
                        c.speed,
                        o.speed
                    );
                }
                same_len += usize::from((c.duration.0 - o.duration.0).abs() < 100_000_000);
                same_in += usize::from((c.source_in.0 - o.source_in.0).abs() < 100_000_000);
                same_speed += usize::from((c.speed - o.speed).abs() < 1e-3);
            }
        }
        let theirs_total: usize = sb.tracks(kind).iter().map(|t| t.items.len()).sum();
        println!("{kind:?}: prproj {total}, xml {theirs_total}, matched {found}; same length {same_len}, same source in {same_in}, same speed {same_speed}");
    }
}

#[test]
#[ignore = "reads local files"]
fn real_project_first_clips() {
    let dir = r"G:\REK Video Clipper Test\Project Files";
    let Ok(pr) = std::fs::read(format!(r"{dir}\Survivors test Edit.prproj")) else { return };
    let Ok(xml) = std::fs::read(format!(r"{dir}\The Survivors 9th Edit (Sins of the Father) (2026 Anthology Version).xml")) else { return };
    for (label, bytes, fmt) in [("prproj", pr, Format::Prproj), ("xml", xml, Format::Fcp7Xml)] {
        let (imp, _) = import(&bytes, fmt, None).unwrap();
        for (si, s) in imp.sequences.iter().enumerate().take(2) {
            let seq = imp.project.sequence(*s).unwrap();
            println!(
                "{label} seq {si} {}: V {} A {}",
                imp.project.item(*s).unwrap().name,
                seq.video_tracks.iter().map(|t| t.items.len()).sum::<usize>(),
                seq.audio_tracks.iter().map(|t| t.items.len()).sum::<usize>()
            );
            for (ti, t) in seq.video_tracks.iter().enumerate().take(3) {
                println!("  V{} {} clips", ti + 1, t.items.len());
                for c in t.items.iter().take(4) {
                    println!(
                        "    {} @ {:.3}s len {:.3}s in {:.3}s speed {}",
                        c.name,
                        c.start.0 as f64 / 254_016_000_000.0,
                        c.duration.0 as f64 / 254_016_000_000.0,
                        c.source_in.0 as f64 / 254_016_000_000.0,
                        c.speed
                    );
                }
            }
        }
    }
}

const MINI: &str = include_str!("../fixtures/mini.prproj.xml");
const SEC: i64 = 254_016_000_000;

fn float(ti: &filmcraft_project::TrackItem, effect: &str, param: &str) -> f64 {
    match ti.effect(effect).and_then(|e| e.params.get(param)).map(|p| &p.value) {
        Some(filmcraft_project::ParamValue::Float(f)) => *f,
        other => panic!("{effect}.{param} is {other:?}"),
    }
}

#[test]
fn a_project_comes_in_with_its_bins_media_and_sequence() {
    for bytes in [MINI.as_bytes().to_vec(), gzip_stored(MINI)] {
        let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
        // the bin and the media file in it, with what the stream objects say about it
        let media = imp.project.items.values().find(|i| i.name == "shot.mp4").expect("the media file");
        let ItemKind::Media(m) = &media.kind else { panic!("not media") };
        assert!(matches!(&m.media, filmcraft_project::MediaRef::File { path } if path == r"Q:\Nowhere\shot.mp4"));
        let v = m.info.video.as_ref().unwrap();
        assert_eq!((v.width, v.height), (1920, 1080));
        assert_eq!((v.frame_rate.num, v.frame_rate.den), (30_000, 1_001));
        let a = m.info.audio().unwrap();
        assert_eq!((a.sample_rate, a.channels), (48_000, 2));
        assert_eq!(imp.project.root.parent_of(media.id).and_then(|b| imp.project.root.find_bin(b)).map(|b| b.name.as_str()), Some("Footage"));
        // the sequence
        assert_eq!(imp.sequences.len(), 1);
        let seq = imp.project.sequence(imp.sequences[0]).unwrap();
        assert_eq!((seq.settings.width, seq.settings.height, seq.settings.sample_rate), (1920, 1080, 48_000));
        assert_eq!(seq.settings.frame_rate, v.frame_rate);
        assert_eq!((seq.video_tracks.len(), seq.audio_tracks.len()), (2, 1));
        assert!(seq.video_tracks[1].locked && !seq.video_tracks[0].locked, "track locks");
        assert!(!seq.audio_tracks[0].enabled, "a muted track");
        assert_eq!(seq.markers.len(), 1);
        assert_eq!(seq.markers[0].start.0, 5 * SEC);
        assert!(!report.has_warnings() || !report.mentions("Black Video"), "{report}");
    }
}

#[test]
fn a_clip_keeps_its_source_range_speed_and_effects() {
    let (imp, _) = import(MINI.as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let v1 = &seq.video_tracks[0].items;
    assert_eq!(v1.len(), 2);
    let a = &v1[0];
    // 20 s of the file from 2 s, played at twice the speed in the 10 s it occupies
    assert_eq!((a.start.0, a.duration.0, a.source_in.0), (0, 10 * SEC, 2 * SEC));
    assert_eq!(a.speed, 2.0);
    assert_eq!(a.label, filmcraft_project::Label::Cerulean);
    // Motion: Scale 150 %, Position a quarter of the way across the frame
    assert_eq!(float(a, "motion", "scale"), 150.0);
    let pos = a.effect("motion").and_then(|e| e.params.get("position")).and_then(|p| p.value.as_vec2()).unwrap();
    assert_eq!((pos.x, pos.y), (480.0, 540.0));
    // Opacity fades out over 10 s
    let o = a.effect("opacity").and_then(|e| e.params.get("opacity")).unwrap();
    assert_eq!(o.keyframes.len(), 2);
    assert_eq!(o.keyframes[1].time.0, 10 * SEC);
    // the second clip is untouched
    assert_eq!((v1[1].start.0, v1[1].duration.0, v1[1].source_in.0, v1[1].speed), (10 * SEC, 10 * SEC, 0, 1.0));
    assert!(
        v1[1].effect("motion").is_some_and(|e| e.params.get("scale").is_some_and(|p| matches!(p.value, filmcraft_project::ParamValue::Float(f) if f == 100.0)))
    );
}

#[test]
fn an_adjustment_layer_is_one_of_ours_and_keeps_its_grade() {
    let (imp, report) = import(MINI.as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let layer = &seq.video_tracks[1].items[0];
    assert!(matches!(imp.project.item(layer.item).map(|i| &i.kind), Some(ItemKind::AdjustmentLayer { width: 1920, height: 1080, .. })));
    assert_eq!((layer.start.0, layer.duration.0, layer.source_in.0), (5 * SEC, 10 * SEC, 0));
    let lum = layer.effect("lumetri").expect("Lumetri Color became Color Grading");
    assert_eq!(lum.params.get("temperature").map(|p| &p.value), Some(&filmcraft_project::ParamValue::Float(30.0)));
    assert_eq!(lum.params.get("exposure").map(|p| &p.value), Some(&filmcraft_project::ParamValue::Float(0.5)));
    assert_eq!(lum.params.get("basic_on").map(|p| &p.value), Some(&filmcraft_project::ParamValue::Bool(true)));
    assert!(imp.project.items.values().all(|i| !matches!(&i.kind, ItemKind::Media(m) if m.offline)), "no placeholder media for it");
    assert!(!report.mentions("Lumetri curves"), "curves are read now, and this project has none to complain about: {report}");
}

#[test]
fn transitions_links_and_audio_levels_come_across() {
    let (imp, _) = import(MINI.as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let v1 = &seq.video_tracks[0];
    assert_eq!(v1.transitions.len(), 1);
    let t = &v1.transitions[0];
    assert_eq!((t.start.0, t.duration.0), (2_413_152_000_000, 254_016_000_000));
    assert_eq!(t.align, filmcraft_project::TransitionAlign::CenterAtCut);
    assert_eq!((t.from, t.to), (Some(v1.items[0].id), Some(v1.items[1].id)));
    // the picture and its sound are linked
    let sound = &seq.audio_tracks[0].items[0];
    assert!(v1.items[0].link.is_some() && v1.items[0].link == sound.link);
    assert!(v1.items[1].link.is_none());
    // the master clip gain and the Volume level (both half amplitude: -6 dB)
    assert!((sound.gain_db + 6.0206).abs() < 1e-3, "{}", sound.gain_db);
    assert!((float(sound, "volume", "level") + 6.0206).abs() < 1e-3);
    assert_eq!((sound.speed, sound.source_in.0), (2.0, 2 * SEC));
}

#[test]
fn a_project_with_no_sequences_still_imports_its_media() {
    let only_media = MINI.replace("<Item Index=\"1\" ObjectURef=\"cpi-seq\"/>", "");
    let (imp, _) = import(only_media.as_bytes(), Format::Prproj, None).unwrap();
    assert!(imp.sequences.is_empty());
    assert!(imp.project.items.values().any(|i| i.name == "shot.mp4"));
}

#[test]
fn hostile_project_files_never_panic() {
    // references that point nowhere, loops, and numbers that are not numbers
    let cases = [
        MINI.replace("ObjectURef=\"mc-shot\"", "ObjectURef=\"missing\""),
        MINI.replace("<Second ObjectRef=\"40\"/>", "<Second ObjectRef=\"999\"/>"),
        MINI.replace("<Start>0</Start>", "<Start>x</Start>"),
        MINI.replace("<End>2540160000000</End>", "<End>-5</End>"),
        MINI.replace("<PlaybackSpeed>2</PlaybackSpeed>", "<PlaybackSpeed>NaN</PlaybackSpeed>"),
        MINI.replace("<FrameRate>8475667200</FrameRate>", "<FrameRate>0</FrameRate>"),
        MINI.replace("<FrameRect>0,0,1920,1080</FrameRect>", "<FrameRect>0,0,-1,99999999999</FrameRect>"),
        MINI.replace("<Item Index=\"0\" ObjectURef=\"cpi-shot\"/>", "<Item Index=\"0\" ObjectURef=\"bin1\"/>"),
        MINI.replace("<Sequence ObjectURef=\"seq1\"/>", "<Sequence ObjectURef=\"mc-seq\"/>"),
        MINI.replace("0.25:0.5", "a:b"),
        MINI.replace("2540160000000,0.,0", "9223372036854775807,0.,0"),
    ];
    for c in cases {
        let _ = import(c.as_bytes(), Format::Prproj, None);
    }
    // every truncation of the document
    for n in (0..MINI.len()).step_by(97) {
        let _ = import(&MINI.as_bytes()[..n], Format::Prproj, None);
    }
}

#[test]
#[ignore = "reads a local file"]
fn real_project_titles() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for s in &imp.sequences {
        let seq = imp.project.sequence(*s).unwrap();
        for t in &seq.video_tracks {
            for c in &t.items {
                if !matches!(imp.project.item(c.item).map(|i| &i.kind), Some(ItemKind::Graphic { .. })) {
                    continue;
                }
                for e in c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)) {
                    let get = |k: &str| e.params.get(k).map(|p| format!("{:?}", p.value)).unwrap_or_default();
                    let line = format!(
                        "{} | font {} {} | size {} | align {} | pos {} | fill {}",
                        get("text"),
                        get("font"),
                        get("style"),
                        get("size"),
                        get("align"),
                        get("position"),
                        get("fill_color")
                    );
                    if seen.insert(line.clone()) {
                        println!(
                            "TITLE {line} | stroke {} {} {} | shadow {} {} {}",
                            get("stroke"),
                            get("stroke_width"),
                            get("stroke_color"),
                            get("shadow"),
                            get("shadow_opacity"),
                            get("shadow_distance")
                        );
                    }
                }
            }
        }
    }
    println!("title report: {:?}", report.entries.iter().filter(|e| e.message.contains("title")).map(|e| e.message.clone()).collect::<Vec<_>>());
}

#[test]
#[ignore = "reads a local file"]
fn real_project_bins() {
    let path = r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj";
    let Ok(bytes) = std::fs::read(path) else { return };
    let (imp, _) = import(&bytes, Format::Prproj, None).unwrap();
    let root = &imp.project.root;
    fn walk(b: &filmcraft_project::Bin, depth: usize, out: &mut Vec<String>) {
        let items = b.children.iter().filter(|c| matches!(c, filmcraft_project::BinEntry::Item(_))).count();
        let bins = b.children.len() - items;
        out.push(format!("{}{} ({items} items, {bins} bins)", "  ".repeat(depth), b.name));
        if depth < 1 {
            for c in &b.children {
                if let filmcraft_project::BinEntry::Bin(c) = c {
                    walk(c, depth + 1, out);
                }
            }
        }
    }
    let mut lines = Vec::new();
    walk(root, 0, &mut lines);
    println!("BINS {}", lines.join(" | "));
    println!("total items {}", imp.project.items.len());
}

#[test]
#[ignore = "reads a local file"]
fn real_project_rolls() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Title Import test.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    for s in &imp.sequences {
        for t in &imp.project.sequence(*s).unwrap().video_tracks {
            for c in &t.items {
                if !matches!(imp.project.item(c.item).map(|i| &i.kind), Some(ItemKind::Graphic { .. })) {
                    continue;
                }
                let layers: Vec<_> = c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).collect();
                let Some(roll) = c.graphic.as_ref().map(|g| g.roll.clone()).filter(|r| r.mode == filmcraft_project::graphic_design::RollMode::Roll) else {
                    continue;
                };
                let moving = layers.len();
                assert_eq!(c.source_in, filmcraft_time::Tick::ZERO, "a title is a graphic: its layers animate in clip time");
                let e = layers[0];
                let get = |k: &str| e.params.get(k).map(|p| format!("{:?}", p.value)).unwrap_or_default();
                let kf = e
                    .params
                    .get("position")
                    .map(|p| p.keyframes.iter().map(|k| format!("{:.1}s {:?}", k.time.seconds(), k.value)).collect::<Vec<_>>().join(" -> "))
                    .unwrap_or_default();
                println!(
                    "ROLL clip {:.1}s: {} layers (roll {roll:?}, {moving} static); first: size {} leading {} font {} {} | {kf}",
                    c.duration.seconds(),
                    layers.len(),
                    get("size"),
                    get("leading"),
                    get("font"),
                    get("font_style")
                );
            }
        }
    }
    println!(
        "report: {:?}",
        report.entries.iter().filter(|e| e.message.contains("title") || e.message.contains("roll")).map(|e| e.message.clone()).collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "reads a local file"]
fn real_project_title_motion() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Title Import test.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, _) = import(&bytes, Format::Prproj, None).unwrap();
    for s in &imp.sequences {
        let seq = imp.project.sequence(*s).unwrap();
        for t in &seq.video_tracks {
            for c in &t.items {
                if !matches!(imp.project.item(c.item).map(|i| &i.kind), Some(ItemKind::Graphic { .. })) {
                    continue;
                }
                let m = |e: &str, k: &str| c.effect(e).and_then(|x| x.params.get(k)).map(|p| format!("{:?}", p.value)).unwrap_or("-".into());
                let keys = c
                    .effect("motion")
                    .and_then(|x| x.params.get("scale"))
                    .map(|p| p.keyframes.iter().map(|k| format!("{:.3}s {:?}", k.time.seconds(), k.value)).collect::<Vec<_>>().join(" -> "))
                    .unwrap_or_default();
                println!(
                    "TM {} @{:.1}s len {:.3}s: pos {} scale {} [{keys}] rot {} opacity {} | effects {:?}",
                    c.name,
                    c.start.seconds(),
                    c.duration.seconds(),
                    m("motion", "position"),
                    m("motion", "scale"),
                    m("motion", "rotation"),
                    m("opacity", "opacity"),
                    c.effects.iter().map(|e| e.effect.as_str()).collect::<Vec<_>>()
                );
            }
        }
    }
}

/// Lumetri curves and wheels from a real project (Premiere's binary parameters): which clips got them.
#[test]
#[ignore = "reads a local file"]
fn real_project_lumetri_curves_and_wheels() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    println!("LUM warnings: {:?}", report.warnings().filter(|w| format!("{w:?}").contains("Lumetri")).collect::<Vec<_>>());
    let (mut graded, mut curves, mut wheels) = (0, 0, 0);
    for s in &imp.sequences {
        let Some(seq) = imp.project.sequence(*s) else { continue };
        for t in &seq.video_tracks {
            for c in &t.items {
                for e in c.effects.iter().filter(|e| e.effect == "lumetri") {
                    graded += 1;
                    let changed = |ids: &[&str]| {
                        ids.iter().any(|id| e.params.get(*id).is_some_and(|p| p.value != find_effect("lumetri").unwrap().instance().params[*id].value))
                    };
                    curves += usize::from(changed(&["curve_luma", "curve_red", "curve_green", "curve_blue", "hue_vs_sat"]));
                    wheels += usize::from(changed(&[
                        "wheel_shadows",
                        "wheel_midtones",
                        "wheel_highlights",
                        "wheel_shadows_l",
                        "wheel_midtones_l",
                        "wheel_highlights_l",
                    ]));
                    if wheels == 1 && changed(&["wheel_shadows", "wheel_midtones", "wheel_highlights"]) {
                        println!(
                            "LUM wheels {} {:?} {:?} {:?}",
                            c.name, e.params["wheel_shadows"].value, e.params["wheel_midtones"].value, e.params["wheel_highlights"].value
                        );
                    }
                }
            }
        }
    }
    println!("LUM {graded} Lumetri effects, {curves} with curves, {wheels} with wheels");
}

/// base64 of `bytes` (the encoding of Premiere's binary parameters).
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

type Corner = ([f32; 2], [f32; 2], [f32; 2]);

/// A mask path blob as Premiere writes it: `(vertex, incoming handle, outgoing handle)` as fractions of the picture.
fn mask_blob(vertices: &[Corner]) -> String {
    let mut b = b"2cin".to_vec();
    for v in [2u32, 0, vertices.len() as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for (v, i, o) in vertices {
        b.extend_from_slice(&u32::from(!(v == i && v == o)).to_le_bytes());
        for f in [v[0], v[1], i[0], i[1], o[0], o[1]] {
            b.extend_from_slice(&f.to_le_bytes());
        }
        b.extend_from_slice(&1u32.to_le_bytes());
    }
    base64(&b)
}

/// A square of corners from `a` to `b` (fractions of the picture).
fn square(a: f32, b: f32) -> String {
    let c = |x: f32, y: f32| ([x, y], [x, y], [x, y]);
    mask_blob(&[c(a, a), c(b, a), c(b, b), c(a, b)])
}

/// The mini project with a mask (feathered 40 px, inverted) on the first clip's Opacity, its path keyed at the start and 10 s in.
fn with_mask(bypass_mask: bool, first: &str, second: &str) -> String {
    let sub = format!(
        r#"	<VideoFilterComponent ObjectID="900" ClassID="d10da199-beea-4dd1-b941-ed3a78766d50" Version="8">
		<Component Version="6"><Params Version="1">
			<Param Index="7" ObjectRef="907"/><Param Index="8" ObjectRef="908"/><Param Index="9" ObjectRef="909"/><Param Index="10" ObjectRef="910"/><Param Index="11" ObjectRef="911"/>
		</Params><ID>0</ID><DisplayName>Mask</DisplayName><InstanceName>1</InstanceName><Bypass>{bypass_mask}</Bypass><Intrinsic>false</Intrinsic></Component>
		<MatchName>AE.ADBE AEMask</MatchName>
	</VideoFilterComponent>
	<ArbVideoComponentParam ObjectID="907" ClassID="313e54d4-6903-49ad-b0bf-8262cdd10f4e" Version="2"><Name>Mask Path</Name><ParameterControlType>22</ParameterControlType><StartKeyframePosition>-91445760000000000</StartKeyframePosition><Keyframes>0,{first};2540160000000,{second}</Keyframes><StartKeyframeValue Encoding="base64" BinaryHash="00000000-0000-0000-0000-000000000907">{first}</StartKeyframeValue><ParameterID>6</ParameterID></ArbVideoComponentParam>
	<VideoComponentParam ObjectID="908" ClassID="a4ff2d6e-7ac2-44f8-9d52-17d9ca50e542" Version="9"><Name>Mask Feather</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,40.,0,0,0,0,0,0</StartKeyframe><ParameterID>7</ParameterID></VideoComponentParam>
	<VideoComponentParam ObjectID="909" ClassID="a4ff2d6e-7ac2-44f8-9d52-17d9ca50e542" Version="9"><Name>Mask Opacity</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,80.,0,0,0,0,0,0</StartKeyframe><ParameterID>8</ParameterID></VideoComponentParam>
	<VideoComponentParam ObjectID="910" ClassID="a4ff2d6e-7ac2-44f8-9d52-17d9ca50e542" Version="9"><Name>Mask Expansion</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,-5.,0,0,0,0,0,0</StartKeyframe><ParameterID>9</ParameterID></VideoComponentParam>
	<VideoComponentParam ObjectID="911" ClassID="cc12343e-f113-4d3b-ae05-b287db77d461" Version="9"><IsTimeVarying>false</IsTimeVarying><ParameterControlType>4</ParameterControlType><StartKeyframe>-91445760000000000,true,0,0,0,0,0,0</StartKeyframe><ParameterID>10</ParameterID></VideoComponentParam>
"#
    );
    let sub_ref = "<SubComponents Version=\"1\"><SubComponent Index=\"0\" ObjectRef=\"900\"/></SubComponents>\n\t\t<MatchName>AE.ADBE Opacity</MatchName>";
    MINI.replacen("<MatchName>AE.ADBE Opacity</MatchName>", sub_ref, 1).replacen("</PremiereData>", &format!("{sub}</PremiereData>"), 1)
}

fn num(p: &filmcraft_project::Param) -> f64 {
    match p.value {
        filmcraft_project::ParamValue::Float(f) => f,
        _ => f64::NAN,
    }
}

#[test]
fn an_opacity_mask_comes_in_with_its_path_feather_opacity_expansion_and_inversion() {
    let (imp, report) = import(with_mask(false, &square(0.25, 0.75), &square(0.1, 0.9)).as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let opacity = seq.video_tracks[0].items[0].effect("opacity").expect("opacity");
    assert_eq!(opacity.masks.len(), 1, "{report}");
    let m = &opacity.masks[0];
    assert_eq!(m.name, "Mask (1)");
    assert!(m.inverted);
    assert_eq!(m.mode, filmcraft_project::MaskMode::Add);
    assert_eq!((num(&m.feather), num(&m.opacity), num(&m.expansion)), (40.0, 80.0, -5.0));
    // the clip is 1920x1080: the path is in its pixels, keyed at the start and 10 s in (the clip's own time)
    assert_eq!(m.path.keyframes.len(), 2);
    assert_eq!(m.path.keyframes[1].time.0, 10 * SEC);
    let at = |i: usize| match &m.path.keyframes[i].value {
        filmcraft_project::ParamValue::Path(p) => p.clone(),
        other => panic!("not a path: {other:?}"),
    };
    let (a, b) = (at(0), at(1));
    assert_eq!(a.vertices.len(), 4);
    assert_eq!((a.vertices[0].p.x, a.vertices[0].p.y), (480.0, 270.0));
    assert_eq!((a.vertices[2].p.x, a.vertices[2].p.y), (1440.0, 810.0));
    assert!((b.vertices[0].p.x - 192.0).abs() < 0.01 && (b.vertices[0].p.y - 108.0).abs() < 0.01, "{:?}", b.vertices[0]);
    assert!(a.vertices.iter().all(|v| v.is_corner()));
    // the other clip has no mask
    assert!(seq.video_tracks[0].items[1].effect("opacity").is_none_or(|e| e.masks.is_empty()));
    // and the opacity fade the clip already had survives
    assert_eq!(opacity.params.get("opacity").map(|p| p.keyframes.len()), Some(2));
}

#[test]
fn a_bypassed_mask_comes_in_switched_off_not_lost() {
    let (imp, _) = import(with_mask(true, &square(0.25, 0.75), &square(0.1, 0.9)).as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let m = &seq.video_tracks[0].items[0].effect("opacity").unwrap().masks[0];
    assert_eq!(m.mode, filmcraft_project::MaskMode::None);
    assert!(m.inverted, "its settings are kept for switching it back on");
}

#[test]
fn a_mask_whose_path_cannot_be_read_is_reported_and_left_off() {
    let junk = "bm90IGEgbWFzaw==";
    let (imp, report) = import(with_mask(false, junk, junk).as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    assert!(seq.video_tracks[0].items[0].effect("opacity").is_none_or(|e| e.masks.is_empty()));
    assert!(report.mentions("mask"), "{report}");
}

/// The masks of a real project: which clips have them, with what settings, and where their keys fall.
#[test]
#[ignore = "reads a local file"]
fn real_project_masks() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    println!("MASK report: {}", format!("{report}").lines().filter(|l| l.to_lowercase().contains("mask")).collect::<Vec<_>>().join(" / "));
    let mut n = 0;
    for s in &imp.sequences {
        let Some(seq) = imp.project.sequence(*s) else { continue };
        for t in &seq.video_tracks {
            for c in &t.items {
                for e in c.effects.iter().filter(|e| e.effect == "opacity") {
                    for m in &e.masks {
                        n += 1;
                        if let Ok(dir) = std::env::var("MASK_DUMP") {
                            let _ = std::fs::write(format!("{dir}/mask-{n}.json"), serde_json::to_string(m).unwrap_or_default());
                        }
                        let verts = match &m.path.value {
                            filmcraft_project::ParamValue::Path(p) => p.vertices.len(),
                            _ => 0,
                        };
                        let keys: Vec<f64> = m.path.keyframes.iter().map(|k| (k.time.seconds() * 1000.0).round() / 1000.0).collect();
                        println!(
                            "MASK clip '{}' [{:.2}s +{:.2}s in {:.2}s] {} feather {} opacity {} expansion {} inverted {} mode {:?} vertices {} keys {} at {:?}",
                            c.name,
                            c.start.seconds(),
                            c.duration.seconds(),
                            c.source_in.seconds(),
                            m.name,
                            num(&m.feather),
                            num(&m.opacity),
                            num(&m.expansion),
                            m.inverted,
                            m.mode,
                            verts,
                            m.path.keyframes.len(),
                            keys
                        );
                    }
                }
            }
        }
    }
    println!("MASK {n} masks");
}

/// The mini project with the 10 s clip at 10 s (object 15) retimed by `keys` (the `Keyframes` text of its remap curve).
fn with_remap(keys: &str) -> String {
    let obj = format!(
        "\t<TimeRemapping ObjectID=\"900\" ClassID=\"ace5148e-9c9b-40ed-9f82-64cb67308464\" Version=\"2\"><Keyframes ObjectRef=\"901\"/></TimeRemapping>\n\t<TimeComponentParam ObjectID=\"901\" ClassID=\"278ae1f9-ab7b-4dff-a53c-21029a399a9d\" Version=\"8\"><Name>Speed</Name><IsTimeVarying>true</IsTimeVarying><Keyframes>{keys}</Keyframes><ParameterID>-1</ParameterID></TimeComponentParam>\n"
    );
    MINI.replacen(
        "<Clip Version=\"18\"><Source ObjectRef=\"20\"/><InPoint>0</InPoint><OutPoint>2540160000000</OutPoint></Clip></VideoClip>\n",
        "<Clip Version=\"18\"><Source ObjectRef=\"20\"/><TimeRemapping ObjectRef=\"900\"/><InPoint>0</InPoint><OutPoint>2540160000000</OutPoint></Clip></VideoClip>\n",
        1,
    )
    .replacen("</PremiereData>", &format!("{obj}</PremiereData>"), 1)
}

/// A remap curve in Premiere's text: `(retimed seconds, media seconds, code)`.
fn curve(points: &[(f64, f64, i64)]) -> String {
    points.iter().map(|(u, s, c)| format!("{},{},{c},0,0,0,0,0;", (u * SEC as f64).round() as i64, s)).collect()
}

fn retimed_clip(imp: &filmcraft_interchange::Imported) -> filmcraft_project::TrackItem {
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    seq.video_tracks.iter().flat_map(|t| t.items.iter()).find(|i| i.start.0 == 10 * SEC && i.speed.is_finite()).expect("the clip at 10 s").clone()
}

#[test]
fn a_speed_ramp_comes_in_as_speed_keys_that_play_the_same_media() {
    // 100 % for 4 s, a 2 s ramp down to 50 %, then 50 % to 10 s: 4 + 1.5 + 2 = 7.5 s of the media
    let text = curve(&[(0.0, 0.0, 6), (4.0, 4.0, 7), (6.0, 5.5, 8), (10.0, 7.5, 6)]);
    let (imp, report) = import(with_remap(&text).as_bytes(), Format::Prproj, None).unwrap();
    assert!(report.mentions("speed keys"), "{report}");
    let c = retimed_clip(&imp);
    assert_eq!(c.source_in.0, 0);
    assert!((c.speed - 0.75).abs() < 1e-9, "the average speed: {}", c.speed);
    let speed = c.effect("time_remap").and_then(|e| e.params.get("speed")).expect("speed");
    assert_eq!(speed.keyframes.iter().map(|k| (k.time.0 as f64 / SEC as f64 * 1000.0).round() / 1000.0).collect::<Vec<_>>(), vec![0.0, 4.0, 5.5, 7.5]);
    let pct: Vec<f64> = speed
        .keyframes
        .iter()
        .map(|k| match k.value {
            filmcraft_project::ParamValue::Float(f) => (f * 10.0).round() / 10.0,
            _ => f64::NAN,
        })
        .collect();
    assert_eq!(pct, vec![100.0, 100.0, 50.0, 50.0]);
    // and the engine plays them the way the curve says: media 4 s at 4 s, 5.5 s at 6 s, 7.5 s at the end
    let at = |u: f64| c.source_time_at(filmcraft_time::Tick(10 * SEC + (u * SEC as f64) as i64)).0 as f64 / SEC as f64;
    assert!((at(4.0) - 4.0).abs() < 1e-3 && (at(6.0) - 5.5).abs() < 1e-3 && (at(9.999) - 7.4995).abs() < 1e-2, "{} {} {}", at(4.0), at(6.0), at(9.999));
    assert!((c.source_out().0 as f64 / SEC as f64 - 7.5).abs() < 1e-3);
}

#[test]
fn a_clip_that_starts_part_way_along_the_curve_starts_on_the_right_frame() {
    // the same curve, but the clip's in point is 1 s into it and its out point is the same length on
    let text = curve(&[(0.0, 0.0, 6), (4.0, 4.0, 7), (6.0, 5.5, 8), (10.0, 7.5, 6)]);
    let xml = with_remap(&text).replace(
        "<TimeRemapping ObjectRef=\"900\"/><InPoint>0</InPoint><OutPoint>2540160000000</OutPoint>",
        "<TimeRemapping ObjectRef=\"900\"/><InPoint>254016000000</InPoint><OutPoint>2794176000000</OutPoint>",
    );
    let (imp, _) = import(xml.as_bytes(), Format::Prproj, None).unwrap();
    let c = retimed_clip(&imp);
    assert!((c.source_in.0 as f64 / SEC as f64 - 1.0).abs() < 1e-6, "1 s into a 100 % stretch: {}", c.source_in.0 as f64 / SEC as f64);
}

#[test]
fn a_curve_with_a_freeze_keeps_the_average_speed_and_says_so() {
    let text = curve(&[(0.0, 0.0, 6), (5.0, 5.0, 6), (10.0, 5.0, 6)]);
    let (imp, report) = import(with_remap(&text).as_bytes(), Format::Prproj, None).unwrap();
    let c = retimed_clip(&imp);
    assert!((c.speed - 0.5).abs() < 1e-9, "5 s of media in 10 s: {}", c.speed);
    assert!(c.effect("time_remap").and_then(|e| e.params.get("speed")).is_none_or(|p| p.keyframes.is_empty()));
    assert!(report.mentions("freeze or a reverse"), "{report}");
}

/// The retimed clips of a real project: their speed keys and where the engine takes them.
#[test]
#[ignore = "reads a local file"]
fn real_project_speed_ramps() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, report) = import(&bytes, Format::Prproj, None).unwrap();
    println!("REMAP report: {report}");
    let mut n = 0;
    for s in &imp.sequences {
        let Some(seq) = imp.project.sequence(*s) else { continue };
        for c in seq.video_tracks.iter().flat_map(|t| t.items.iter()) {
            let Some(p) = c.effect("time_remap").and_then(|e| e.params.get("speed")).filter(|p| !p.keyframes.is_empty()) else { continue };
            n += 1;
            let keys: Vec<String> = p
                .keyframes
                .iter()
                .map(|k| {
                    format!(
                        "{:.3}s={}{:?}",
                        k.time.seconds(),
                        if let filmcraft_project::ParamValue::Float(f) = k.value { format!("{f:.1}%") } else { "?".into() },
                        k.interp
                    )
                })
                .collect();
            println!(
                "REMAP '{}' at {:.2}s len {:.3}s source {:.3}s..{:.3}s (engine {:.3}s) avg {:.4} keys {:?}",
                c.name,
                c.start.seconds(),
                c.duration.seconds(),
                c.source_in.seconds(),
                c.source_out().seconds(),
                c.source_time_at(c.end()).seconds(),
                c.speed,
                keys
            );
        }
    }
    println!("REMAP {n} clips");
}

/// The mini project with the first clip's opacity keys replaced by `keys` (Premiere's `Keyframes` text), and, when given, a Blend Mode of `blend`.
fn with_opacity_keys(keys: &str, blend: Option<i64>) -> String {
    let mut xml = MINI.replacen("<Keyframes>0,100.,0,0,0,0,0,0;2540160000000,0.,0,0,0,0,0,0;</Keyframes>", &format!("<Keyframes>{keys}</Keyframes>"), 1);
    if let Some(b) = blend {
        xml = xml
            .replacen(
                "<Params Version=\"1\"><Param Index=\"0\" ObjectRef=\"92\"/></Params><ID>2</ID>",
                "<Params Version=\"1\"><Param Index=\"0\" ObjectRef=\"92\"/><Param Index=\"1\" ObjectRef=\"990\"/></Params><ID>2</ID>",
                1,
            )
            .replacen(
                "</PremiereData>",
                &format!("\t<VideoComponentParam ObjectID=\"990\" ClassID=\"6e02e8bb-0000-0000-0000-000000000000\" Version=\"9\"><Name>Blend Mode</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,{b},0,0,0,0,0,0</StartKeyframe><ParameterID>2</ParameterID></VideoComponentParam>\n</PremiereData>"),
                1,
            );
    }
    xml
}

fn opacity_of(imp: &filmcraft_interchange::Imported) -> filmcraft_project::Param {
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    seq.video_tracks[0].items[0].effect("opacity").and_then(|e| e.params.get("opacity")).expect("opacity").clone()
}

#[test]
fn a_bezier_key_keeps_its_handle_slopes_and_influences() {
    // 100 to 0 over 10 s is -10 per second; handles at half that slope leave and arrive at 1/3 of the segment
    let keys = "0,100.,5,4,0,0.33333333333333331,-5,0.25;2540160000000,0.,5,4,-5,0.5,0,0.33333333333333331;";
    let (imp, _) = import(with_opacity_keys(keys, None).as_bytes(), Format::Prproj, None).unwrap();
    let p = opacity_of(&imp);
    assert_eq!(p.keyframes.len(), 2);
    let (a, b) = (&p.keyframes[0], &p.keyframes[1]);
    assert_eq!((a.interp, b.interp), (filmcraft_project::Interpolation::Bezier, filmcraft_project::Interpolation::Bezier));
    assert!((a.out_speed - 0.5).abs() < 1e-9 && (b.in_speed - 0.5).abs() < 1e-9, "{} {}", a.out_speed, b.in_speed);
    assert_eq!((a.out_influence, b.in_influence), (0.25, 0.5));
    // so the value a quarter of the way is not the straight line's 75 and not the flat ease's 84.4
    let mid = p.f64_at(filmcraft_time::Tick(5 * SEC / 2));
    assert!(mid < 84.0 && mid > 75.0, "{mid}");
}

#[test]
fn a_hold_key_holds_and_a_linear_key_stays_linear() {
    let keys = "0,100.,4,0,0,0.16666666666666666,0,0.16666666666666666;2540160000000,0.,0,0,0,0.16666666666666666,0,0.16666666666666666;";
    let (imp, _) = import(with_opacity_keys(keys, None).as_bytes(), Format::Prproj, None).unwrap();
    let p = opacity_of(&imp);
    assert_eq!(p.keyframes[0].interp, filmcraft_project::Interpolation::Hold);
    assert_eq!(p.keyframes[1].interp, filmcraft_project::Interpolation::Linear);
    assert_eq!(p.f64_at(filmcraft_time::Tick(9 * SEC)), 100.0, "held until the next key");
    assert_eq!(p.keyframes[0].out_speed, 0.0, "only a bezier carries handle slopes");
}

#[test]
fn damaged_handle_numbers_do_not_break_a_key() {
    let keys = "0,100.,5,4,x,NaN,inf,;2540160000000,0.,5;";
    let (imp, _) = import(with_opacity_keys(keys, None).as_bytes(), Format::Prproj, None).unwrap();
    let p = opacity_of(&imp);
    assert_eq!(p.keyframes.len(), 2);
    assert!(p.f64_at(filmcraft_time::Tick(5 * SEC)).is_finite());
}

#[test]
fn blend_mode_normal_is_translated_and_another_number_is_reported_not_guessed() {
    let keys = "0,100.,0,0,0,0,0,0;2540160000000,0.,0,0,0,0,0,0;";
    let (imp, report) = import(with_opacity_keys(keys, Some(18)).as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    assert_eq!(
        seq.video_tracks[0].items[0].effect("opacity").and_then(|e| e.params.get("blend")).map(|p| p.value.clone()),
        Some(filmcraft_project::ParamValue::Choice(0))
    );
    assert!(!report.mentions("blend mode"), "{report}");
    let (_, report) = import(with_opacity_keys(keys, Some(3)).as_bytes(), Format::Prproj, None).unwrap();
    assert!(report.mentions("blend mode"), "{report}");
}

/// The mini project with a Fast Blur (blurriness 25, vertical only) on the first clip.
fn with_fast_blur() -> String {
    let comp = "	<VideoFilterComponent ObjectID=\"995\" ClassID=\"d10da199-beea-4dd1-b941-ed3a78766d50\" Version=\"8\">
		<Component Version=\"6\"><Params Version=\"1\"><Param Index=\"0\" ObjectRef=\"996\"/><Param Index=\"1\" ObjectRef=\"997\"/></Params><ID>9</ID><DisplayName>Fast Blur</DisplayName><Bypass>false</Bypass><Intrinsic>false</Intrinsic></Component>
		<MatchName>AE.ADBE Fast Blur</MatchName>
	</VideoFilterComponent>
	<VideoComponentParam ObjectID=\"996\" ClassID=\"fe47129e-6c94-4fc0-95d5-c056a517aaf3\" Version=\"9\"><Name>Blurriness</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,25.,0,0,0,0,0,0</StartKeyframe><ParameterID>1</ParameterID></VideoComponentParam>
	<VideoComponentParam ObjectID=\"997\" ClassID=\"fe47129e-6c94-4fc0-95d5-c056a517aaf3\" Version=\"9\"><Name>Blur Dimensions</Name><IsTimeVarying>false</IsTimeVarying><StartKeyframe>-91445760000000000,2,0,0,0,0,0,0</StartKeyframe><ParameterID>2</ParameterID></VideoComponentParam>
";
    MINI.replacen("<Component Index=\"1\" ObjectRef=\"72\"/>", "<Component Index=\"1\" ObjectRef=\"72\"/><Component Index=\"2\" ObjectRef=\"995\"/>", 1)
        .replacen("</PremiereData>", &format!("{comp}</PremiereData>"), 1)
}

#[test]
fn fast_blur_comes_in_as_gaussian_blur_with_its_controls() {
    let (imp, report) = import(with_fast_blur().as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let blur = seq.video_tracks[0].items[0].effect("gaussian_blur").expect("Gaussian Blur");
    assert_eq!(blur.params.get("blurriness").map(|p| p.value.clone()), Some(filmcraft_project::ParamValue::Float(25.0)));
    assert_eq!(blur.params.get("dimensions").map(|p| p.value.clone()), Some(filmcraft_project::ParamValue::Choice(2)), "vertical only");
    assert!(report.mentions("Fast Blur"), "{report}");
    assert!(!report.mentions("not supported"), "{report}");
}

/// Where the keyframes of ordinary clips fall: inside the clip's media window (media time) or inside its length (clip time).
#[test]
#[ignore = "reads a local file"]
fn real_project_key_time_domain() {
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:\REK Video Clipper Test\Project Files\Survivors test Edit.prproj".into());
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (imp, _) = import(&bytes, Format::Prproj, None).unwrap();
    let (mut media_only, mut clip_only, mut both, mut neither) = (0, 0, 0, 0);
    let mut examples = Vec::new();
    for s in &imp.sequences {
        let Some(seq) = imp.project.sequence(*s) else { continue };
        for c in seq.video_tracks.iter().flat_map(|t| t.items.iter()) {
            if c.speed != 1.0 || c.frame_hold.is_some() {
                continue;
            }
            for e in c.effects.iter().filter(|e| e.effect != "time_remap" && e.effect != "graphic_text") {
                for p in e.params.values().filter(|p| p.keyframes.len() >= 2) {
                    for k in &p.keyframes {
                        let in_media = k.time >= c.source_in && k.time <= c.source_in + c.duration;
                        let in_clip = k.time >= filmcraft_time::Tick::ZERO && k.time <= c.duration;
                        match (in_media, in_clip) {
                            (true, true) => both += 1,
                            (true, false) => media_only += 1,
                            (false, true) => clip_only += 1,
                            (false, false) => {
                                neither += 1;
                                if examples.len() < 5 {
                                    examples.push(format!(
                                        "{} {}: key {:.2}s, clip in {:.2}s len {:.2}s",
                                        c.name,
                                        e.effect,
                                        k.time.seconds(),
                                        c.source_in.seconds(),
                                        c.duration.seconds()
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    println!("KEYS media-window only {media_only}, clip-length only {clip_only}, both {both}, neither {neither}");
    for e in examples {
        println!("KEYS neither: {e}");
    }
}

/// The sound clip of MINI with the components Premiere 2022 writes for audio: each inside an `AudioComponent`, with its
/// settings as fractions of their ranges.
fn with_audio_effects() -> String {
    let param = |id: u32, name: &str, v: &str| {
        format!(
            "<AudioComponentParam ObjectID=\"{id}\" ClassID=\"a714635e\" Version=\"9\"><Name>{name}</Name><StartKeyframe>-91445760000000000,{v},0,0,0,0,0,0</StartKeyframe></AudioComponentParam>\n"
        )
    };
    let effect = |id: u32, name: &str, bypass: bool, params: &[(u32, &str, &str)]| {
        let refs: String = params.iter().enumerate().map(|(i, (p, _, _))| format!("<Param Index=\"{i}\" ObjectRef=\"{p}\"/>")).collect();
        let body: String = params.iter().map(|(p, n, v)| param(*p, n, v)).collect();
        (
            format!(
                "<AudioFilterComponent ObjectID=\"{id}\" ClassID=\"d77a90a0\" Version=\"3\"><AudioComponent Version=\"3\"><Component Version=\"6\"><Params Version=\"1\">{refs}</Params><ID>26</ID><DisplayName>{name}</DisplayName><Bypass>{bypass}</Bypass><Intrinsic>false</Intrinsic></Component></AudioComponent></AudioFilterComponent>\n"
            ),
            body,
        )
    };
    let list = [
        effect(
            201,
            "Hard Limiter",
            false,
            &[(301, "Maximum Amplitude", "0.99"), (302, "Input Boost", "0.70666700601577759"), (303, "Look-Ahead Time", "0.13333301246166229")],
        ),
        effect(
            202,
            "Graphic Equalizer (10 Bands)",
            false,
            &[(304, "Range", "0.29113924503326416"), (305, "EQ Band 1", "0.46428570151329041"), (306, "EQ Band 10", "0.53571426868438721")],
        ),
        effect(203, "Studio Reverb", true, &[(307, "Wet Output Level", "0.18279570341110229"), (308, "Decay", "0.51530599594116211")]),
        effect(
            204,
            "Channel Volume",
            false,
            &[
                (309, "Left", "0.17782793939113617"),
                (310, "Right", "1."),
                (311, "Center", "0.05623413251903491"),
                (312, "LFE", "0.35481338923357547"),
                (313, "Left Surround", "0.0"),
                (314, "Right Surround", "0.17782793939113617"),
            ],
        ),
        effect(205, "Fill Left with Right", false, &[]),
        effect(206, "Wobbler 9000", false, &[]),
    ];
    let chain: String = list.iter().enumerate().map(|(i, _)| format!("<Component Index=\"{}\" ObjectRef=\"{}\"/>", i + 1, 201 + i)).collect();
    let xml: String = list.iter().map(|(a, b)| format!("{a}{b}")).collect();
    MINI.replacen(
        "<Component Index=\"0\" ObjectRef=\"77\"/></Components></ComponentChain></AudioComponentChain>",
        &format!("<Component Index=\"0\" ObjectRef=\"77\"/>{chain}</Components></ComponentChain></AudioComponentChain>"),
        1,
    )
    .replacen("</PremiereData>", &format!("{xml}</PremiereData>"), 1)
}

#[test]
fn audio_effects_come_across_with_estimated_settings() {
    let (imp, report) = import(with_audio_effects().as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let sound = &seq.audio_tracks[0].items[0];
    // the limiter: the default ceiling and 1 dB of boost
    assert!((float(sound, "hard_limiter", "max") + 0.1).abs() < 1e-6);
    assert!((float(sound, "hard_limiter", "boost") - 1.0).abs() < 1e-3);
    assert!((float(sound, "hard_limiter", "lookahead") - 7.0).abs() < 1e-3, "a default look-ahead stays the default");
    // the equalizer: a cut at the bottom and a boost at the top, on a 28 dB span
    assert!((float(sound, "graphic_eq", "b1") + 1.0).abs() < 1e-3, "{}", float(sound, "graphic_eq", "b1"));
    assert!((float(sound, "graphic_eq", "b10") - 1.0).abs() < 1e-3);
    // the reverb is there, switched off as it was
    assert!(!sound.effect("studio_reverb").unwrap().enabled);
    assert!((float(sound, "studio_reverb", "wet") - 18.28).abs() < 0.01);
    assert!((float(sound, "studio_reverb", "decay") - 51.53).abs() < 0.01);
    // Channel Volume is on Premiere's scale: 0.1778 is 0 dB and 1.0 its +15 dB top
    assert!(float(sound, "channel_volume", "left").abs() < 1e-3);
    assert!((float(sound, "channel_volume", "right") - 15.0).abs() < 1e-3);
    // and the other four speakers of a 5.1 clip
    assert!((float(sound, "channel_volume", "center") + 10.0).abs() < 1e-3);
    assert!((float(sound, "channel_volume", "lfe") - 6.0).abs() < 1e-3);
    assert!(float(sound, "channel_volume", "left_surround") <= -96.0, "no sound at all");
    assert!(float(sound, "channel_volume", "right_surround").abs() < 1e-3);
    assert!(sound.effect("fill_left").is_some());
    // the Volume level inside its own wrapper is still read
    assert!((float(sound, "volume", "level") + 6.0206).abs() < 1e-3);
    // an effect we have nothing like is named, and the others say they are estimates
    assert!(report.mentions("Wobbler 9000"), "{report}");
    assert!(report.mentions("estimated"), "{report}");
}

/// A title's `ImporterPrefs`: the header, then a zlib stream (one stored block) of the UTF-16 layout saying `text`.
fn title_prefs(text: &str) -> String {
    let layout = format!(
        r#"<?xml version="1.0" encoding="UTF-16" ?><Adobe_Root><LayoutDimension><pXPIXELS>1920</pXPIXELS><pYLINES>1080</pYLINES></LayoutDimension><TextChain><TextLine><BaseProperties><txBase>500</txBase></BaseProperties><TRString>{text}</TRString></TextLine></TextChain></Adobe_Root>"#
    );
    let utf16: Vec<u8> = layout.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let len = u16::try_from(utf16.len()).unwrap();
    let mut bytes = b"CompressedTitle\0".to_vec();
    bytes.extend([0x78, 0x01, 0x01]);
    bytes.extend(len.to_le_bytes());
    bytes.extend((!len).to_le_bytes());
    bytes.extend(utf16);
    base64(&bytes)
}

/// Premiere writes the same title data once: a copy of a title carries only the `BinaryHash` of it, and must come in with
/// the text just the same.
#[test]
fn a_copied_title_that_only_points_at_its_data_comes_in_with_its_text() {
    let title = |uid: &str, prefs: &str| {
        format!(
            r#"<Media ObjectUID="{uid}"><FilePath>1414091852</FilePath><ImplementationID>ad0be7ce-e015-4877-9777-93c98f30dcac</ImplementationID><Title>{uid}</Title><ImporterPrefs Encoding="base64" BinaryHash="same">{prefs}</ImporterPrefs></Media>"#
        )
    };
    let source = |id: u32, uid: &str| format!(r#"<VideoMediaSource ObjectID="{id}"><MediaSource><Media ObjectURef="{uid}"/></MediaSource></VideoMediaSource>"#);
    let added = format!("{}{}{}{}</PremiereData>", source(24, "copy"), source(25, "first"), title("first", &title_prefs("Hello")), title("copy", ""));
    let xml = MINI
        .replace(r#"<Source ObjectRef="20"/><PlaybackSpeed>"#, r#"<Source ObjectRef="24"/><PlaybackSpeed>"#)
        .replace(r#"<Source ObjectRef="20"/><InPoint>0</InPoint>"#, r#"<Source ObjectRef="25"/><InPoint>0</InPoint>"#)
        .replace("</PremiereData>", &added);
    let (imp, _) = import(xml.as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    let texts: Vec<Option<&str>> = seq.video_tracks[0]
        .items
        .iter()
        .map(|c| {
            c.effect("graphic_text").and_then(|e| e.params.get("text")).and_then(|p| match &p.value {
                filmcraft_project::ParamValue::Text(t) => Some(t.as_str()),
                _ => None,
            })
        })
        .collect();
    assert_eq!(texts, [Some("Hello"), Some("Hello")], "the title with its own data and the one pointing at it");
}

/// Premiere keeps every title in a bin. Each comes in as a title of its own in that bin, its clips are clips of it (not of
/// one shared stand-in), a title no sequence uses is there too, and importing into an open project keeps their objects.
#[test]
fn titles_come_in_as_bin_items_their_clips_belong_to() {
    let media = |uid: &str, text: &str| {
        format!(
            r#"<Media ObjectUID="{uid}"><FilePath>1414091852</FilePath><ImplementationID>ad0be7ce-e015-4877-9777-93c98f30dcac</ImplementationID><Title>{uid}</Title><ImporterPrefs Encoding="base64">{}</ImporterPrefs></Media>"#,
            title_prefs(text)
        )
    };
    let in_bin = |key: &str, name: &str, clip: u32, media_uid: &str| {
        format!(
            r#"<ClipProjectItem ObjectUID="cpi-{key}"><ProjectItem><Name>{name}</Name></ProjectItem><MasterClip ObjectURef="mc-{key}"/></ClipProjectItem><MasterClip ObjectUID="mc-{key}"><Clips><Clip Index="0" ObjectRef="{clip}"/></Clips><Name>{name}</Name></MasterClip><VideoClip ObjectID="{clip}"><Clip><Source ObjectRef="{}"/></Clip></VideoClip><VideoMediaSource ObjectID="{}"><MediaSource><Media ObjectURef="{media_uid}"/></MediaSource></VideoMediaSource>"#,
            clip + 100,
            clip + 100
        )
    };
    let added = format!(
        r#"<BinProjectItem ObjectUID="titles"><ProjectItem><Name>Titles</Name></ProjectItem><ProjectItemContainer><Items><Item Index="0" ObjectURef="cpi-open"/><Item Index="1" ObjectURef="cpi-spare"/></Items></ProjectItemContainer></BinProjectItem>{}{}{}{}</PremiereData>"#,
        in_bin("open", "Opening Card", 240, "first"),
        in_bin("spare", "Spare Card", 241, "second"),
        media("first", "Hello"),
        media("second", "Unused"),
    );
    let xml = MINI
        .replace(r#"<Item Index="1" ObjectURef="cpi-seq"/>"#, r#"<Item Index="1" ObjectURef="cpi-seq"/><Item Index="2" ObjectURef="titles"/>"#)
        .replace(r#"<Source ObjectRef="20"/><PlaybackSpeed>"#, r#"<Source ObjectRef="340"/><PlaybackSpeed>"#)
        .replace(
            r#"<Source ObjectRef="20"/><InPoint>0</InPoint><OutPoint>2540160000000<"#,
            r#"<Source ObjectRef="340"/><InPoint>0</InPoint><OutPoint>2540160000000<"#,
        )
        .replace("</PremiereData>", &added);
    let (imp, _) = import(xml.as_bytes(), Format::Prproj, None).unwrap();

    let check = |p: &filmcraft_project::Project, seq: ItemId| {
        let find = |name: &str| {
            let found: Vec<_> = p.items.values().filter(|i| i.name == name && matches!(i.kind, ItemKind::Graphic { .. })).collect();
            assert_eq!(found.len(), 1, "one `{name}`");
            let bin = p.root.parent_of(found[0].id).and_then(|b| p.root.find_bin(b)).map(|b| b.name.clone());
            assert_eq!(bin.as_deref(), Some("Titles"), "`{name}` is in its Premiere bin");
            found[0].id
        };
        let (card, spare) = (find("Opening Card"), find("Spare Card"));
        assert!(p.items.values().all(|i| i.name != "Graphic"), "no stand-in source");
        assert!(p.source_graphics.contains_key(&spare), "a title no sequence uses is still a title");
        let master = &p.source_graphics[&card];
        let clips = &p.sequence(seq).unwrap().video_tracks[0].items;
        assert_eq!(clips.len(), 2);
        for c in clips {
            assert_eq!(c.item, card);
            let layers: Vec<_> = c.effects.iter().filter(|e| filmcraft_project::graphic::is_layer(e)).cloned().collect();
            assert_eq!(layers, master.layers, "the clip shows what the bin item holds");
        }
    };
    check(&imp.project, imp.sequences[0]);

    let mut open = filmcraft_project::Project::new("Open");
    let seqs = filmcraft_interchange::merge_into(&mut open, imp, None);
    check(&open, seqs[0]);
}

/// `MINI` turned into a 5.1 sequence: a 5.1 Mix and track with their faders turned down, and the clip's six speakers fed
/// from the file's two channels (the last from nothing).
fn surround() -> String {
    let fader = |chain: u32, fader: u32, param: u32, gain: &str| {
        format!(
            "<AudioComponentChain ObjectID=\"{chain}\"><ComponentChain><Components><Component Index=\"0\" ObjectRef=\"{fader}\"/></Components></ComponentChain></AudioComponentChain>\
<AudioFader ObjectID=\"{fader}\"><AudioComponent><Component><Params><Param Index=\"0\" ObjectRef=\"{param}\"/></Params></Component></AudioComponent></AudioFader>\
<AudioComponentParam ObjectID=\"{param}\"><Name>Volume</Name><StartKeyframe>-91445760000000000,{gain},0,0,0,0,0,0</StartKeyframe></AudioComponentParam>"
        )
    };
    let channels: String = ["0", "1", "0", "0", "0", "18446744073709551615"]
        .iter()
        .enumerate()
        .map(|(i, c)| format!("<SecondaryContent ObjectID=\"{}\"><ChannelIndex>{c}</ChannelIndex></SecondaryContent>", 600 + i))
        .collect();
    let items: String = (0..6).map(|i| format!("<SecondaryContentItem Index=\"{i}\" ObjectRef=\"{}\"/>", 600 + i)).collect();
    let mix = "<AudioMixTrack ObjectID=\"500\"><AudioTrack><ComponentOwner><Components ObjectRef=\"501\"/></ComponentOwner><ChannelType>2</ChannelType></AudioTrack></AudioMixTrack>";
    let extra = format!("{mix}{}{}{channels}", fader(501, 502, 503, "0.5"), fader(511, 512, 513, "0.25"));
    let changed = MINI
        .replacen("<FrameRate>5292000</FrameRate></TrackGroup>", "<FrameRate>5292000</FrameRate></TrackGroup><MasterTrack ObjectRef=\"500\"/>", 1)
        .replacen(
            "<AudioClipTrack ObjectUID=\"at1\" ClassID=\"097f6203-99ae-11d5-84f2-8cf14bde7040\" Version=\"6\">",
            "<AudioClipTrack ObjectUID=\"at1\" ClassID=\"097f6203-99ae-11d5-84f2-8cf14bde7040\" Version=\"6\"><AudioTrack><ComponentOwner><Components ObjectRef=\"511\"/></ComponentOwner><ChannelType>2</ChannelType></AudioTrack>",
            1,
        )
        .replacen("<Gain>0.5</Gain>", &format!("<SecondaryContents>{items}</SecondaryContents><Gain>0.5</Gain>"), 1)
        .replacen("</PremiereData>", &format!("{extra}</PremiereData>"), 1);
    assert!(changed.contains("MasterTrack ObjectRef") && changed.contains("SecondaryContentItem") && changed.contains("ObjectRef=\"511\""));
    changed
}

#[test]
fn a_surround_sequence_keeps_its_format_speaker_map_and_faders() {
    let (imp, _) = import(surround().as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    assert_eq!(seq.settings.audio_master, AudioChannels::Surround51);
    // the Mix at half gain, the track at a quarter
    assert!((seq.master_volume_db + 6.0206).abs() < 1e-3, "{}", seq.master_volume_db);
    let track = &seq.audio_tracks[0];
    assert_eq!(track.channels, AudioChannels::Surround51);
    assert!((track.volume_db + 12.0412).abs() < 1e-3, "{}", track.volume_db);
    assert_eq!(track.items[0].source_channels, vec![0, 1, 0, 0, 0, SILENT_CHANNEL]);
    // and the plain fixture is still a stereo sequence, its track and clip as they were
    let (imp, _) = import(MINI.as_bytes(), Format::Prproj, None).unwrap();
    let seq = imp.project.sequence(imp.sequences[0]).unwrap();
    assert_eq!(seq.settings.audio_master, AudioChannels::Stereo);
    assert_eq!(seq.audio_tracks[0].channels, AudioChannels::Stereo);
    assert_eq!((seq.master_volume_db, seq.audio_tracks[0].volume_db), (0.0, 0.0));
    assert!(seq.audio_tracks[0].items[0].source_channels.is_empty());
}
