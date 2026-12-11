//! Structural three-way merge of Unity YAML (base / ours / theirs).
//!
//! Objects (documents) are matched by fileID, properties by key, and identity-keyed lists
//! (`m_Component`, `m_Children`, `m_Roots`, prefab `m_Modifications`, material property
//! lists) item by item. A part changed on one side only takes that side; a part changed
//! the same way on both sides is taken once; anything else becomes a [`Conflict`] that the
//! user resolves. Untouched parts are copied as raw lines, so the output keeps Unity's
//! exact formatting.

use super::tree::{indent_of, join_lines, parse_file, split_kv, Block, Doc, Item, Kind, YamlFile};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictKind {
    /// Changed differently on both sides.
    BothChanged,
    /// Added on both sides with different content.
    BothAdded,
    /// You deleted it; their side changed it.
    DeletedByUs,
    /// They deleted it; your side changed it.
    DeletedByThem,
    /// The list order changed differently on both sides (children / components).
    Reordered,
}

impl ConflictKind {
    pub fn describe(self) -> &'static str {
        match self {
            ConflictKind::BothChanged => "changed on both sides",
            ConflictKind::BothAdded => "added on both sides",
            ConflictKind::DeletedByUs => "deleted by you, changed by them",
            ConflictKind::DeletedByThem => "changed by you, deleted by them",
            ConflictKind::Reordered => "order changed on both sides",
        }
    }
}

/// One unresolved difference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub id: usize,
    /// fileID of the Unity object.
    pub doc: String,
    /// Item ids below the document (`["Transform", "m_LocalPosition"]`); empty for a whole object.
    pub path: Vec<String>,
    pub kind: ConflictKind,
    pub base: Option<Vec<String>>,
    pub ours: Option<Vec<String>>,
    pub theirs: Option<Vec<String>>,
    /// `"  m_LocalPosition: "` when both sides are one-line `key: value` entries (the value
    /// can then be edited by hand).
    pub edit_prefix: Option<String>,
}

impl Conflict {
    /// The value part of a one-line side (`{x: 0, y: 1, z: 0}`).
    pub fn value_of(lines: &Option<Vec<String>>) -> Option<String> {
        let l = lines.as_ref()?;
        if l.len() != 1 {
            return None;
        }
        split_kv(&l[0]).map(|(_, v)| v.to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "pick", content = "value", rename_all = "kebab-case")]
pub enum Resolution {
    Ours,
    Theirs,
    /// Replace the value of a one-line `key: value` entry (only for [`Conflict::edit_prefix`]).
    Edit(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Lines(Vec<String>),
    Conflict(usize),
}

/// Result of [`merge3`]: a clean text, or segments + conflicts awaiting resolutions.
#[derive(Debug, Clone)]
pub struct MergeResult {
    segs: Vec<Seg>,
    pub conflicts: Vec<Conflict>,
    crlf: bool,
    trailing_newline: bool,
    /// Parsed sides (labels, previews).
    pub base: Option<YamlFile>,
    pub ours: YamlFile,
    pub theirs: YamlFile,
}

impl MergeResult {
    pub fn is_clean(&self) -> bool {
        self.conflicts.is_empty()
    }

    /// The merged text; every conflict needs a resolution.
    pub fn render(&self, res: &BTreeMap<usize, Resolution>) -> Result<String> {
        let mut lines: Vec<String> = vec![];
        let mut missing = vec![];
        for s in &self.segs {
            match s {
                Seg::Lines(l) => lines.extend(l.iter().cloned()),
                Seg::Conflict(i) => {
                    let c = &self.conflicts[*i];
                    match res.get(i) {
                        Some(Resolution::Ours) => lines.extend(c.ours.iter().flatten().cloned()),
                        Some(Resolution::Theirs) => lines.extend(c.theirs.iter().flatten().cloned()),
                        Some(Resolution::Edit(v)) => match &c.edit_prefix {
                            Some(p) => {
                                if v.contains('\n') {
                                    bail!("conflict {i}: the edited value must be one line");
                                }
                                lines.push(format!("{p}{}", v.trim()));
                            }
                            None => bail!("conflict {i} cannot be edited by hand (pick a side)"),
                        },
                        None => missing.push(*i),
                    }
                }
            }
        }
        if !missing.is_empty() {
            bail!("{} conflict(s) still need a choice", missing.len());
        }
        Ok(join_lines(&lines, self.crlf, self.trailing_newline))
    }

