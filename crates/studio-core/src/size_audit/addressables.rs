//! Addressables breakdown without the Addressables API: groups and their entries come from
//! `Assets/AddressableAssetsData/AssetGroups/*.asset` (YAML), built bundles from
//! `Library/com.unity.addressables/aa/<Platform>/` (local) and `ServerData/<Platform>/` (remote).
//! Bundles are matched to groups by Unity's default naming (`<groupname>_assets_all_<hash>.bundle`,
//! group name lower-cased with spaces removed).

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddrGroup {
    pub name: String,
    pub entries: usize,
    /// Bundles matched to this group: `(file name, bytes)`.
    pub bundles: Vec<(String, u64)>,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddrReport {
    pub installed: bool,
    pub groups: Vec<AddrGroup>,
    /// Bundles no group name matched (built-in shaders, mono scripts, custom naming).
    pub other_bundles: Vec<(String, u64)>,
    pub bundle_dirs: Vec<String>,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// `(group name, entry count)` from one group asset.
pub fn parse_group(yaml: &str) -> Option<(String, usize)> {
    let name = yaml.lines().find_map(|l| l.trim().strip_prefix("m_GroupName:").map(|v| v.trim().to_owned()))?;
    let entries = yaml.lines().filter(|l| l.trim_start().starts_with("- m_GUID:")).count();
    Some((name, entries))
}

/// Build the report for `platform` (`Android`, `StandaloneWindows64`, `iOS`, `WebGL`, … — the
/// Addressables build folder name). With `None`, every platform folder found is included.
pub fn report(project: &Path, platform: Option<&str>) -> AddrReport {
    let mut r = AddrReport::default();
    let groups_dir = project.join("Assets/AddressableAssetsData/AssetGroups");
    r.installed = groups_dir.is_dir();
    if let Ok(rd) = std::fs::read_dir(&groups_dir) {
        let mut groups: Vec<AddrGroup> = rd
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("asset"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| parse_group(&t))
            .map(|(name, entries)| AddrGroup { name, entries, ..Default::default() })
            .collect();
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        r.groups = groups;
    }
    let mut bundle_files: Vec<(String, u64)> = vec![];
    for base in [project.join("Library/com.unity.addressables/aa"), project.join("ServerData")] {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for plat in rd.flatten().filter(|e| e.path().is_dir()) {
            let pname = plat.file_name().to_string_lossy().into_owned();
            if platform.is_some_and(|p| !p.eq_ignore_ascii_case(&pname)) {
                continue;
            }
            r.bundle_dirs.push(crate::code_health::lints::rel(project, &plat.path()));
            for e in walkdir::WalkDir::new(plat.path()).into_iter().flatten() {
                if e.file_type().is_file() && e.path().extension().and_then(|x| x.to_str()) == Some("bundle") {
                    bundle_files.push((e.file_name().to_string_lossy().into_owned(), e.metadata().map(|m| m.len()).unwrap_or(0)));
                }
            }
        }
    }
    // longest group name first so "ui" does not steal "uiicons" bundles
    let mut order: Vec<usize> = (0..r.groups.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(norm(&r.groups[*i].name).len()));
    for (file, bytes) in bundle_files {
        let f = norm(&file);
        match order.iter().find(|i| {
            let g = norm(&r.groups[**i].name);
            !g.is_empty() && f.starts_with(&g)
        }) {
            Some(i) => {
                let g = &mut r.groups[*i];
                g.bytes += bytes;
                g.bundles.push((file, bytes));
            }
            None => r.other_bundles.push((file, bytes)),
        }
    }
    r.groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_and_bundles() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        assert!(!report(p, None).installed);
        std::fs::create_dir_all(p.join("Assets/AddressableAssetsData/AssetGroups")).unwrap();
        std::fs::write(
            p.join("Assets/AddressableAssetsData/AssetGroups/Default Local Group.asset"),
            "MonoBehaviour:\n  m_GroupName: Default Local Group\n  m_SerializeEntries:\n  - m_GUID: 0123456789abcdef0123456789abcdef\n    m_Address: Hero\n  - m_GUID: fedcba9876543210fedcba9876543210\n    m_Address: Rock\n",
        )
        .unwrap();
        std::fs::write(p.join("Assets/AddressableAssetsData/AssetGroups/UI.asset"), "MonoBehaviour:\n  m_GroupName: UI\n  m_SerializeEntries: []\n").unwrap();
        std::fs::write(p.join("Assets/AddressableAssetsData/AssetGroups/UI Icons.asset"), "MonoBehaviour:\n  m_GroupName: UI Icons\n  m_SerializeEntries:\n  - m_GUID: 11111111111111111111111111111111\n").unwrap();
        let aa = p.join("Library/com.unity.addressables/aa/Android/Android");
        std::fs::create_dir_all(&aa).unwrap();
        std::fs::write(aa.join("defaultlocalgroup_assets_all_3f2a.bundle"), vec![0u8; 3000]).unwrap();
        std::fs::write(aa.join("uiicons_assets_all_9c1d.bundle"), vec![0u8; 700]).unwrap();
        std::fs::write(aa.join("ui_assets_all_1b2c.bundle"), vec![0u8; 200]).unwrap();
        std::fs::write(aa.join("defaultlocalgroup_unitybuiltinassets_5e6f.bundle"), vec![0u8; 100]).unwrap();
        std::fs::write(aa.join("custom_name.bundle"), vec![0u8; 50]).unwrap();
        std::fs::create_dir_all(p.join("Library/com.unity.addressables/aa/WebGL")).unwrap();
        std::fs::write(p.join("Library/com.unity.addressables/aa/WebGL/ui_assets_all_x.bundle"), vec![0u8; 999]).unwrap();
        let r = report(p, Some("Android"));
        assert!(r.installed);
        let g: Vec<(&str, usize, u64)> = r.groups.iter().map(|g| (g.name.as_str(), g.entries, g.bytes)).collect();
        assert_eq!(g, vec![("Default Local Group", 2, 3100), ("UI Icons", 1, 700), ("UI", 0, 200)]);
        assert_eq!(r.other_bundles, vec![("custom_name.bundle".to_string(), 50)]);
        assert_eq!(report(p, None).groups.iter().find(|g| g.name == "UI").unwrap().bytes, 1199, "all platforms");
    }
}
