//! Collect the exact Unity compiler graph only in a disposable validation
//! export containing our unchanged bridge. A missing manifest never overrides
//! an architecture finding, and no project assembly is loaded into Roslyn.
use super::*;
use serde_json::Value;

const SOURCE: &str = "Packages/com.studio.agentbridge/Editor/Commands/VerificationContext.cs";
const TRUSTED:&[u8]=include_bytes!("../../../../studio-templates/bundle/Packages/com.studio.agentbridge/Editor/Commands/VerificationContext.cs");
pub(super) fn enable(cmd: &mut tokio::process::Command, dir: &Path) -> bool {
    if !fs::read(dir.join(SOURCE)).is_ok_and(|source| source == TRUSTED) {
        return false;
    }
    cmd.args([
        "-executeMethod",
        "Studio.AgentBridge.VerificationContext.Capture",
    ])
    .env("MAGS_VERIFY_CONTEXT", "1");
    true
}
/// A compile receipt without a compiler graph cannot stand in for the
/// context-aware architecture gate on changed code.
pub(super) fn required_for_hosted(root: &Path, base: &str, head: &str) -> Result<bool> {
    use crate::code_health::guardrails::ArchitectureConfig;
    let Some(config) = ArchitectureConfig::load(root)? else {
        return Ok(false);
    };
    if config.mode != "enforce" { return Ok(false); }
    let repo = Repository::open(root)?;
    let after = repo.find_commit(head.parse()?)?.tree()?;
    if !after.get_path(Path::new(SOURCE)).ok()
        .and_then(|entry| repo.find_blob(entry.id()).ok())
        .is_some_and(|blob| blob.content() == TRUSTED)
    {
        return Ok(false);
    }
    let ancestor = repo.merge_base(base.parse()?, head.parse()?)?;
    let before = repo.find_commit(ancestor)?.tree()?;
    let keys = |tree: &git2::Tree<'_>, name| tree.get_name(name).map(|entry| (entry.id(), entry.filemode()));
    Ok(["Assets", "Packages"].iter().any(|key| keys(&before, key) != keys(&after, key)))
}

pub(super) fn validate(raw: &str) -> Result<Value> {
    ensure!(
        raw.len() <= 16 * 1024 * 1024,
        "Oversized Unity compiler context"
    );
    let graph: Value = serde_json::from_str(raw)?;
    ensure!(
        graph["Version"] == 1
            && ["Target", "Editor"].iter().all(|k| graph[*k]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 128)),
        "Missing Unity target or editor identity"
    );
    let mut source_files = BTreeSet::new();
    for key in ["EditorAssemblies", "PlayerAssemblies"] {
        let mut files = BTreeSet::new();
        let mut names = BTreeSet::new();
        for asm in graph[key]
            .as_array()
            .context("Missing compilation target")?
        {
            let name = asm["Name"].as_str().context("Missing assembly name")?;
            ensure!(
                !name.is_empty() && names.insert(name),
                "Duplicate or empty Unity assembly"
            );
            for field in ["Defines", "References", "Compiled", "Sources"] {
                for entry in asm[field]
                    .as_array()
                    .context("Missing assembly configuration")?
                {
                    let text = entry.as_str().context("Invalid assembly entry")?;
                    ensure!(
                        !text.is_empty()
                            && text.len() <= 1024
                            && !text.chars().any(char::is_control),
                        "Invalid compiler configuration"
                    );
                    if field == "Sources" {
                        ensure!(
                            text.starts_with("Assets/")
                                && text.ends_with(".cs")
                                && !text.contains([':', '\\'])
                                && text.split('/').all(|s| !matches!(s, "" | "." | ".."))
                                && files.insert(text),
                            "Unexpected compiler source"
                        );
                        source_files.insert(text);
                    } else {
                        ensure!(
                            !text.contains([':', '/', '\\']),
                            "Unexpected path in assembly identity"
                        );
                    }
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for file in graph["Assets"]
        .as_array()
        .context("Missing asset dependency hashes")?
    {
        let path = file["Path"].as_str().context("Missing source identity")?;
        let hash = file["Hash"].as_str().context("Missing dependency hash")?;
        ensure!(
            seen.insert(path)
                && hash.len() == 32
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && hash.bytes().any(|b| b != b'0'),
            "Invalid or duplicate dependency hash"
        );
    }
    ensure!(
        seen == source_files,
        "Incomplete compiler source dependency hashes"
    );
    Ok(graph)
}

pub(super) fn capture(dir: &Path, logs: &Path) -> Result<(String, Value)> {
    let file = dir.join("Library/MagsCompilerContext.json");
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file()
            && meta.len() <= 16 * 1024 * 1024
            && file.canonicalize()?.starts_with(dir.canonicalize()?),
        "Invalid compiler graph output"
    );
    let raw = fs::read_to_string(file)?;
    let graph = validate(&raw)?;
    let mut file = fs::File::create_new(logs.join("CompilerContext.json"))?;
    file.write_all(raw.as_bytes())?;
    file.sync_all()?;
    Ok((crate::phone_assets::digest(&raw), graph))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiler_context_rejects_paths_and_partial_target_hashes() {
        let mut v = json!({"Version":1,"Target":"StandaloneOSX","Editor":"6000.5","PlayerAssemblies":[],
            "EditorAssemblies":[{"Name":"Game","Sources":["Assets/F.cs"],"Defines":["UNITY_EDITOR"],"Compiled":["Editor.dll"],"References":[]}],
            "Assets":[{"Path":"Assets/F.cs","Hash":"abcdef0123456789abcdef0123456789"}]});
        validate(&v.to_string()).unwrap();
        v["EditorAssemblies"][0]["Compiled"][0] = json!("/home/private.dll");
        assert!(validate(&v.to_string()).is_err());
        v["EditorAssemblies"][0]["Compiled"][0] = json!("Editor.dll");
        v["Assets"] = json!([]);
        assert!(validate(&v.to_string()).is_err());
    }
}