    /// The merged text when there are no conflicts.
    pub fn clean_text(&self) -> Option<String> {
        self.is_clean().then(|| self.render(&BTreeMap::new()).ok()).flatten()
    }
}

struct Ctx {
    conflicts: Vec<Conflict>,
    doc: String,
}

impl Ctx {
    fn conflict(&mut self, path: &[String], kind: ConflictKind, b: Option<&[String]>, o: Option<&[String]>, t: Option<&[String]>) -> Seg {
        let one_line_kv = |l: Option<&[String]>| l.filter(|l| l.len() == 1).and_then(|l| split_kv(&l[0]).filter(|(_, v)| !v.is_empty()).map(|(k, _)| (k.to_owned(), indent_of(&l[0]))));
        let edit_prefix = match (one_line_kv(o), one_line_kv(t)) {
            (Some((k1, i1)), Some((k2, i2))) if k1 == k2 && i1 == i2 => Some(format!("{}{k1}: ", " ".repeat(i1))),
            _ => None,
        };
        let id = self.conflicts.len();
        self.conflicts.push(Conflict {
            id,
            doc: self.doc.clone(),
            path: path.to_vec(),
            kind,
            base: b.map(<[String]>::to_vec),
            ours: o.map(<[String]>::to_vec),
            theirs: t.map(<[String]>::to_vec),
            edit_prefix,
        });
        Seg::Conflict(id)
    }
}

fn lines_of(i: Option<&Item>) -> Option<&[String]> {
    i.map(|i| i.lines.as_slice())
}

/// Blocks that can be merged item by item: keyed (identities unique) and of compatible kinds.
fn mergeable(b: Option<&Block>, o: &Block, t: &Block) -> bool {
    let kinds: Vec<Kind> = [Some(o), Some(t), b].into_iter().flatten().map(|x| x.kind).filter(|k| *k != Kind::Empty).collect();
    if kinds.windows(2).any(|w| w[0] != w[1]) {
        return false;
    }
    [Some(o), Some(t), b].into_iter().flatten().all(Block::keyed)
}

/// Insert the items only `secondary` has into `primary`'s order, each after its nearest
/// predecessor in `secondary`. `secondary_first`: at the same spot, the secondary's new items
/// go before the primary's new items (so your additions always come first).
fn weave<'a>(primary: &[&'a str], secondary: &[&'a str], secondary_first: bool) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = primary.to_vec();
    for (i, id) in secondary.iter().enumerate() {
        if out.contains(id) {
            continue;
        }
        let mut pos = secondary[..i].iter().rev().find_map(|p| out.iter().position(|x| x == p)).map(|p| p + 1).unwrap_or(0);
        if !secondary_first {
            while pos < out.len() && !secondary.contains(&out[pos]) {
                pos += 1;
            }
        }
        out.insert(pos, id);
    }
    out
}

/// Merged item order. `Err(())` when a list was reordered differently on both sides.
fn merged_order<'a>(b: Option<&'a Block>, o: &'a Block, t: &'a Block, list: bool) -> Result<Vec<&'a str>, ()> {
    let (bo, oo, to) = (b.map(Block::ids).unwrap_or_default(), o.ids(), t.ids());
    if !list {
        return Ok(weave(&oo, &to, false));
    }
    let in_all: HashSet<&str> = bo.iter().copied().filter(|i| oo.contains(i) && to.contains(i)).collect();
    let seq = |v: &[&'a str]| v.iter().copied().filter(|i| in_all.contains(i)).collect::<Vec<_>>();
    let (sb, so, st) = (seq(&bo), seq(&oo), seq(&to));
    if st == sb || st == so {
        Ok(weave(&oo, &to, false)) // theirs kept the order (or both reordered alike): yours wins
    } else if so == sb {
        Ok(weave(&to, &oo, true)) // only they reordered: their order, your additions first
    } else {
        Err(())
    }
}

