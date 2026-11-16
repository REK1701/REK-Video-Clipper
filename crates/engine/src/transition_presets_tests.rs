use serde_json::{Value, json};

use crate::Session;
use crate::transition_presets::builtin_presets;

/// A demo project with a Designer Wipe on its second cut; returns the session and the transition's id.
fn with_wipe() -> (Session, u64) {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let cut = s.active_sequence().unwrap().video_tracks[0].items[2].start;
    s.execute("playhead.set", json!({"time": cut.0})).unwrap();
    let r = s.execute("sequence.applyVideoTransition", json!({"effect": "designer_wipe"})).unwrap();
    let id = r["transition"].as_u64().unwrap();
    (s, id)
}

fn value_of(s: &Session, id: u64, param: &str) -> f64 {
    let q = s.active_sequence().unwrap();
    let t = q.video_tracks[0].transitions.iter().find(|t| t.id.0 == id).unwrap();
    t.effect.f64_at(param, filmcraft_time::Tick::ZERO)
}

#[test]
fn there_are_nine_built_in_looks_in_three_direction_groups_and_some_have_one_plateau() {
    let all = builtin_presets();
    assert_eq!(all.len(), 9);
    let mut groups: Vec<&str> = all.iter().map(|p| p.group.as_str()).collect();
    groups.dedup();
    assert_eq!(groups.len(), 3);
    assert!(all.iter().filter(|p| p.params["plateaus"] == json!(1.0)).count() >= 3);
    // every preset names real parameters with in-range values (applying it must not be refused)
    let def = filmcraft_project::find_effect("designer_wipe").unwrap();
    for p in &all {
        assert_eq!(p.effect, "designer_wipe");
        for k in p.params.keys() {
            assert!(def.param(k).is_some(), "{}: no param {k}", p.name);
        }
    }
    let mut names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 9, "names are unique");
}

#[test]
fn every_built_in_look_applies_in_one_undo_step() {
    let (mut s, id) = with_wipe();
    let before = value_of(&s, id, "streaks");
    for p in builtin_presets() {
        s.execute("transitionPresets.apply", json!({"transition": id, "preset": p.name})).unwrap_or_else(|e| panic!("{}: {e}", p.name));
        assert_eq!(value_of(&s, id, "angle"), p.params["angle"].as_f64().unwrap(), "{}", p.name);
        assert_eq!(value_of(&s, id, "plateaus"), p.params["plateaus"].as_f64().unwrap(), "{}", p.name);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_ne!(value_of(&s, id, "streaks"), before, "one undo goes back one look, not to the start");
}

#[test]
fn a_preset_leaves_the_transitions_length_and_reverse_alone() {
    let (mut s, id) = with_wipe();
    s.execute("sequence.setTransition", json!({"transition": id, "reverse": true})).unwrap();
    let dur = |s: &Session| s.active_sequence().unwrap().video_tracks[0].transitions.iter().find(|t| t.id.0 == id).map(|t| (t.duration, t.reverse)).unwrap();
    let before = dur(&s);
    s.execute("transitionPresets.apply", json!({"transition": id, "preset": "Whip Pan"})).unwrap();
    assert_eq!(dur(&s), before);
}

#[test]
fn saving_listing_replacing_and_deleting_a_user_preset() {
    let (mut s, id) = with_wipe();
    s.execute("sequence.setTransition", json!({"transition": id, "params": {"streaks": 123.0, "plateaus": 7.0}})).unwrap();
    s.execute("transitionPresets.save", json!({"transition": id, "name": "Mine", "group": "Tests"})).unwrap();
    let list = s.execute("transitionPresets.list", json!({"effect": "designer_wipe"})).unwrap();
    let mine = list.as_array().unwrap().iter().find(|p| p["name"] == "Mine").unwrap();
    assert_eq!(mine["group"], "Tests");
    assert_eq!(mine["builtin"], false);
    assert_eq!(mine["params"]["streaks"], json!(123.0));
    // changing the transition and saving under the same name replaces it
    s.execute("sequence.setTransition", json!({"transition": id, "params": {"streaks": 50.0}})).unwrap();
    s.execute("transitionPresets.save", json!({"transition": id, "name": "Mine"})).unwrap();
    assert_eq!(s.transition_presets.user.len(), 1);
    assert_eq!(s.transition_presets.user[0].params["streaks"], json!(50.0));
    // applying it brings the settings back
    s.execute("transitionPresets.apply", json!({"transition": id, "preset": "Clean Sweep"})).unwrap();
    s.execute("transitionPresets.apply", json!({"transition": id, "preset": "Mine"})).unwrap();
    assert_eq!(value_of(&s, id, "streaks"), 50.0);
    // built-ins cannot be replaced or deleted
    assert!(s.execute("transitionPresets.save", json!({"transition": id, "name": "Clean Sweep"})).is_err());
    assert!(s.execute("transitionPresets.delete", json!({"effect": "designer_wipe", "name": "Clean Sweep"})).is_err());
    s.execute("transitionPresets.delete", json!({"effect": "designer_wipe", "name": "Mine"})).unwrap();
    assert!(s.transition_presets.user.is_empty());
    assert!(s.execute("transitionPresets.apply", json!({"transition": id, "preset": "Mine"})).is_err());
    let _: Value = s.execute("transitionPresets.list", json!({})).unwrap();
}

#[test]
fn user_presets_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("fc-trpresets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut s, id) = with_wipe();
    s.transition_presets.set_dir(&dir);
    s.execute("transitionPresets.save", json!({"transition": id, "name": "Kept"})).unwrap();
    let mut again = crate::transition_presets::TransitionPresetLibrary::default();
    again.set_dir(&dir);
    assert_eq!(again.user.len(), 1);
    assert_eq!(again.user[0].name, "Kept");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_preset_builds_the_transition_it_describes() {
    let p = builtin_presets().into_iter().find(|p| p.name == "Neon Shards").unwrap();
    let e = crate::transition_presets::instance_of(&p).unwrap();
    assert_eq!(e.effect, "designer_wipe");
    assert_eq!(e.f64_at("angle", filmcraft_time::Tick::ZERO), 135.0);
    assert_eq!(e.f64_at("plateaus", filmcraft_time::Tick::ZERO), 6.0);
}

/// A sheet of the nine looks (rows = the three groups; columns = progress 0.25, 0.5, 0.75) for eyeballing:
/// `FILMCRAFT_TRANSITION_SHEETS=<dir> cargo test -p filmcraft-engine preset_sheet -- --ignored`.
#[test]
#[ignore]
fn preset_sheet() {
    let Some(dir) = std::env::var_os("FILMCRAFT_TRANSITION_SHEETS") else { return };
    let (cw, ch) = (320usize, 180usize);
    let presets = builtin_presets();
    let mut sheet = ::image::RgbaImage::new((cw * 3) as u32, (ch * presets.len()) as u32);
    for (r, p) in presets.iter().enumerate() {
        let e = crate::transition_presets::instance_of(p).unwrap();
        for (c, q) in [0.25f32, 0.5, 0.75].into_iter().enumerate() {
            let img = filmcraft_render::transitions::preview_thumbnail(&e, cw, ch, q);
            let px = img.over_black_rgba8();
            for y in 0..ch {
                for x in 0..cw {
                    let i = (y * cw + x) * 4;
                    sheet.put_pixel((c * cw + x) as u32, (r * ch + y) as u32, ::image::Rgba([px[i], px[i + 1], px[i + 2], 255]));
                }
            }
        }
    }
    sheet.save(std::path::Path::new(&dir).join("designer_presets.png")).unwrap();
}
