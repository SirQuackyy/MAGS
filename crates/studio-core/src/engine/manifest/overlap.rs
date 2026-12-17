//! Advisory overlap analysis for completed tasks. Resource keys join tasks
//! transitively. A read/read overlap alone never creates a conflict or a gate.
use super::*;
use crate::code_health::lints::CsFile;
use crate::coverage::discover::types_of;
use std::collections::BTreeSet;

#[derive(Default, Debug, Serialize, Deserialize)]
pub(super) struct Footprint {
    writes: BTreeSet<String>,
    reads: BTreeSet<String>,
}

fn small_text(repo: &Repository, tree: &git2::Tree<'_>, path: &str) -> Option<String> {
    let e = tree.get_path(Path::new(path)).ok()?;
    if !matches!(e.filemode(), 0o100644 | 0o100755) {
        return None;
    }
    let blob = repo.find_blob(e.id()).ok()?;
    if blob.size() > 1024 * 1024 || blob.is_binary() {
        return None;
    }
    Some(std::str::from_utf8(blob.content()).ok()?.to_owned())
}

fn resource(path: &str) -> String {
    format!(
        "file:{}",
        path.strip_suffix(".meta").unwrap_or(path).to_lowercase()
    )
}

fn assembly(repo: &Repository, tree: &git2::Tree<'_>, path: &str) -> Option<String> {
    for dir in Path::new(path)
        .ancestors()
        .skip(1)
        .take_while(|p| !p.as_os_str().is_empty())
    {
        let folder = repo.find_tree(tree.get_path(dir).ok()?.id()).ok()?;
        let mut defs = folder
            .iter()
            .filter_map(|e| e.name().ok().map(str::to_owned))
            .filter(|p| p.ends_with(".asmdef") || p.ends_with(".asmref"));
        if let Some(def) = defs.next() {
            return Some(format!(
                "assembly:{}/{}",
                dir.to_str()?.replace('\\', "/"),
                def
            ));
        }
    }
    None
}

fn guid_references(src: &str, keys: &mut BTreeSet<String>) {
    for value in src.split("guid:").skip(1).take(8192) {
        let g = value
            .trim_start()
            .split(|c: char| !c.is_ascii_hexdigit())
            .next()
            .unwrap_or_default();
        if g.len() == 32 && !g.starts_with("0000000000000000") {
            keys.insert(format!("guid:{}", g.to_ascii_lowercase()));
        }
    }
}

fn inspect(repo: &Repository, delivery: &Delivery) -> Result<Footprint> {
    let mut fp = Footprint::default();
    let tree = repo.find_commit(delivery.commit.parse()?)?.tree()?;
    let base = repo.find_commit(delivery.input.snapshot.parse()?)?.tree()?;
    for input in &delivery.input.scope.inputs {
        if !input.optional {
            fp.reads
                .insert(format!("output:{}:{}", input.producer, input.output));
        }
    }
    for output in &delivery.input.scope.outputs {
        fp.writes
            .insert(format!("output:{}:{}", delivery.input.task, output.id));
    }
    for path in &delivery.input.scope.targets {
        if !path.ends_with('/') {
            if delivery.input.scope.read_only {
                fp.reads.insert(resource(path));
            } else {
                fp.writes.insert(resource(path));
            }
        }
    }
    for (path, oid) in &delivery.changes {
        if !path.starts_with("Assets/") && !path.starts_with("Docs/") {
            continue;
        }
        fp.writes.insert(resource(path));
        let version = if oid.is_none() { &base } else { &tree };
        let meta = if path.ends_with(".meta") {
            path.clone()
        } else {
            format!("{path}.meta")
        };
        if let Some(guid) = small_text(repo, version, &meta)
            .and_then(|bytes| crate::index::parse_meta_guid(&bytes).map(|g| g.to_ascii_lowercase()))
        {
            fp.writes.insert(format!("guid:{guid}"));
        }
        if path.ends_with(".cs") {
            if let Some(a) = assembly(repo, version, path) {
                fp.writes.insert(a);
            }
            if let Some(src) = small_text(repo, version, path) {
                for ty in types_of(&CsFile {
                    path: path.clone(),
                    src,
                }) {
                    fp.writes
                        .insert(format!("symbol:{}.{}", ty.namespace, ty.name));
                }
            }
        } else if path.ends_with(".asmdef") || path.ends_with(".asmref") {
            fp.writes.insert(format!("assembly:{path}"));
        } else if path.ends_with(".strings.json") {
            let table = |tree: &git2::Tree<'_>| -> BTreeMap<String, String> {
                small_text(repo, tree, path)
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default()
            };
            let old = table(&base);
            let new = table(&tree);
            for k in old
                .keys()
                .chain(new.keys())
                .filter(|k| old.get(*k) != new.get(*k))
                .take(4096)
            {
                if k.len() <= 128 && !k.chars().any(char::is_control) {
                    fp.writes.insert(format!("locale:{k}"));
                }
            }
        } else if crate::guard::is_raw_unity_yaml(path) {
            if let Some(src) = small_text(repo, version, path) {
                guid_references(&src, &mut fp.reads);
                for line in src.lines().filter(|l| l.starts_with("--- !u!")).take(4096) {
                    if let Some(n) = line
                        .split_once(" &")
                        .and_then(|(_, id)| id.split_whitespace().next())
                        .and_then(|n| n.parse::<i64>().ok())
                    {
                        fp.writes.insert(format!("object:{path}:{n}"));
                    }
                }
            }
        }
    }
    Ok(fp)
}