fn merge_block(b: Option<&Block>, o: &Block, t: &Block, path: &[String], ctx: &mut Ctx) -> Result<Vec<Seg>, ()> {
    let list = o.kind == Kind::List || t.kind == Kind::List;
    let order = merged_order(b, o, t, list)?;
    let mut segs = vec![];
    for id in order {
        let mut p = path.to_vec();
        p.push(id.to_owned());
        segs.extend(merge_item(b.and_then(|b| b.get(id)), o.get(id), t.get(id), &p, ctx));
    }
    Ok(segs)
}

/// `"  m_Children: []"` / `"  m_Children:"` → `"  m_Children:"` prefix.
fn key_prefix(head: &str) -> Option<String> {
    let (k, _) = split_kv(head)?;
    Some(format!("{}{k}:", " ".repeat(indent_of(head))))
}

fn merge_item(b: Option<&Item>, o: Option<&Item>, t: Option<&Item>, path: &[String], ctx: &mut Ctx) -> Vec<Seg> {
    let (bl, ol, tl) = (lines_of(b), lines_of(o), lines_of(t));
    let take = |l: Option<&[String]>| l.map(|l| vec![Seg::Lines(l.to_vec())]).unwrap_or_default();
    if ol == tl {
        return take(ol);
    }
    if bl == ol {
        return take(tl);
    }
    if bl == tl {
        return take(ol);
    }
    match (o, t) {
        (Some(oi), Some(ti)) => {
            if let (Some(oc), Some(tc)) = (&oi.child, &ti.child) {
                let bc = b.and_then(|b| b.child.as_ref());
                let same_key = key_prefix(oi.head()).is_some() && key_prefix(oi.head()) == key_prefix(ti.head());
                if same_key && (b.is_none() || bc.is_some()) && mergeable(bc, oc, tc) {
                    if let Ok(segs) = merge_block(bc, oc, tc, path, ctx) {
                        let prefix = key_prefix(oi.head()).expect("checked");
                        let empty = segs.iter().all(|s| matches!(s, Seg::Lines(l) if l.is_empty()));
                        let head = if empty {
                            let kind = [Some(oc), Some(tc), bc].into_iter().flatten().map(|x| x.kind).find(|k| *k != Kind::Empty).unwrap_or(Kind::List);
                            format!("{prefix} {}", if kind == Kind::Map { "{}" } else { "[]" })
                        } else {
                            prefix
                        };
                        let mut out = vec![Seg::Lines(vec![head])];
                        out.extend(segs);
                        return out;
                    }
                    // reordered on both sides: the whole list is one choice
                    return vec![ctx.conflict(path, ConflictKind::Reordered, bl, ol, tl)];
                }
            }
            let kind = if b.is_some() { ConflictKind::BothChanged } else { ConflictKind::BothAdded };
            vec![ctx.conflict(path, kind, bl, ol, tl)]
        }
        (None, Some(_)) => vec![ctx.conflict(path, ConflictKind::DeletedByUs, bl, ol, tl)],
        (Some(_), None) => vec![ctx.conflict(path, ConflictKind::DeletedByThem, bl, ol, tl)],
        (None, None) => vec![],
    }
}

fn header_merge(b: Option<&Doc>, o: &Doc, t: &Doc) -> Option<Option<String>> {
    let (bh, oh, th) = (b.map(|d| &d.header), &o.header, &t.header);
    if oh == th || Some(oh) == bh {
        Some(th.clone())
    } else if Some(th) == bh {
        Some(oh.clone())
    } else {
        None
    }
}

fn merge_doc(b: Option<&Doc>, o: Option<&Doc>, t: Option<&Doc>, ctx: &mut Ctx) -> Vec<Seg> {
    let (bl, ol, tl) = (b.map(Doc::lines), o.map(Doc::lines), t.map(Doc::lines));
    let take = |l: Option<Vec<String>>| l.map(|l| vec![Seg::Lines(l)]).unwrap_or_default();
    if ol == tl {
        return take(ol);
    }
    if bl == ol {
        return take(tl);
    }
    if bl == tl {
        return take(ol);
    }
    match (o, t) {
        (Some(od), Some(td)) => {
            let bt = b.map(|d| &d.tree);
            if let Some(header) = header_merge(b, od, td) {
                if (b.is_none() || bt.is_some()) && mergeable(bt, &od.tree, &td.tree) {
                    if let Ok(segs) = merge_block(bt, &od.tree, &td.tree, &[], ctx) {
                        let mut out = vec![];
                        if let Some(h) = header {
                            out.push(Seg::Lines(vec![h]));
                        }
                        out.extend(segs);
                        return out;
                    }
                }
            }
            let kind = if b.is_some() { ConflictKind::BothChanged } else { ConflictKind::BothAdded };
            vec![ctx.conflict(&[], kind, bl.as_deref(), ol.as_deref(), tl.as_deref())]
        }
        (None, Some(_)) => vec![ctx.conflict(&[], ConflictKind::DeletedByUs, bl.as_deref(), ol.as_deref(), tl.as_deref())],
        (Some(_), None) => vec![ctx.conflict(&[], ConflictKind::DeletedByThem, bl.as_deref(), ol.as_deref(), tl.as_deref())],
        (None, None) => vec![],
    }
}

