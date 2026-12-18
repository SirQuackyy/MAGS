//! Compare serialized references in two Git trees even for clean merges.
//! Native/imported subobjects are verified by Unity, never guessed from text.
use super::*;
use anyhow::ensure;
use git2::{ObjectType, Oid, Repository};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
type Files = BTreeMap<String, Oid>;
pub(super) const UNITY_ROOTS: [&str; 3] = ["Assets", "Packages", "ProjectSettings"];

fn list(repo: &Repository, tree: &git2::Tree<'_>, prefix: &str, files: &mut Files) -> Result<()> {
    for e in tree.iter() {
        let path = format!("{prefix}{}", e.name().context("Invalid project path")?);
        match e.kind() {
            Some(ObjectType::Tree) => {
                list(repo, &repo.find_tree(e.id())?, &format!("{path}/"), files)?
            }
            Some(ObjectType::Blob) if matches!(e.filemode(), 0o100644 | 0o100755) => {
                files.insert(path, e.id());
            }
            _ => bail!("Project object {path} needs native validation"),
        }
    }
    Ok(())
}
pub(super) fn files(
    repo: &Repository,
    id: &str,
    roots: impl IntoIterator<Item = &'static str>,
) -> Result<Files> {
    let tree = repo.find_commit(id.parse()?)?.tree()?;
    let mut out = Files::new();
    for root in roots {
        let Some(entry) = tree.get_name(root) else {
            continue;
        };
        ensure!(
            entry.kind() == Some(ObjectType::Tree),
            "Expected a directory at {root}"
        );
        list(
            repo,
            &repo.find_tree(entry.id())?,
            &format!("{root}/"),
            &mut out,
        )?;
    }
    Ok(out)
}
static OBJECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^--- !u![0-9]+ &(-?[0-9]+)").unwrap());
static REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{\s*fileID:\s*(-?\d+)(?:,\s*guid:\s*([a-fA-F0-9]{32}))?[^}\n]*\}").unwrap()
});
#[derive(Default)]
struct Graph {
    owners: BTreeMap<String, String>,
    ids: BTreeMap<String, BTreeSet<String>>,
    refs: Vec<(String, Option<String>, String)>,
    issues: BTreeSet<String>,
}
fn graph(repo: &Repository, f: &Files) -> Result<Graph> {
    let mut g = Graph::default();
    for (p, oid) in f {
        if let Some(asset) = p.strip_suffix(".meta") {
            let b = repo.find_blob(*oid)?;
            let guid = std::str::from_utf8(b.content())?
                .lines()
                .find_map(|s| s.strip_prefix("guid: "))
                .map(str::trim);
            if let Some(guid) =
                guid.filter(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                if let Some(other) = g.owners.insert(guid.to_ascii_lowercase(), asset.into()) {
                    g.issues
                        .insert(format!("Duplicate GUID {guid} in {asset} and {other}"));
                }
            } else {
                g.issues.insert(format!("Missing or invalid GUID in {p}"));
            }
            let dir = format!("{asset}/");
            // Git does not keep empty directories. A folder importer can legitimately
            // be the only surviving entry, including when all children are ignored.
            let folder = std::str::from_utf8(b.content())?
                .lines()
                .any(|line| line.trim_end() == "folderAsset: yes");
            if !folder
                && !f.contains_key(asset)
                && !f
                    .range(dir.clone()..)
                    .next()
                    .is_some_and(|(k, _)| k.starts_with(&dir))
            {
                g.issues.insert(format!("Orphan importer {p}"));
            }
            continue;
        }
        if p.starts_with("Assets/")
            && !p
                .split('/')
                .any(|part| part.starts_with('.') || part.ends_with('~'))
            && !f.contains_key(&format!("{p}.meta"))
        {
            g.issues.insert(format!("Missing importer {p}.meta"));
        }
        if p.ends_with(".asmdef") || p.ends_with(".asmref") {
            let data: Value = serde_json::from_slice(repo.find_blob(*oid)?.content())
                .with_context(|| format!("Invalid assembly definition {p}"))?;
            for item in data["references"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(std::iter::once(&data["reference"]))
            {
                if let Some(guid) = item.as_str().and_then(|s| s.strip_prefix("GUID:")) {
                    g.refs
                        .push((p.clone(), Some(guid.to_ascii_lowercase()), String::new()));
                }
            }
        }
        if !matches!(
            p.rsplit('.').next(),
            Some(
                "unity" | "prefab" | "mat" | "anim" | "controller" | "asset" | "overrideController"
            )
        ) {
            continue;
        }
        let b = repo.find_blob(*oid)?;
        if !b.content().starts_with(b"%YAML") {
            continue;
        }
        let text = std::str::from_utf8(b.content())?;
        let mut ids = BTreeSet::new();
        for m in OBJECT.captures_iter(text) {
            if !ids.insert(m[1].to_owned()) {
                g.issues
                    .insert(format!("Duplicate fileID {} in {p}", &m[1]));
            }
        }
        if !ids.is_empty() {
            g.ids.insert(p.clone(), ids);
        }
        for m in REF.captures_iter(text) {
            if &m[1] != "0" {
                // Unity assigns the imported prefab handle separately from the
                // object IDs serialized in the target file. Still validate its GUID.
                let imported_prefab = &m[1] == "100100000"
                    && m.get(2).is_some()
                    && text[..m.get(0).unwrap().start()].ends_with("m_SourcePrefab: ");
                g.refs.push((
                    p.clone(),
                    m.get(2).map(|v| v.as_str().to_ascii_lowercase()),
                    if imported_prefab {
                        String::new()
                    } else {
                        m[1].to_owned()
                    },
                ));
            }
        }
    }
    for (p, guid, object) in &g.refs {
        let target = match guid {
            Some(k) if k.starts_with("0000000000000000") => continue,
            Some(k) => match g.owners.get(k) {
                Some(t) => t,
                None => {
                    g.issues.insert(format!("Unresolved GUID {k} in {p}"));
                    continue;
                }
            },
            None => p,
        };
        if !object.is_empty() && g.ids.get(target).is_some_and(|ids| !ids.contains(object)) {
            g.issues
                .insert(format!("Broken fileID {object} in {p} targeting {target}"));
        }
    }
    Ok(g)
}
pub(super) fn check(root: &Path, base: &str, head: &str) -> Result<()> {
    let repo = Repository::open(root)?;
    let old = files(&repo, base, UNITY_ROOTS)?;
    let new = files(&repo, head, UNITY_ROOTS)?;
    if !old.contains_key("ProjectSettings/ProjectVersion.txt")
        && !new.contains_key("ProjectSettings/ProjectVersion.txt")
    {
        return Ok(());
    }
    let before = graph(&repo, &old)?;
    let after = graph(&repo, &new)?;
    let problems = after
        .issues
        .difference(&before.issues)
        .take(12)
        .cloned()
        .collect::<Vec<_>>();
    ensure!(
        problems.is_empty(),
        "Unity reference checks: {}",
        problems.join(" · ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allows_only_the_imported_prefab_handle_and_folder_metadata() {
        let tmp = crate::worktree::tests::init_repo();
        let r = Repository::open(tmp.path()).unwrap();
        let guid = "0123456789abcdef0123456789abcdef";
        let mut files = Files::new();
        for (path, text) in [
            ("Assets/Empty.meta", "guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nfolderAsset: yes".into()),
            ("Assets/A.prefab.meta", format!("guid: {guid}")),
            ("Assets/A.prefab", "%YAML 1.1\n--- !u!1 &511\n".into()),
            ("Assets/B.unity.meta", "guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
            ("Assets/B.unity", format!("%YAML 1.1\n--- !u!1001 &81\n  m_SourcePrefab: {{fileID: 100100000, guid: {guid}, type: 3}}")),
        ] {
            files.insert(path.to_owned(), r.blob(text.as_bytes()).unwrap());
        }
        assert!(graph(&r, &files).unwrap().issues.is_empty());
        files.insert("Assets/B.unity".into(),r.blob(format!("%YAML 1.1\n--- !u!1001 &81\n  other: {{fileID: 100100000, guid: {guid}, type: 3}}").as_bytes()).unwrap());
        files.insert(
            "Assets/Empty.meta".into(),
            r.blob(b"guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        );
        let issues = graph(&r, &files).unwrap().issues;
        assert!(issues.iter().any(|s| s.contains("Broken fileID 100100000")));
        assert!(issues.iter().any(|s| s.contains("Orphan importer")));
    }

    #[test]
    fn intact_yaml_can_lose_a_target_even_without_a_text_conflict() {
        let tmp = crate::worktree::tests::init_repo();
        let path = tmp.path();
        let r = Repository::open(path).unwrap();
        let guid = "0123456789abcdef0123456789abcdef";
        let mut f = Files::new();
        for (p, t) in [
            ("Assets/A.prefab.meta", format!("guid: {guid}")),
            ("Assets/A.prefab", "%YAML 1.1\n--- !u!1 &521\n".into()),
            (
                "Assets/B.unity.meta",
                "guid: 1123456789abcdef0123456789abcdef".into(),
            ),
            (
                "Assets/B.unity",
                format!(
                    "%YAML 1.1\n--- !u!1 &81\n  target: {{fileID: 521, guid: {guid}, type: 3}}"
                ),
            ),
        ] {
            f.insert(p.to_owned(), r.blob(t.as_bytes()).unwrap());
        }
        assert!(graph(&r, &f).unwrap().issues.is_empty());
        f.insert(
            "Assets/A.prefab".into(),
            r.blob(b"%YAML 1.1\n--- !u!1 &55\n").unwrap(),
        );
        assert!(graph(&r, &f)
            .unwrap()
            .issues
            .iter()
            .any(|i| i.contains("Broken fileID 521")));
        f.remove("Assets/A.prefab.meta");
        assert_eq!(graph(&r, &f).unwrap().issues.len(), 2);
        f.insert("Assets/A.prefab.meta".into(), f["Assets/B.unity.meta"]);
        assert!(graph(&r, &f)
            .unwrap()
            .issues
            .iter()
            .any(|i| i.contains("Duplicate GUID")));
    }
}
