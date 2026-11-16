//! Remove and duplicate effects of a clip: one effect, several, or (with no `clip`) the effect selected in Effect Controls,
//! which is what the Delete key and the duplicate key of that panel run.

use filmcraft_project::{ClipId, EffectInstance};
use serde_json::{Value, json};

use crate::commands::{bad, clip_p, u64_p};
use crate::{EffectSel, EngineError, Result, Session};

fn effects_of(s: &Session, c: ClipId) -> Vec<EffectInstance> {
    s.active_sequence().and_then(|q| q.find_item(c)).map(|(_, it)| it.effects.clone()).unwrap_or_default()
}

/// The clip and the sorted effect indices: `clip` with `index` / `indices`, else the selected effect.
fn target(s: &Session, p: &Value, cmd: &str) -> Result<(ClipId, Vec<usize>)> {
    let list: Option<Vec<usize>> = p.get("indices").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|n| n as usize).collect());
    let one = u64_p(p, "index").map(|n| n as usize);
    let (clip, mut v) = match clip_p(p, "clip") {
        Some(c) => (c, list.or(one.map(|i| vec![i])).ok_or_else(|| bad(cmd, "need `index` or `indices`"))?),
        None => {
            let sel = s.state.selected_effect.as_ref().ok_or_else(|| bad(cmd, "select an effect in Effect Controls"))?;
            let i = sel.index(&effects_of(s, sel.clip)).ok_or_else(|| bad(cmd, "select an effect in Effect Controls"))?;
            (sel.clip, vec![i])
        }
    };
    v.sort_unstable();
    v.dedup();
    Ok((clip, v))
}

pub(crate) fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let (c, idxs) = target(s, p, "effects.remove")?;
    let effects = effects_of(s, c);
    // the selected effect: where it is, and its selection once the effects at `idxs` are gone
    let sel = s.state.selected_effect.clone().filter(|e| e.clip == c).and_then(|e| e.index(&effects));
    let rest: Vec<EffectInstance> = effects.iter().enumerate().filter(|(i, _)| !idxs.contains(i)).map(|(_, e)| e.clone()).collect();
    let after = sel.filter(|i| !idxs.contains(i)).and_then(|i| EffectSel::of(c, &rest, i - idxs.iter().filter(|x| **x < i).count()));
    s.edit_sequence("Remove Effect", |q, _, _| {
        let (_, it) = q.find_item_mut(c).ok_or(filmcraft_edit::EditError::NoItem(c))?;
        if idxs.iter().any(|i| it.effects.get(*i).and_then(|e| e.def()).is_some_and(|d| d.intrinsic)) {
            return Err(EngineError::Other("intrinsic effects cannot be removed".into()));
        }
        for i in idxs.iter().rev() {
            if *i < it.effects.len() {
                it.effects.remove(*i);
            }
        }
        Ok(())
    })?;
    if sel.is_some() {
        s.state.selected_effect = after;
    }
    Ok(Value::Null)
}

pub(crate) fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let (c, idxs) = target(s, p, "effects.duplicate")?;
    let mut made: Vec<usize> = Vec::new();
    s.edit_sequence("Duplicate Effect", |q, _, _| {
        let (_, it) = q.find_item_mut(c).ok_or(filmcraft_edit::EditError::NoItem(c))?;
        for i in &idxs {
            let e = it.effects.get(*i).ok_or_else(|| bad("effects.duplicate", format!("no effect {i}")))?;
            if e.def().is_some_and(|d| d.intrinsic) {
                return Err(EngineError::Other("intrinsic effects cannot be duplicated".into()));
            }
            if e.layer.is_some() {
                return Err(EngineError::Other("a graphic layer is duplicated from the Essential Graphics panel".into()));
            }
        }
        // each copy goes right after its original; the originals after it have moved down by the copies made before
        for (n, i) in idxs.iter().enumerate() {
            let at = i + n;
            let Some(orig) = it.effects.get(at) else { continue };
            let mut copy = orig.clone();
            copy.essential = false;
            it.effects.insert(at + 1, copy);
            made.push(at + 1);
        }
        Ok(())
    })?;
    if let Some(last) = made.last() {
        s.state.selected_effect = EffectSel::of(c, &effects_of(s, c), *last);
    }
    Ok(json!({"clip": c.0, "duplicated": made}))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    fn clip_with_effects(s: &mut Session) -> u64 {
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        for fx in ["gaussian_blur", "invert"] {
            s.execute("effects.apply", json!({"clips": [clip], "effect": fx})).unwrap();
        }
        clip
    }

    fn names(s: &Session, clip: u64) -> Vec<String> {
        let c = filmcraft_project::ClipId(clip);
        s.active_sequence().unwrap().find_item(c).unwrap().1.effects.iter().map(|e| e.effect.clone()).collect()
    }

    #[test]
    fn the_selected_effect_is_duplicated_then_deleted_and_undo_takes_each_back() {
        let mut s = Session::default();
        let clip = clip_with_effects(&mut s);
        let before = names(&s, clip);
        let blur = before.iter().position(|n| n == "gaussian_blur").unwrap();
        s.execute("effects.select", json!({"clip": clip, "effect": blur})).unwrap();
        let r = s.execute("effects.duplicate", json!({})).unwrap();
        assert_eq!(r["duplicated"], json!([blur + 1]));
        let after = names(&s, clip);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after[blur], "gaussian_blur");
        assert_eq!(after[blur + 1], "gaussian_blur", "the copy is right after the original");
        // the copy is the selected one: Delete takes it away, not the original
        let sel = s.state.selected_effect.clone().unwrap();
        assert_eq!(sel.instance, 1);
        s.execute("effects.remove", json!({})).unwrap();
        assert_eq!(names(&s, clip), before);
        assert!(s.state.selected_effect.is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(names(&s, clip).len(), before.len() + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(names(&s, clip), before);
    }

    #[test]
    fn several_effects_go_in_one_step_and_intrinsic_ones_and_no_selection_are_refused() {
        let mut s = Session::default();
        let clip = clip_with_effects(&mut s);
        let before = names(&s, clip);
        let blur = before.iter().position(|n| n == "gaussian_blur").unwrap();
        let inv = before.iter().position(|n| n == "invert").unwrap();
        s.execute("effects.remove", json!({"clip": clip, "indices": [blur, inv]})).unwrap();
        assert_eq!(names(&s, clip).len(), before.len() - 2);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(names(&s, clip), before);
        let dup = s.execute("effects.duplicate", json!({"clip": clip, "indices": [blur, inv]})).unwrap();
        assert_eq!(dup["duplicated"].as_array().map(Vec::len), Some(2));
        let n = names(&s, clip);
        assert_eq!(n.iter().filter(|x| *x == "gaussian_blur").count(), 2);
        assert_eq!(n.iter().filter(|x| *x == "invert").count(), 2);
        let motion = n.iter().position(|x| x == "motion").unwrap();
        assert!(s.execute("effects.remove", json!({"clip": clip, "index": motion})).is_err());
        assert!(s.execute("effects.duplicate", json!({"clip": clip, "index": motion})).is_err());
        s.execute("effects.select", json!({"none": true})).unwrap();
        assert!(s.execute("effects.remove", json!({})).is_err(), "nothing is selected");
        assert!(s.execute("effects.duplicate", json!({})).is_err());
    }
}