/// Object order: yours, with objects only they added placed after their predecessor.
fn doc_order<'a>(o: &'a YamlFile, t: &'a YamlFile) -> Vec<&'a str> {
    let oo: Vec<&str> = o.docs.iter().map(|d| d.id.as_str()).collect();
    let to: Vec<&str> = t.docs.iter().map(|d| d.id.as_str()).collect();
    weave(&oo, &to, false)
}

/// Three-way merge of a Unity YAML file. `base` is `None` when both sides added the file.
pub fn merge3(base: Option<&str>, ours: &str, theirs: &str) -> Result<MergeResult> {
    let bf = base.map(parse_file).transpose()?;
    let of = parse_file(ours)?;
    let tf = parse_file(theirs)?;
    for (name, f, text) in [("yours", &of, ours), ("theirs", &tf, theirs)] {
        if f.render() != text {
            bail!("the {name} version does not round-trip through the structural parser");
        }
    }
    let mut ctx = Ctx { conflicts: vec![], doc: String::new() };
    let mut segs = vec![];
    // preamble (`%YAML`, `%TAG`): one side's change wins, yours on a tie
    let bp = bf.as_ref().map(|f| &f.preamble);
    let pre = if Some(&of.preamble) == bp { tf.preamble.clone() } else { of.preamble.clone() };
    segs.push(Seg::Lines(pre));
    for id in doc_order(&of, &tf) {
        ctx.doc = id.to_owned();
        segs.extend(merge_doc(bf.as_ref().and_then(|f| f.get(id)), of.get(id), tf.get(id), &mut ctx));
    }
    let segs = segs.into_iter().filter(|s| !matches!(s, Seg::Lines(l) if l.is_empty())).collect();
    Ok(MergeResult { segs, conflicts: ctx.conflicts, crlf: of.crlf, trailing_newline: of.trailing_newline || tf.trailing_newline, base: bf, ours: of, theirs: tf })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const BASE: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 400}
  - component: {fileID: 500}
  m_Layer: 0
  m_Name: Player
  m_IsActive: 1
--- !u!4 &400
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 100}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 1, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
--- !u!114 &500
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 100}
  m_Enabled: 1
  m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}
  speed: 5
  jumpHeight: 2
