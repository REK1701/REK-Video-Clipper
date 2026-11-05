//! Caption looks and speaker colours: applying a look is one undo step and leaves the track's framing and speaker colours,
//! a user's look is kept in the data directory, and colours go to the speakers the captions name.

use serde_json::json;

use crate::Session;
use filmcraft_project::{CaptionAnchor, CaptionStyle};

/// A sequence with a caption track and four captions by two speakers.
fn session() -> Session {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "Talk", "audio": 1, "video": 1})).unwrap();
    s.execute("captions.newTrack", json!({})).unwrap();
    for (i, text) in ["One", "Two", "Three", "Four"].iter().enumerate() {
        s.execute("captions.add", json!({"text": text, "seconds": 1.0 + i as f64 * 4.0, "durationSeconds": 2.0})).unwrap();
    }
    set_speakers(&mut s, &["Dan", "Ann", "Dan", "Ann"]);
    s
}

fn set_speakers(s: &mut Session, who: &[&str]) {
    let q = s.state.active_sequence.unwrap();
    let p = std::sync::Arc::make_mut(&mut s.project);
    let t = &mut p.sequence_mut(q).unwrap().caption_tracks[0];
    for (c, who) in t.captions.iter_mut().zip(who) {
        c.speaker = (!who.is_empty()).then(|| who.to_string());
    }
}

fn style(s: &Session) -> CaptionStyle {
    s.active_sequence().unwrap().caption_tracks[0].style.clone()
}

#[test]
fn a_look_is_put_on_the_track_in_one_undo_step_and_undone() {
    let mut s = session();
    let before = style(&s);
    let depth = s.history.undo.len();
    let r = s.execute("captions.applyLook", json!({"look": "big social"})).unwrap();
    assert_eq!(r["look"], "Big Social");
    let after = style(&s);
    assert_eq!((after.size, after.anchor, after.background), (84.0, CaptionAnchor::Middle, false));
    assert_eq!(s.history.undo.len(), depth + 1);
    s.undo();
    assert_eq!(style(&s), before);
    assert!(s.execute("captions.applyLook", json!({"look": "No Such Look"})).is_err());
    assert!(s.execute("captions.applyLook", json!({})).is_err());
}

#[test]
fn a_look_keeps_the_speaker_colours() {
    let mut s = session();
    s.execute("captions.setSpeakerColor", json!({"speaker": "Dan", "color": "#ff0000"})).unwrap();
    s.execute("captions.applyLook", json!({"look": "Yellow Subtitle"})).unwrap();
    assert_eq!(style(&s).speaker_colors.get("Dan"), Some(&[255, 0, 0, 255]));
}

