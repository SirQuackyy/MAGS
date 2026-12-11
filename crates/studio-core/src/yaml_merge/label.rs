//! Human-readable labels for merge conflicts: `Player/Sword › Transform › Local Position`,
//! values like `(0, 1, 0)` and references resolved to object / asset names.

use super::tree::{flow_field, split_kv};
use crate::review_diff::{parse_unity_yaml, GuidIndex, UnityObject};
use std::collections::HashMap;

pub struct Labeler<'g> {
    objects: HashMap<String, UnityObject>,
    guids: &'g GuidIndex,
}

fn fid(v: &str) -> Option<String> {
    flow_field(v, "fileID").filter(|f| f != "0")
}

/// `m_LocalPosition` → `Local Position`, `jumpHeight` → `Jump Height`.
pub fn pretty_key(k: &str) -> String {
    let k = k.strip_prefix("m_").unwrap_or(k).trim_start_matches('_');
    let mut out = String::new();
    let mut prev_lower = false;
    for (i, c) in k.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() && prev_lower {
            out.push(' ');
            out.push(c);
        } else if c == '_' {
            out.push(' ');
        } else {
            out.push(c);
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
    }
    out.trim().to_owned()
}

impl<'g> Labeler<'g> {
    /// Objects from the given versions; earlier texts win when a fileID is in several.
    pub fn new(texts: &[&str], guids: &'g GuidIndex) -> Self {
        let mut objects = HashMap::new();
        for t in texts {
            for o in parse_unity_yaml(t) {
                objects.entry(o.file_id.clone()).or_insert(o);
            }
        }
        Self { objects, guids }
    }

    fn get(&self, id: &str) -> Option<&UnityObject> {
        self.objects.get(id)
    }