";

    fn edit(s: &str, from: &str, to: &str) -> String {
        assert!(s.contains(from), "{from}");
        s.replacen(from, to, 1)
    }

    #[test]
    fn identical_sides_round_trip_byte_for_byte() {
        let r = merge3(Some(BASE), BASE, BASE).unwrap();
        assert!(r.is_clean());
        assert_eq!(r.clean_text().unwrap(), BASE);
        let crlf = BASE.replace('\n', "\r\n");
        assert_eq!(merge3(Some(&crlf), &crlf, &crlf).unwrap().clean_text().unwrap(), crlf);
    }

    #[test]
    fn independent_property_edits_merge_cleanly() {
        let ours = edit(BASE, "m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 3, y: 1, z: 0}");
        let theirs = edit(BASE, "m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}", "m_LocalRotation: {x: 0, y: 0.7071068, z: 0, w: 0.7071068}");
        let theirs = edit(&theirs, "  speed: 5", "  speed: 8");
        let r = merge3(Some(BASE), &ours, &theirs).unwrap();
        assert!(r.is_clean(), "{:?}", r.conflicts);
        let out = r.clean_text().unwrap();
        assert!(out.contains("m_LocalPosition: {x: 3, y: 1, z: 0}") && out.contains("y: 0.7071068") && out.contains("speed: 8"));
        // only the edited lines differ from the base
        let diff = BASE.lines().zip(out.lines()).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 3);
        assert_eq!(out.lines().count(), BASE.lines().count());
    }

    #[test]
    fn same_property_changed_differently_is_a_conflict() {
        let ours = edit(BASE, "  speed: 5", "  speed: 6");
        let theirs = edit(BASE, "  speed: 5", "  speed: 9");
        let r = merge3(Some(BASE), &ours, &theirs).unwrap();
        assert_eq!(r.conflicts.len(), 1);
        let c = &r.conflicts[0];
        assert_eq!((c.doc.as_str(), c.kind), ("500", ConflictKind::BothChanged));
        assert_eq!(c.path, ["MonoBehaviour", "speed"]);
        assert_eq!(c.edit_prefix.as_deref(), Some("  speed: "));
        assert_eq!(Conflict::value_of(&c.theirs).as_deref(), Some("9"));
        assert!(r.render(&BTreeMap::new()).is_err(), "unresolved");
        let mine = r.render(&BTreeMap::from([(0, Resolution::Ours)])).unwrap();
        assert_eq!(mine, ours);
        let edited = r.render(&BTreeMap::from([(0, Resolution::Edit("7".into()))])).unwrap();
        assert_eq!(edited, edit(BASE, "  speed: 5", "  speed: 7"));
        // the same change on both sides is no conflict
        assert!(merge3(Some(BASE), &ours, &ours).unwrap().is_clean());
    }

    const CHILD_GO: &str = "--- !u!1 &200
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {fileID: 201}
  m_Name: Sword
--- !u!4 &201
Transform:
  m_GameObject: {fileID: 200}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_Children: []
  m_Father: {fileID: 400}
";

    const CHILD_GO2: &str = "--- !u!1 &300
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {fileID: 301}
  m_Name: Shield
--- !u!4 &301
Transform:
  m_GameObject: {fileID: 300}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_Children: []
  m_Father: {fileID: 400}
";

    #[test]
    fn objects_added_on_both_sides_merge_with_both_children() {
        let ours = edit(BASE, "  m_Children: []", "  m_Children:\n  - {fileID: 201}") + CHILD_GO;
        let theirs = edit(BASE, "  m_Children: []", "  m_Children:\n  - {fileID: 301}") + CHILD_GO2;
        let r = merge3(Some(BASE), &ours, &theirs).unwrap();
        assert!(r.is_clean(), "{:?}", r.conflicts);
        let out = r.clean_text().unwrap();
        assert!(out.contains("  m_Children:\n  - {fileID: 201}\n  - {fileID: 301}\n"), "{out}");
        assert!(out.contains("m_Name: Sword") && out.contains("m_Name: Shield"));
        assert!(out.find("&200").unwrap() < out.find("&300").unwrap());
        // the merged file parses and keeps every object exactly once
        let f = parse_file(&out).unwrap();
        assert_eq!(f.docs.len(), 7);
    }

    #[test]
    fn delete_vs_modify_is_a_conflict_and_plain_deletes_apply() {
        let with_child = edit(BASE, "  m_Children: []", "  m_Children:\n  - {fileID: 201}") + CHILD_GO;
        // they deleted the Sword, you renamed it
        let ours = edit(&with_child, "m_Name: Sword", "m_Name: Blade");
        let theirs = BASE.to_owned();
        let r = merge3(Some(&with_child), &ours, &theirs).unwrap();
        let kinds: Vec<_> = r.conflicts.iter().map(|c| (c.doc.as_str(), c.kind)).collect();
        assert_eq!(kinds, [("200", ConflictKind::DeletedByThem)]);
        // resolving with "theirs" deletes the object; the unchanged transform 201 was deleted cleanly
        let out = r.render(&BTreeMap::from([(0, Resolution::Theirs)])).unwrap();
        assert_eq!(out, BASE);
        let keep = r.render(&BTreeMap::from([(0, Resolution::Ours)])).unwrap();
        assert!(keep.contains("m_Name: Blade"));
        // a deletion against an untouched side is simply applied
        let r2 = merge3(Some(&with_child), &with_child, BASE).unwrap();
        assert_eq!(r2.clean_text().unwrap(), BASE);
    }

    #[test]
    fn component_order_changed_on_both_sides_conflicts() {
        let three = edit(BASE, "  - component: {fileID: 500}", "  - component: {fileID: 500}\n  - component: {fileID: 600}");
        let ours = edit(&three, "  - component: {fileID: 400}\n  - component: {fileID: 500}\n  - component: {fileID: 600}", "  - component: {fileID: 400}\n  - component: {fileID: 600}\n  - component: {fileID: 500}");
        let theirs = edit(&three, "  - component: {fileID: 400}\n  - component: {fileID: 500}\n  - component: {fileID: 600}", "  - component: {fileID: 500}\n  - component: {fileID: 400}\n  - component: {fileID: 600}");
        let r = merge3(Some(&three), &ours, &theirs).unwrap();
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.conflicts[0].kind, ConflictKind::Reordered);
        assert_eq!(r.conflicts[0].path, ["GameObject", "m_Component"]);
        // one side reordering is taken as is
        assert_eq!(merge3(Some(&three), &ours, &three).unwrap().clean_text().unwrap(), ours);
    }

    const PREFAB_BASE: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1001 &700
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    serializedVersion: 3
    m_TransformParent: {fileID: 0}
    m_Modifications:
    - target: {fileID: 1, guid: aaaabbbbccccddddeeeeffff00001111, type: 3}
      propertyPath: m_Name
      value: Door
      objectReference: {fileID: 0}
    - target: {fileID: 4, guid: aaaabbbbccccddddeeeeffff00001111, type: 3}
      propertyPath: m_LocalPosition.x
      value: 0
      objectReference: {fileID: 0}
    m_RemovedComponents: []
  m_SourcePrefab: {fileID: 100100000, guid: aaaabbbbccccddddeeeeffff00001111, type: 3}
