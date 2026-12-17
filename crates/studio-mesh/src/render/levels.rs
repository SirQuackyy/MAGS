//! An explicit preview filter for authored _LOD0, _LOD1, … peers. We cannot
//! infer runtime transition distances or a Unity LODGroup from a source asset.
use crate::Scene;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedLevels {
    pub triangles: Vec<usize>,
    pub groups: usize,
    pub common: usize,
    slots: Vec<Option<u8>>,
}

fn suffix(name: &str) -> Option<(&str, u8)> {
    let (stem, tag) = name.rsplit_once('_')?;
    let [l, o, d, level @ b'0'..=b'7'] = *tag.as_bytes() else {
        return None;
    };
    (!stem.trim().is_empty() && [l, o, d].eq_ignore_ascii_case(b"lod"))
        .then(|| (stem, level - b'0'))
}

impl NamedLevels {
    /// Only combine unambiguous sibling groups with the same complete chain.
    /// Untagged geometry stays visible, even when switching to the last level.
    pub fn detect(scene: &Scene) -> Option<Self> {
        let mut chains = BTreeMap::new();
        let mut common = 0usize;
        let mut counts = [0usize; 8];
        let mut slots = Vec::with_capacity(scene.meshes.len());
        for mesh in &scene.meshes {
            let node = scene.nodes.get(mesh.node)?;
            let tag = match (suffix(&node.name), suffix(&mesh.name)) {
                (Some(a), Some(b)) if a.1 != b.1 => return None,
                (Some(a), _) | (_, Some(a)) => Some(a),
                _ => None,
            };
            let Some((name, idx)) = tag else {
                common = common.checked_add(mesh.triangle_count())?;
                slots.push(None);
                continue;
            };
            let mask = chains.entry((node.parent, name)).or_insert(0u8);
            let bit = 1u8 << idx;
            if *mask & bit != 0 || mesh.triangle_count() == 0 {
                return None;
            }
            *mask |= bit;
            slots.push(Some(idx));
            let count = &mut counts[usize::from(idx)];
            *count = count.checked_add(mesh.triangle_count())?;
        }
        let mask = *chains.values().next()?;
        let n = mask.count_ones() as usize;
        if n < 2 || mask.trailing_ones() as usize != n || chains.values().any(|m| *m != mask) {
            return None;
        }
        let triangles = counts[..n]
            .iter()
            .map(|v| v.checked_add(common))
            .collect::<Option<_>>()?;
        Some(Self {
            triangles,
            groups: chains.len(),
            common,
            slots,
        })
    }

    pub(super) fn visible(&self, mesh: usize, level: usize) -> bool {
        self.slots[mesh].is_none_or(|i| usize::from(i) == level)
    }
}
