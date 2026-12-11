//! Smart scene / prefab merge: a structural three-way merge for Unity YAML
//! (`.unity`, `.prefab`, `.asset`, `.mat`, `.controller`, …).
//!
//! * [`tree`] keeps every object and property as raw lines, so untouched parts are written
//!   back byte for byte (document order, `--- !u!` headers, `stripped` flags included).
//! * [`merge3`] merges objects by fileID, properties by key and identity lists
//!   (`m_Component`, `m_Children`, `m_Roots`, prefab `m_Modifications` per target +
//!   property path, material property lists) item by item. Only real conflicts remain:
//!   the same property changed differently, deleted on one side and changed on the other,
//!   or a list reordered differently on both sides.
//! * [`git::finish_merge`] plugs into the studio's merges (merge queue and "Merge into my
//!   project"): conflicts that merge structurally are completed automatically; real ones
//!   are parked as a session for the "Resolve scene conflicts" window. A file the parser
//!   cannot read falls back to the previous behaviour (merge aborted, conflict reported).

pub mod git;
mod label;
mod merge;
pub mod tree;

pub use git::{apply_session, discard_session, finish_merge, is_stale, list_sessions, load_session, SceneSession, SessionFile, SmartOutcome};
pub use merge::{merge3, Conflict, ConflictKind, MergeResult, Resolution};

use crate::review_diff::{summarize_unity_yaml, GuidIndex, YamlSummary};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Extensions of Unity's text-serialized assets the structural merge handles.
pub const EXTENSIONS: &[&str] = &["unity", "prefab", "asset", "mat", "controller", "overridecontroller", "anim", "playable", "mask", "lighting", "signal", "physicmaterial", "physicsmaterial2d", "terrainlayer", "spriteatlas"];

pub fn is_unity_yaml_path(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, e)| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// One conflict, ready to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictView {
    pub id: usize,
    pub kind: ConflictKind,
    /// `changed on both sides`, …
    pub kind_label: String,
    /// GameObject path the conflict belongs to (`Level/Player`), for grouping.
    pub group: String,
    /// `Level/Player › Transform`
    pub object: String,
    /// `Local Position`
    pub property: String,
    pub ours: String,
    pub theirs: String,
    pub base: Option<String>,
    /// The raw one-line value (prefilled into "Edit value") when the conflict is editable.
    pub edit_value: Option<String>,
    pub ours_raw: Vec<String>,
    pub theirs_raw: Vec<String>,
}

impl ConflictView {
    /// `Player › Transform › Local Position: yours (0, 1, 0) vs theirs (2, 1, 0)`
    pub fn headline(&self) -> String {
        format!("{} › {}: yours {} vs theirs {}", self.object, self.property, self.ours, self.theirs)
    }
}

/// Readable conflicts of one merge (labels from all three versions; script names from `guids`).
pub fn describe(r: &MergeResult, guids: &GuidIndex) -> Vec<ConflictView> {
    let texts: Vec<String> = [Some(r.ours.render()), Some(r.theirs.render()), r.base.as_ref().map(|b| b.render())].into_iter().flatten().collect();
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    let lab = label::Labeler::new(&refs, guids);
    r.conflicts
        .iter()
        .map(|c| {
            let (group, object) = lab.object(&c.doc, c.path.first().map(String::as_str));
            ConflictView {
                id: c.id,
                kind: c.kind,
                kind_label: c.kind.describe().to_owned(),
                group,
                object,
                property: lab.property(&c.path),
                ours: lab.side(&c.ours, &c.path),
                theirs: lab.side(&c.theirs, &c.path),
                base: c.base.as_ref().map(|_| lab.side(&c.base, &c.path)),
                edit_value: c.edit_prefix.as_ref().and_then(|_| Conflict::value_of(&c.ours).or_else(|| Conflict::value_of(&c.theirs))),
                ours_raw: c.ours.clone().unwrap_or_default(),
                theirs_raw: c.theirs.clone().unwrap_or_default(),
            }
        })
        .collect()
}

/// What the chosen result changes in *your* version (semantic summary, like the diff review).
pub fn preview(r: &MergeResult, res: &BTreeMap<usize, Resolution>, guids: &GuidIndex) -> Result<YamlSummary> {
    let merged = r.render(res)?;
    Ok(summarize_unity_yaml(&r.ours.render(), &merged, guids))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {fileID: 400}
  - component: {fileID: 500}
  m_Name: Level
--- !u!4 &400
Transform:
  m_GameObject: {fileID: 100}
  m_LocalPosition: {x: 0, y: 0, z: 0}
  m_Children:
  - {fileID: 210}
  m_Father: {fileID: 0}
--- !u!1 &200
GameObject:
  m_Component:
  - component: {fileID: 210}
  m_Name: Player
--- !u!4 &210
Transform:
  m_GameObject: {fileID: 200}
  m_LocalPosition: {x: 0, y: 1, z: 0}
  m_Children: []
  m_Father: {fileID: 400}
--- !u!114 &500
MonoBehaviour:
  m_GameObject: {fileID: 100}
  m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}
  speed: 5
";

    #[test]
    fn conflicts_read_like_sentences() {
        let ours = SCENE.replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 0, y: 1, z: 3}");
        let theirs = SCENE.replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 2, y: 1, z: 0}").replace("  speed: 5", "  speed: 7");
        let ours = ours.replace("  speed: 5", "  speed: 6");
        let r = merge3(Some(SCENE), &ours, &theirs).unwrap();
        let mut g = GuidIndex::default();
        g.insert("0123456789abcdef0123456789abcdef", "Assets/_Project/Scripts/LevelRules.cs");
        let v = describe(&r, &g);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].headline(), "Level/Player › Transform › Local Position: yours (0, 1, 3) vs theirs (2, 1, 0)");
        assert_eq!(v[0].group, "Level/Player");
        assert_eq!(v[0].edit_value.as_deref(), Some("{x: 0, y: 1, z: 3}"));
        assert_eq!(v[1].object, "Level › LevelRules");
        assert_eq!(v[1].property, "Speed");
        assert_eq!((v[1].ours.as_str(), v[1].theirs.as_str()), ("6", "7"));
        // preview: picking theirs for both changes two properties of your version
        let res = BTreeMap::from([(0, Resolution::Theirs), (1, Resolution::Theirs)]);
        let p = preview(&r, &res, &g).unwrap();
        assert_eq!(p.changed.len(), 2, "{p:?}");
        assert!(is_unity_yaml_path("Assets/Scenes/Main.unity") && is_unity_yaml_path("A/B.PREFAB") && !is_unity_yaml_path("A/B.cs"));
    }

    #[test]
    fn realistic_scene_round_trips() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/yaml_merge/SampleScene.unity")).unwrap();
        let r = merge3(Some(&text), &text, &text).unwrap();
        assert_eq!(r.clean_text().unwrap(), text);
        let f = tree::parse_file(&text).unwrap();
        assert!(f.docs.len() >= 8, "{}", f.docs.len());
        // independent edits on two objects of the real-looking scene merge cleanly
        let ours = text.replace("m_Name: Main Camera", "m_Name: Player Camera");
        let theirs = text.replace("m_Intensity: 1", "m_Intensity: 1.5");
        assert_ne!(theirs, text);
        let m = merge3(Some(&text), &ours, &theirs).unwrap();
        let out = m.clean_text().expect("clean");
        assert!(out.contains("m_Name: Player Camera") && out.contains("m_Intensity: 1.5"));
        assert_eq!(out.lines().count(), text.lines().count());
    }
}