";

    #[test]
    fn prefab_overrides_merge_per_target_and_property() {
        let ours = edit(PREFAB_BASE, "      value: Door", "      value: Gate");
        let theirs = edit(
            PREFAB_BASE,
            "      propertyPath: m_LocalPosition.x\n      value: 0\n      objectReference: {fileID: 0}\n",
            "      propertyPath: m_LocalPosition.x\n      value: 4\n      objectReference: {fileID: 0}\n    - target: {fileID: 4, guid: aaaabbbbccccddddeeeeffff00001111, type: 3}\n      propertyPath: m_LocalPosition.z\n      value: 2\n      objectReference: {fileID: 0}\n",
        );
        let r = merge3(Some(PREFAB_BASE), &ours, &theirs).unwrap();
        assert!(r.is_clean(), "{:?}", r.conflicts);
        let out = r.clean_text().unwrap();
        assert!(out.contains("value: Gate") && out.contains("value: 4") && out.contains("m_LocalPosition.z"));
        // the same override changed both ways conflicts, labelled by target + property path
        let theirs2 = edit(PREFAB_BASE, "      value: Door", "      value: Hatch");
        let r = merge3(Some(PREFAB_BASE), &ours, &theirs2).unwrap();
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.conflicts[0].path.last().unwrap(), "mod:1@aaaabbbbccccddddeeeeffff00001111|m_Name");
        assert!(r.conflicts[0].edit_prefix.is_none(), "multi-line override: pick a side");
    }

    #[test]
    fn untouched_objects_are_copied_verbatim_even_with_odd_spacing() {
        // a hand-edited object with unusual spacing survives untouched
        let base = BASE.replace("  m_Layer: 0", "  m_Layer:    0   ");
        let ours = edit(&base, "  speed: 5", "  speed: 6");
        let r = merge3(Some(&base), &ours, &base).unwrap();
        assert_eq!(r.clean_text().unwrap(), ours);
        assert!(r.clean_text().unwrap().contains("  m_Layer:    0   "));
    }

    #[test]
    fn both_added_same_file_without_base() {
        let r = merge3(None, BASE, BASE).unwrap();
        assert_eq!(r.clean_text().unwrap(), BASE);
        let theirs = edit(BASE, "  speed: 5", "  speed: 1");
        let r = merge3(None, BASE, &theirs).unwrap();
        assert_eq!(r.conflicts.len(), 1);
        assert_eq!(r.conflicts[0].kind, ConflictKind::BothAdded);
    }
}
