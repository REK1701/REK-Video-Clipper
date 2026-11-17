//! Premiere Pro project (`.prproj`) import.

use filmcraft_interchange::{Format, detect, import};
use filmcraft_project::{ItemKind, TrackKind, find_effect};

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
    assert!(report.mentions("Lumetri curves"), "{report}");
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
    let path = std::env::var("PRPROJ").unwrap_or_else(|_| r"G:REK Video Clipper TestProject FilesSurvivors test Edit.prproj".into());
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