    fn prop<'a>(o: &'a UnityObject, k: &str) -> Option<&'a str> {
        o.props.get(k).map(String::as_str)
    }

    fn go_name(&self, id: &str) -> String {
        match self.get(id) {
            Some(o) => match Self::prop(o, "m_Name").map(|n| n.trim_matches('"')).filter(|n| !n.is_empty()) {
                Some(n) => n.to_owned(),
                None if o.stripped => format!("prefab object {id}"),
                None => format!("#{id}"),
            },
            None => format!("#{id}"),
        }
    }

    fn transform_of(&self, go: &str) -> Option<&UnityObject> {
        self.objects.values().find(|o| matches!(o.class.as_str(), "Transform" | "RectTransform") && Self::prop(o, "m_GameObject").and_then(fid).as_deref() == Some(go))
    }

    /// `Root/Child/Grandchild` for a GameObject fileID.
    pub fn go_path(&self, go: &str) -> String {
        let mut parts = vec![self.go_name(go)];
        let mut cur = self.transform_of(go);
        for _ in 0..32 {
            let Some(t) = cur else { break };
            let Some(father) = Self::prop(t, "m_Father").and_then(fid) else { break };
            let Some(ft) = self.get(&father) else { break };
            let Some(owner) = Self::prop(ft, "m_GameObject").and_then(fid) else { break };
            parts.push(self.go_name(&owner));
            cur = Some(ft);
        }
        parts.reverse();
        parts.join("/")
    }

    fn component_name(&self, o: &UnityObject) -> String {
        if o.class == "MonoBehaviour" {
            if let Some(n) = Self::prop(o, "m_Script").and_then(|s| flow_field(s, "guid")).and_then(|g| self.guids.name(&g).map(str::to_owned)) {
                return n;
            }
        }
        o.class.clone()
    }

    fn prefab_name(&self, o: &UnityObject) -> Option<String> {
        o.props
            .iter()
            .find(|(k, _)| k.starts_with("m_Modification.m_Modifications[") && k.ends_with(":m_Name].value"))
            .map(|(_, v)| v.trim_matches('"').to_owned())
            .or_else(|| Self::prop(o, "m_SourcePrefab").and_then(|s| flow_field(s, "guid")).and_then(|g| self.guids.name(&g).map(str::to_owned)))
    }

    /// (group, label): the GameObject path the object belongs to, and the object's own label.
    pub fn object(&self, file_id: &str, class_hint: Option<&str>) -> (String, String) {
        let Some(o) = self.get(file_id) else {
            let c = class_hint.unwrap_or("object");
            return (format!("{c} #{file_id}"), format!("{c} #{file_id}"));
        };
        match o.class.as_str() {
            "GameObject" => {
                let p = self.go_path(file_id);
                (p.clone(), format!("{p} (GameObject)"))
            }
            "PrefabInstance" => {
                let n = format!("{} (prefab instance)", self.prefab_name(o).unwrap_or_else(|| format!("#{file_id}")));
                (n.clone(), n)
            }
            _ => match Self::prop(o, "m_GameObject").and_then(fid) {
                Some(go) => {
                    let p = self.go_path(&go);
                    (p.clone(), format!("{p} › {}", self.component_name(o)))
                }
                None => {
                    let comp = self.component_name(o);
                    let l = match Self::prop(o, "m_Name").map(|n| n.trim_matches('"')).filter(|n| !n.is_empty()) {
                        Some(n) => format!("\"{n}\" ({comp})"),
                        None => comp,
                    };
                    (l.clone(), l)
                }
            },
        }
    }

    fn ref_label(&self, key: &str) -> String {
        let (f, guid) = key.split_once('@').map(|(f, g)| (f, Some(g))).unwrap_or((key, None));
        if let Some(g) = guid {
            return self.guids.path(g).map(str::to_owned).unwrap_or_else(|| format!("asset {}…", &g[..g.len().min(8)]));
        }
        match self.get(f) {
            Some(o) if o.class == "GameObject" => self.go_name(f),
            Some(o) if matches!(o.class.as_str(), "Transform" | "RectTransform") => Self::prop(o, "m_GameObject").and_then(fid).map(|g| self.go_name(&g)).unwrap_or_else(|| format!("#{f}")),
            Some(o) => self.component_name(o),
            None if f == "0" => "none".into(),
            None => format!("#{f}"),
        }
    }

    /// Readable property path below the object (`Local Position`, `Children › Sword`).
    pub fn property(&self, path: &[String]) -> String {
        if path.len() <= 1 {
            return "whole object".into();
        }
        path[1..]
            .iter()
            .map(|seg| {
                if let Some(r) = seg.strip_prefix("ref:") {
                    self.ref_label(r)
                } else if let Some(r) = seg.strip_prefix("component:") {
                    format!("component {}", self.ref_label(r))
                } else if let Some(m) = seg.strip_prefix("mod:") {
                    let (target, pp) = m.split_once('|').unwrap_or(("", m));
                    let t = target.split_once('@').map(|(f, _)| f).unwrap_or(target);
                    format!("override {pp} (target #{t})")
                } else if let Some(k) = seg.strip_prefix("key:") {
                    k.to_owned()
                } else {
                    pretty_key(seg)
                }
            })
            .filter(|s| s != "Modification" && s != "Saved Properties")
            .collect::<Vec<_>>()
            .join(" › ")
    }

    /// `{x: 0, y: 1, z: 0}` → `(0, 1, 0)`; references → names; other values as written.
    pub fn pretty_value(&self, v: &str) -> String {
        let t = v.trim();
        if t.starts_with('{') && t.ends_with('}') {
            if t.contains("fileID:") {
                let key = super::tree::ref_key(t);
                return if key == "0" { "none".into() } else { self.ref_label(&key) };
            }
            for keys in [&["x", "y", "z", "w"][..], &["r", "g", "b", "a"][..]] {
                let vals: Vec<String> = keys.iter().filter_map(|k| flow_field(t, k)).collect();
                if vals.len() >= 2 {
                    let open = if keys[0] == "r" { "rgba(" } else { "(" };
                    return format!("{open}{})", vals.join(", "));
                }
            }
        }
        if t.is_empty() {
            return "(empty)".into();
        }
        t.to_owned()
    }

    /// One side of a conflict, readable.
    pub fn side(&self, lines: &Option<Vec<String>>, path: &[String]) -> String {
        let Some(l) = lines else { return "deleted".into() };
        if path.is_empty() {
            let props = l.iter().filter(|x| x.starts_with("  ") && !x.starts_with("   ")).count();
            let header = l.first().map(String::as_str).unwrap_or("");
            let stripped = if header.contains("stripped") { ", stripped" } else { "" };
            return format!("keep the object ({props} properties{stripped})");
        }
        if path.last().is_some_and(|s| s.starts_with("mod:")) {
            let value = l.iter().find_map(|x| x.trim_start().strip_prefix("value:")).map(str::trim).unwrap_or("");
            let obj = l.iter().find_map(|x| x.trim_start().strip_prefix("objectReference:")).map(str::trim).unwrap_or("{fileID: 0}");
            let r = self.pretty_value(obj);
            return if r == "none" { self.pretty_value(value) } else { r };
        }
        if l.len() == 1 {
            let raw = l[0].trim_start();
            let v = match split_kv(raw) {
                Some((_, v)) => v,
                None => raw.strip_prefix("- ").unwrap_or(raw),
            };
            return self.pretty_value(v);
        }
        // a list (order conflicts, children, components): its items in order
        let items: Vec<String> = l[1..]
            .iter()
            .filter_map(|x| x.trim_start().strip_prefix("- "))
            .map(|x| match split_kv(x) {
                Some((_, v)) => self.pretty_value(v),
                None => self.pretty_value(x),
            })
            .collect();
        if !items.is_empty() && l.len() == items.len() + 1 {
            return items.join(", ");
        }
        format!("{} lines", l.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_values_read_well() {
        assert_eq!(pretty_key("m_LocalPosition"), "Local Position");
        assert_eq!(pretty_key("jumpHeight"), "Jump Height");
        assert_eq!(pretty_key("_Color"), "Color");
        let g = GuidIndex::default();
        let l = Labeler::new(&[], &g);
        assert_eq!(l.pretty_value("{x: 0, y: 1, z: 0}"), "(0, 1, 0)");
        assert_eq!(l.pretty_value("{r: 1, g: 0.5, b: 0, a: 1}"), "rgba(1, 0.5, 0, 1)");
        assert_eq!(l.pretty_value("{fileID: 0}"), "none");
        assert_eq!(l.pretty_value(""), "(empty)");
    }
}
