//! Narrow additive .asmdef merge and independent string table edits.
//! No YAML rewriting, manifest upgrades, binary choices or ambiguous keys.
use super::*;
use anyhow::ensure;
use serde::{
    de::{Error, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
type Table = BTreeMap<String, Value>;
struct Flat(Table);
impl<'de> Deserialize<'de> for Flat {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Flat;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("flat JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> std::result::Result<Flat, M::Error> {
                let mut table = Table::new();
                while let Some((k, v)) = m.next_entry::<String, Value>()? {
                    if !(v.is_string()
                        || v.is_boolean()
                        || v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
                        || table.insert(k, v).is_some()
                    {
                        return Err(M::Error::custom("ambiguous or nested key"));
                    }
                }
                Ok(Flat(table))
            }
        }
        d.deserialize_map(V)
    }
}
fn combine(path: &str, data: [&[u8]; 3]) -> Result<Vec<u8>> {
    let mut rows = vec![];
    for body in data {
        ensure!(body.len() <= 512 * 1024, "oversized data");
        rows.push(serde_json::from_slice::<Flat>(body)?.0);
    }
    let [base, left, right] = rows.as_slice() else {
        unreachable!()
    };
    let mut out = left.clone();
    if path.ends_with(".asmdef") {
        let refs = |t: &Table| -> Result<Vec<String>> {
            let names: Vec<String> =
                serde_json::from_value(t.get("references").context("missing references")?.clone())?;
            let mut seen = BTreeSet::new();
            ensure!(
                names.iter().all(|n| !n.is_empty()
                    && n.len() < 256
                    && n.trim() == n
                    && seen.insert(n.to_lowercase())),
                "invalid references"
            );
            Ok(names)
        };
        ensure!(
            base.get("name")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            "missing assembly"
        );
        let a = refs(base)?;
        let mut b = refs(left)?;
        let c = refs(right)?;
        let other = |x: &Table| {
            let mut y = x.clone();
            y.remove("references");
            y
        };
        ensure!(
            other(base) == other(left)
                && other(base) == other(right)
                && b.starts_with(&a)
                && c.starts_with(&a),
            "non-additive assembly edits"
        );
        for item in c {
            if !b.contains(&item) {
                b.push(item)
            }
        }
        out.insert("references".into(), json_array(b));
        refs(&out)?;
    } else {
        ensure!(
            path.ends_with(".strings.json")
                && rows.iter().all(|r| r.values().all(Value::is_string)),
            "unknown format"
        );
        for k in base.keys().chain(left.keys()).chain(right.keys()) {
            let (a, b, c) = (base.get(k), left.get(k), right.get(k));
            if b == c || a == c {
                continue;
            }
            ensure!(a == b, "competing translation");
            if let Some(v) = c {
                out.insert(k.clone(), v.clone());
            } else {
                out.remove(k);
            }
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&out)?;
    bytes.push(b'\n');
    Ok(bytes)
}
fn json_array(values: Vec<String>) -> Value {
    Value::Array(values.into_iter().map(Value::String).collect())
}
pub(super) fn adopt(root: &Path, paths: &[String], msg: &str) -> Result<()> {
    ensure!(!paths.is_empty() && paths.len() <= 32, "unexpected set");
    let repo = Repository::open(root)?;
    let index = repo.index()?;
    let ours = repo.head()?.peel_to_commit()?;
    let theirs = repo.revparse_single("MERGE_HEAD")?.peel_to_commit()?;
    let bases = repo.merge_bases(ours.id(), theirs.id())?;
    ensure!(
        bases.len() == 1 && repo.state() == git2::RepositoryState::Merge,
        "ambiguous ancestry"
    );
    let trees = [
        repo.find_commit(bases[0])?.tree()?,
        ours.tree()?,
        theirs.tree()?,
    ];
    let mut plan = vec![];
    for path in paths {
        let p = Path::new(path);
        ensure!(
            path.starts_with("Assets/")
                && !path.contains("..")
                && !path.contains(['\\', ':'])
                && root.join(p).canonicalize()? == root.canonicalize()?.join(p),
            "unexpected path"
        );
        let mut blobs = vec![];
        for (i, tree) in trees.iter().enumerate() {
            let e = tree.get_path(p)?;
            ensure!(
                e.filemode() == 0o100644
                    && index
                        .get_path(p, i as i32 + 1)
                        .is_some_and(|v| v.id == e.id()),
                "moved or changed input"
            );
            blobs.push(repo.find_blob(e.id())?);
        }
        let bytes = combine(
            path,
            [blobs[0].content(), blobs[1].content(), blobs[2].content()],
        )?;
        plan.push((path, bytes));
    }
    for (path, bytes) in plan {
        let target = root.join(path);
        let mut tmp = tempfile::NamedTempFile::new_in(target.parent().context("missing parent")?)?;
        std::io::Write::write_all(&mut tmp, &bytes)?;
        tmp.persist(&target)?;
        git(root, &["add", "--", path])?;
        ensure!(
            git(root, &["rev-parse", &format!(":{path}")])?.trim()
                == repo.blob(&bytes)?.to_string(),
            "unexpected content filter"
        );
    }
    git(
        root,
        &[
            "-c",
            "user.name=MAGS",
            "-c",
            "user.email=studio@localhost",
            "commit",
            "-qm",
            msg,
        ],
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_ambiguous_edits() {
        let p = "a.strings.json";
        assert!(combine(p, [br#"{}"#, br#"{"a":"hello"}"#, br#"{"a":"bye"}"#]).is_err());
        assert!(combine(p, [br#"{}"#, br#"{"a":"x","a":"y"}"#, br#"{}"#]).is_err());
        assert!(combine(p, [br#"{"a":"hi"}"#, br#"{}"#, br#"{"a":"bye"}"#]).is_err());
        assert!(combine(p, [br#"{}"#, br#"{"a":"hi"}"#, br#"{"b":"bye"}"#]).is_ok());
    }
    #[test]
    fn approved_assembly_union_is_a_real_merge() -> Result<()> {
        let dir = tests_root();
        let root = dir.path();
        let path = root.join("Assets/Test.asmdef");
        let save = |refs: &str| -> Result<()> {
            std::fs::write(&path, format!(r#"{{"name":"Test","references":[{refs}]}}"#))?;
            commit_all(root, "change")?;
            Ok(())
        };
        save("")?;
        git(root, &["checkout", "-qb", "alternative"])?;
        save("\"A\"")?;
        git(root, &["checkout", "main"])?;
        save("\"B\"")?;
        assert!(matches!(
            merge_task_branch(root, "alternative", "join", true)?,
            MergeOutcome::Merged
        ));
        let v: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(v["references"], serde_json::json!(["B", "A"]));
        Ok(())
    }
    fn tests_root() -> tempfile::TempDir {
        crate::worktree::tests::init_repo()
    }
}
