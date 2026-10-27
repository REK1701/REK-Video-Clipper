//! Clear (Project panel ▸ Clear, Delete): what a Clear takes with it, where those items are used,
//! and the clearing itself.
//!
//! Clearing an item that sits on a timeline removes its clips from the timeline too (one undo
//! step brings it all back); it does not leave the media offline. The Project panel asks first:
//! `project.usage` lists the sequences using what is about to go, and the panel's dialog names them
//! before it runs `project.delete`.
//!
//! - `project.usage {items?}` (read-only): `{"items", "bins", "clips", "uses": [{item, name,
//!   sequence, sequenceName, clips}]}` for what a Clear of `items` (default: the Project panel's
//!   selection) would take: the items, the bins named and what is in them, and the subclips made
//!   from them. `uses` lists the clips in other sequences that would go.
//! - `project.delete {items?}` (in `commands.rs`) runs [`clear`].

use std::collections::{BTreeMap, HashSet};

use filmcraft_project::{BinId, ItemId, Project};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, always};
use crate::{Result, Session};

/// What a Clear of some ids takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    /// The outermost bins named (a bin inside another named bin goes with that one).
    pub bins: Vec<BinId>,
    /// Every item that goes: those named, those in the bins, and the subclips made from any of them.
    pub items: Vec<ItemId>,
}

/// The bins and items a Clear of `asked` takes. Bins and items share one id space; the project's own
/// top bin is never cleared.
pub fn targets(p: &Project, asked: &[ItemId]) -> Targets {
    let root = p.root.id;
    let named: Vec<BinId> = asked.iter().map(|i| BinId(i.0)).filter(|b| *b != root && p.root.find_bin(*b).is_some()).collect();
    let bins: Vec<BinId> =
        named.iter().copied().filter(|b| !named.iter().any(|o| o != b && p.root.find_bin(*o).is_some_and(|o| o.find_bin(*b).is_some()))).collect();
    let mut items: Vec<ItemId> = asked.iter().copied().filter(|i| !named.contains(&BinId(i.0))).collect();
    for b in &bins {
        if let Some(bin) = p.root.find_bin(*b) {
            bin.all_items(&mut items);
        }
    }
    items.sort_by_key(|i| i.0);
    items.dedup();
    // a subclip cannot outlive the clip it was made from
    let mut set: HashSet<ItemId> = items.iter().copied().filter(|i| p.item(*i).is_some()).collect();
    for _ in 0..=p.items.len() {
        let before = set.len();
        for (id, it) in p.items.iter() {
            if let filmcraft_project::ItemKind::Subclip { parent, .. } = &it.kind
                && set.contains(parent)
            {
                set.insert(*id);
            }
        }
        if set.len() == before {
            break;
        }
    }
    let mut items: Vec<ItemId> = set.into_iter().collect();
    items.sort_by_key(|i| i.0);
    Targets { bins, items }
}

/// Where `items` are used: a clip count per (item, sequence), for sequences that are not going
/// themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub item: ItemId,
    pub sequence: ItemId,
    pub clips: usize,
}

pub fn usage(p: &Project, items: &[ItemId]) -> Vec<Use> {
    let going: HashSet<ItemId> = items.iter().copied().collect();
    let mut out = Vec::new();
    for seq in p.sequences().filter(|q| !going.contains(&q.id)) {
        let Some(q) = seq.as_sequence() else { continue };
        let mut per: BTreeMap<u64, usize> = BTreeMap::new();
        for t in q.all_tracks() {
            for c in t.items.iter().filter(|c| going.contains(&c.item)) {
                *per.entry(c.item.0).or_default() += 1;
            }
        }
        out.extend(per.into_iter().map(|(item, clips)| Use { item: ItemId(item), sequence: seq.id, clips }));
    }
    out
}

/// Clear `asked`: the items and bins go, and so do the clips of them on any timeline (their
/// orphaned transitions too). One undo step.
pub fn clear(s: &mut Session, asked: &[ItemId]) -> Result<Value> {
    let Targets { bins, items: gone } = targets(&s.project, asked);
    let clips: usize = usage(&s.project, &gone).iter().map(|u| u.clips).sum();
    let going: HashSet<ItemId> = gone.iter().copied().collect();
    s.edit("Clear", |pr, st| {
        for b in &bins {
            pr.root.remove_bin(*b);
        }
        for i in &gone {
            pr.items.remove(i);
            pr.root.remove_item(*i);
        }
        let seq_ids: Vec<ItemId> = pr.sequences().map(|q| q.id).collect();
        for sid in seq_ids {
            if let Some(q) = pr.sequence_mut(sid) {
                for t in q.all_tracks_mut() {
                    t.items.retain(|x| !going.contains(&x.item));
                    filmcraft_edit::remove_orphan_transitions(t);
                }
            }
        }
        st.project_selection.clear();
        Ok(())
    })?;
    for i in &gone {
        s.media.remove(*i);
    }
    crate::relink::refresh(s);
    s.fix_state();
    Ok(json!({"items": gone.len(), "bins": bins.len(), "clips": clips}))
}

fn asked(s: &Session, p: &Value) -> Vec<ItemId> {
    p.get("items")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_u64().map(ItemId)).collect())
        .unwrap_or_else(|| s.state.project_selection.clone())
}

fn usage_command(s: &mut Session, p: &Value) -> Result<Value> {
    let t = targets(&s.project, &asked(s, p));
    let uses = usage(&s.project, &t.items);
    let name = |id: ItemId| s.project.item(id).map(|i| i.name.clone()).unwrap_or_default();
    Ok(json!({
        "items": t.items.len(),
        "bins": t.bins.len(),
        "clips": uses.iter().map(|u| u.clips).sum::<usize>(),
        "uses": uses.iter().map(|u| json!({"item": u.item.0, "name": name(u.item), "sequence": u.sequence.0, "sequenceName": name(u.sequence), "clips": u.clips})).collect::<Vec<_>>(),
    }))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "project.usage",
        label: "Where Items Are Used",
        menu: &[],
        shortcut: None,
        params: r#"{"items":[id]?}"#,
        enabled: always,
        run: usage_command,
        journal: false,
    }]
}