#[test]
fn looks_lists_the_built_in_ones_and_the_users() {
    let mut s = session();
    let dir = std::env::temp_dir().join(format!("rek-looks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    s.caption_looks.set_dir(&dir);
    let names = |s: &mut Session| -> Vec<(String, bool)> {
        s.execute("captions.looks", json!({})).unwrap()["looks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| (l["name"].as_str().unwrap().to_string(), l["custom"].as_bool().unwrap()))
            .collect()
    };
    let built_in = names(&mut s);
    assert!(built_in.len() >= 8 && built_in.iter().all(|(_, custom)| !custom));

    // save the look the track has now under a name, then change the track
    s.execute("captions.setStyle", json!({"track": "C1", "size": 61, "color": "#00ff00", "outline": 2.5})).unwrap();
    s.execute("captions.saveLook", json!({"name": "  My Sermon  "})).unwrap();
    s.execute("captions.applyLook", json!({"look": "Classic"})).unwrap();
    assert_eq!(style(&s).size, 54.0);
    let listed = names(&mut s);
    assert_eq!(listed.len(), built_in.len() + 1);
    assert_eq!(listed.last().unwrap(), &("My Sermon".to_string(), true));
    s.execute("captions.applyLook", json!({"look": "my sermon"})).unwrap();
    let st = style(&s);
    assert_eq!((st.size, st.color, st.outline), (61.0, [0, 255, 0, 255], 2.5));

    // it is kept: a new session reading the same folder has it
    let mut again = Session::default();
    again.caption_looks.set_dir(&dir);
    assert_eq!(again.caption_looks.user.len(), 1);
    assert_eq!(again.caption_looks.user[0].name, "My Sermon");

    // saving the same name again replaces it; deleting takes it away; the built-in ones cannot be deleted
    s.execute("captions.setStyle", json!({"track": "C1", "size": 70})).unwrap();
    s.execute("captions.saveLook", json!({"name": "my sermon"})).unwrap();
    assert_eq!(s.caption_looks.user.len(), 1);
    assert_eq!(s.caption_looks.user[0].size, 70.0);
    assert!(s.execute("captions.deleteLook", json!({"name": "Classic"})).is_err());
    s.execute("captions.deleteLook", json!({"name": "My Sermon"})).unwrap();
    assert_eq!(names(&mut s).len(), built_in.len());
    let mut gone = Session::default();
    gone.caption_looks.set_dir(&dir);
    assert!(gone.caption_looks.user.is_empty());
    assert!(s.execute("captions.saveLook", json!({"name": "   "})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_damaged_looks_file_is_ignored() {
    let dir = std::env::temp_dir().join(format!("rek-looks-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for bad in ["not json", r#"{"format":"other","version":1,"looks":[]}"#, r#"{"format":"filmcraft.caption-looks","version":9,"looks":[]}"#] {
        std::fs::write(dir.join("caption-looks.json"), bad).unwrap();
        let mut s = Session::default();
        s.caption_looks.set_dir(&dir);
        assert!(s.caption_looks.user.is_empty(), "{bad}");
        assert!(s.caption_looks.all().len() >= 8);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn speaker_colours_are_set_one_at_a_time_and_undone() {
    let mut s = session();
    let depth = s.history.undo.len();
    s.execute("captions.setSpeakerColor", json!({"speaker": "Ann", "color": [10, 20, 30]})).unwrap();
    assert_eq!(style(&s).speaker_colors.get("Ann"), Some(&[10, 20, 30, 255]));
    assert_eq!(s.history.undo.len(), depth + 1);
    s.execute("captions.setSpeakerColor", json!({"speaker": "Ann", "color": null})).unwrap();
    assert!(style(&s).speaker_colors.is_empty());
    assert!(s.execute("captions.setSpeakerColor", json!({"speaker": "Ann", "color": "nope"})).is_err());
    assert!(s.execute("captions.setSpeakerColor", json!({"color": "#fff"})).is_err());
    let listed = s.execute("captions.list", json!({})).unwrap();
    assert!(listed.to_string().contains("speakerColors"));
}

#[test]
fn the_speakers_are_given_colours_that_differ() {
    let mut s = session();
    let r = s.execute("captions.autoSpeakerColors", json!({})).unwrap();
    assert_eq!(r["speakers"], json!(["Dan", "Ann"]));
    let colors = style(&s).speaker_colors;
    assert_eq!(colors.len(), 2);
    assert_ne!(colors["Dan"], colors["Ann"]);

    // a colour already chosen stays; one speaker new to the captions gets a colour no other has
    s.execute("captions.setSpeakerColor", json!({"speaker": "Dan", "color": "#123456"})).unwrap();
    set_speakers(&mut s, &["Dan", "Ann", "Dan", "Eve"]);
    s.execute("captions.autoSpeakerColors", json!({})).unwrap();
    let c = style(&s).speaker_colors;
    assert_eq!(c["Dan"], [0x12, 0x34, 0x56, 255]);
    assert!(c.contains_key("Eve") && c["Eve"] != c["Ann"] && c["Eve"] != c["Dan"]);

    // `all` starts over, `clear` takes them away; one undo step each
    let depth = s.history.undo.len();
    s.execute("captions.autoSpeakerColors", json!({"all": true})).unwrap();
    assert_ne!(style(&s).speaker_colors["Dan"], [0x12, 0x34, 0x56, 255]);
    s.execute("captions.autoSpeakerColors", json!({"clear": true})).unwrap();
    assert!(style(&s).speaker_colors.is_empty());
    assert_eq!(s.history.undo.len(), depth + 2);

    // captions that name no speaker: nothing to colour
    set_speakers(&mut s, &["", "", "", ""]);
    assert!(s.execute("captions.autoSpeakerColors", json!({})).is_err());
}

#[test]
fn showing_the_looks_is_a_menu_command() {
    let mut s = session();
    assert_eq!(s.execute("captions.showLooks", json!({})).unwrap()["dialog"], "captionLooks");
    let c = crate::find_command("captions.showLooks").unwrap();
    assert_eq!(c.menu, ["Sequence", "Captions"]);
}