impl Studio {
    pub(super) fn overlap_footprint(
        &self,
        repo: &Repository,
        delivery: &Delivery,
    ) -> Result<Footprint> {
        let key = format!(
            "overlap-v1:{}",
            planning::digest(&(
                &delivery.commit,
                &delivery.input.scope,
                &delivery.input.task,
                &delivery.input.snapshot
            ))?
        );
        if let Some(hit) = self
            .db
            .meta_get(&key)?
            .and_then(|raw| serde_json::from_str::<Footprint>(&raw).ok())
        {
            return Ok(hit);
        }
        let fp = inspect(repo, delivery)?;
        let raw = serde_json::to_string(&fp)?;
        if raw.len() <= 512 * 1024 {
            self.db.meta_set(&key, &raw)?;
        }
        Ok(fp)
    }
}

pub(super) fn groups(tasks: &[(String, Footprint)]) -> Vec<Value> {
    let mut links: BTreeMap<&str, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (i, (_, fp)) in tasks.iter().enumerate() {
        for key in &fp.writes {
            links.entry(key).or_default().0.push(i);
        }
        for key in fp.reads.difference(&fp.writes) {
            links.entry(key).or_default().1.push(i);
        }
    }
    let mut parent: Vec<_> = (0..tasks.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i]
        }
        i
    }
    let shared = links
        .into_iter()
        .filter(|(_, (w, r))| !w.is_empty() && w.len() + r.len() > 1)
        .collect::<Vec<_>>();
    for (_, (w, r)) in &shared {
        for &other in w.iter().skip(1).chain(r) {
            let a = root(&mut parent, w[0]);
            let b = root(&mut parent, other);
            parent[a.max(b)] = a.min(b);
        }
    }
    let mut components = BTreeMap::<usize, (BTreeSet<&str>, Vec<&str>, bool)>::new();
    for (key, (w, r)) in shared {
        let group = components.entry(root(&mut parent, w[0])).or_default();
        group.2 |= w.len() > 1;
        for i in w.into_iter().chain(r) {
            group.0.insert(&tasks[i].0);
        }
        if group.1.len() < 24 {
            group.1.push(key);
        }
    }
    components
        .values()
        .take(64)
        .map(|(ids, keys, write)| json!({"tasks":ids,"resources":keys,"sharedWrite":write}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_writes_join_transitively_and_parallel_readers_stay_independent() {
        let task = |name: &str, write: &[&str], read: &[&str]| {
            (
                name.to_owned(),
                Footprint {
                    writes: write.iter().map(|s| s.to_string()).collect(),
                    reads: read.iter().map(|s| s.to_string()).collect(),
                },
            )
        };
        let input = [
            task("a", &["symbol:Player"], &[]),
            task("b", &["symbol:Player", "guid:1"], &[]),
            task("c", &[], &["guid:1"]),
            task("d", &[], &["data"]),
            task("e", &[], &["data"]),
        ];
        let g = groups(&input);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0]["tasks"], json!(["a", "b", "c"]));
        assert_eq!(g[0]["sharedWrite"], true);
        assert_eq!(resource("Assets/X.png.meta"), resource("Assets/x.png"));
        let mut refs = BTreeSet::new();
        guid_references(
            "ref: {guid: abcdef0123456789abcdef0123456789, type: 3}",
            &mut refs,
        );
        assert!(refs.contains("guid:abcdef0123456789abcdef0123456789"));
    }
}
