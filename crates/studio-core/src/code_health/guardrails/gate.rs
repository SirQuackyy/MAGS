//! Compare violations in two immutable Git snapshots using the same protected policy.
//! Dependency targets and assembly GUIDs can change without touching their consumers,
//! so a diff-filtered scan or a shared project model is insufficient at this gate.

use super::check::{check_asmdef, check_source, Model, Violation};
use super::{Action, ArchitectureConfig};
use crate::code_health::arch::{AsmdefEntry, AsmdefJson};
use crate::code_health::lints::{skip_dir, CsFile};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchGateResult {
    pub mode: String,
    pub checked_files: usize,
    pub inconclusive_symbols: usize,
    pub introduced: Vec<Violation>,
    pub blocking: Vec<Violation>,
}

impl ArchGateResult {
    pub fn summary(&self) -> String {
        if self.introduced.is_empty() {
            return format!("architecture: no new violations in {} candidate file(s) checked", self.checked_files);
        }
        let mut s = format!("architecture: {} new violation(s), {} blocking, across {} candidate file(s)", self.introduced.len(), self.blocking.len(), self.checked_files);
        for v in self.introduced.iter().take(5) {
            s += &format!("\n  [{}] {}:{} {}", v.action.label(), v.file, v.line, v.message);
        }
        if self.introduced.len() > 5 {
            s += &format!("\n  … {} more", self.introduced.len() - 5);
        }
        s
    }
}

/// Violations in `head` that `base` does not have.
pub fn introduced(base: &[Violation], head: &[Violation]) -> Vec<Violation> {
    let mut budget: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for v in base {
        *budget.entry((v.rule.as_str(), v.file.as_str(), v.key.as_str())).or_insert(0) += 1;
    }
    let mut out = vec![];
    for v in head {
        match budget.get_mut(&(v.rule.as_str(), v.file.as_str(), v.key.as_str())) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(v.clone()),
        }
    }
    out
}

/// Run the gate on `worktree` against `base` with the rules of `rules_root`.
/// `Ok(None)` when the project has no `.gamedev-agent/architecture.toml`.
pub fn check(rules_root: &Path, worktree: &Path, base: &str) -> Result<Option<ArchGateResult>> {
    let Some(cfg) = ArchitectureConfig::load(rules_root)? else { return Ok(None) };
    Ok(Some(check_with(&cfg, worktree, base)?))
}

/// Check the integration ref MAGS will apply, not a possibly detached worktree's HEAD.
pub(crate) fn check_integration(
    root: &Path,
    base: &str,
    branch: &str,
) -> Result<Option<ArchGateResult>> {
    let Some(cfg) = ArchitectureConfig::load(root)? else { return Ok(None) };
    Ok(Some(check_refs(&cfg, root, base, &format!("refs/heads/{branch}"))?))
}

pub fn check_with(cfg: &ArchitectureConfig, worktree: &Path, base: &str) -> Result<ArchGateResult> {
    check_refs(cfg, worktree, base, "HEAD")
}

fn check_refs(cfg: &ArchitectureConfig, root: &Path, base: &str, candidate: &str) -> Result<ArchGateResult> {
    check_refs_with_context(cfg,root,base,candidate,None)
}
/// Re-evaluate after the compiler exported target definitions. This second
/// check cannot waive a blocking result from the original cross-target gate.
pub(crate) fn check_context(root:&Path,base:&str,head:&str,context:&serde_json::Value)->Result<Option<ArchGateResult>>{
    let Some(cfg)=ArchitectureConfig::load(root)? else { return Ok(None) };
    Ok(Some(check_refs_with_context(&cfg,root,base,head,Some(context))?))
}
fn check_refs_with_context(cfg:&ArchitectureConfig, root:&Path, base:&str, candidate:&str, compiler:Option<&serde_json::Value>)->Result<ArchGateResult>{
    let mut res = ArchGateResult { mode: cfg.mode.clone(), checked_files: 0, inconclusive_symbols: 0, introduced: vec![], blocking: vec![] };
    if cfg.mode == "off" {
        return Ok(res);
    }
    let repo = git2::Repository::open(root).context("opening architecture gate repository")?;
    let resolve = |name: &str| -> Result<git2::Commit<'_>> {
        repo.revparse_single(name).and_then(|object| object.peel_to_commit())
            .with_context(|| format!("resolving architecture revision {name}"))
    };
    let tip = resolve(candidate)?;
    let base_tip = resolve(base)?;
    let ancestor = repo.merge_base(base_tip.id(), tip.id()).context("finding architecture merge base")?;
    let before = repo.find_commit(ancestor)?.tree()?;
    let after = tip.tree()?;
    // Non-project edits (for example docs) do not require reading any project blobs.
    let unchanged = ["Assets", "Packages"].iter().all(|top| {
        let identity = |tree: &git2::Tree<'_>| tree.get_name(top).map(|e| (e.id(), e.filemode()));
        identity(&before) == identity(&after)
    });
    if unchanged {
        return Ok(res);
    }
    let before = SnapshotFiles::read(&repo, &before).context("reading base architecture snapshot")?;
    let after = SnapshotFiles::read(&repo, &after).context("reading candidate architecture snapshot")?;
    if before == after {
        return Ok(res);
    }
    let (old,_) = before.check(cfg,None).context("checking base architecture snapshot")?;
    let (new,unknown) = after.check(cfg,compiler).context("checking candidate architecture snapshot")?;
    res.inconclusive_symbols=unknown;
    res.checked_files = after.scripts.len() + after.defs.keys().filter(|path| path.starts_with("Assets/")).count();
    res.introduced = introduced(&old, &new);
    res.blocking = res.introduced.iter().filter(|v| v.action == Action::Block).cloned().collect();
    Ok(res)
}

/// Scan Git blobs rather than a mutable checkout. Key paths are already repo-relative,
/// and deterministic maps give stable diagnostics. Both Assets and embedded Packages
/// can supply assembly definitions, matching the interactive checker.
#[derive(Default, PartialEq, Eq)]
struct SnapshotFiles {
    scripts: BTreeMap<String, String>,
    defs: BTreeMap<String, String>,
    metas: BTreeMap<String, String>,
}

impl SnapshotFiles {
    fn read(repo: &git2::Repository, tree: &git2::Tree<'_>) -> Result<Self> {
        let mut files = Self::default();
        for top in ["Assets", "Packages"] {
            if let Some(entry) = tree.get_name(top) {
                let subtree = repo.find_tree(entry.id()).with_context(|| format!("{top}/ is not a tracked directory"))?;
                files.walk(repo, &subtree, top, top == "Assets")?;
            }
        }
        Ok(files)
    }

    fn walk(&mut self, repo: &git2::Repository, tree: &git2::Tree<'_>, dir: &str, assets: bool) -> Result<()> {
        for entry in tree.iter() {
            let name = entry.name().with_context(|| format!("non-UTF-8 path in {dir}/"))?;
            let path = format!("{dir}/{name}");
            if entry.kind() == Some(git2::ObjectType::Tree) {
                if !skip_dir(name) {
                    self.walk(repo, &repo.find_tree(entry.id())?, &path, assets)?;
                }
                continue;
            }
            let (dest, limit) = if assets && name.ends_with(".cs") {
                (&mut self.scripts, true)
            } else if name.ends_with(".asmdef") {
                (&mut self.defs, false)
            } else if name.ends_with(".asmdef.meta") {
                (&mut self.metas, false)
            } else {
                continue;
            };
            if !matches!(entry.filemode(), 0o100644 | 0o100755) {
                bail!("architecture input {path} is not a regular file");
            }
            let blob = repo.find_blob(entry.id()).with_context(|| format!("reading {path}"))?;
            if limit && blob.size() > 2_000_000 {
                bail!("architecture input {path} exceeds the 2 MB source scan limit");
            }
            let text = std::str::from_utf8(blob.content()).with_context(|| format!("{path} is not UTF-8"))?;
            dest.insert(path, text.into());
        }
        Ok(())
    }

    fn check(&self, cfg:&ArchitectureConfig,compiler:Option<&serde_json::Value>) -> Result<(Vec<Violation>,usize)> {
        let scripts: Vec<_> = self.scripts.iter().map(|(path, src)| CsFile { path: path.clone(), src: src.clone() }).collect();
        let mut defs: Vec<AsmdefEntry> = Vec::new();
        let mut guid_to_name = HashMap::new();
        for (path, raw) in &self.defs {
            let def: AsmdefJson = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
                .with_context(|| format!("invalid assembly definition {path}"))?;
            if def.name.trim().is_empty() {
                bail!("assembly definition {path} has no name");
            }
            if let Some(meta) = self.metas.get(&format!("{path}.meta")) {
                let guid = crate::index::parse_meta_guid(meta).with_context(|| format!("invalid assembly GUID in {path}.meta"))?;
                if guid_to_name.insert(guid.clone(), def.name.clone()).is_some() {
                    bail!("duplicate assembly GUID {guid} in {path}.meta");
                }
            }
            let folder = path.rsplit_once('/').map(|(folder, _)| folder.to_owned()).unwrap_or_default();
            defs.push((folder, def, path.clone()));
        }
        let owners=defs.iter().map(|(folder,def,_)|(format!("{folder}/"),def.name.clone())).collect::<Vec<_>>();
        let mut references=BTreeMap::new();
        for (_,def,_) in &defs {
            let resolved=def.references.iter().map(|name|name.strip_prefix("GUID:").and_then(|key|guid_to_name.get(key)).unwrap_or(name).clone()).collect::<Vec<_>>();
            references.insert(def.name.clone(),resolved);
        }
        let model = Model::from_asmdefs(&scripts, cfg, defs, guid_to_name);
        let mut violations = Vec::new();
        for file in &scripts {
            violations.extend(check_source(&file.path, &file.src, &model, cfg).violations);
        }
        for (path, raw) in &self.defs {
            violations.extend(check_asmdef(path, raw, &model, cfg));
        }
        let mut unknown=0;
        self.refine(&mut violations,&owners,&references,compiler,&mut unknown);
        Ok((violations,unknown))
    }

    // The sidecar can discharge only a same-type local member at an exact
    // source position. Every other rule and every ambiguous result survives.
    fn refine(&self,violations:&mut Vec<Violation>,owners:&[(String,String)],references:&BTreeMap<String,Vec<String>>,compiler:Option<&serde_json::Value>,unknown:&mut usize) {
        use std::{io::Write,process::Stdio};
        let candidates=violations.iter().enumerate().filter(|(_,v)| v.rule=="layer-dependency"&&self.scripts.contains_key(&v.file)).collect::<Vec<_>>();
        *unknown=candidates.len();
        if candidates.is_empty()||candidates.len()>1024{return}
        let Ok(exe)=std::env::current_exe() else{return};
        let Some(dir)=exe.parent() else{return};
        let bundle=dir.ends_with("Contents/MacOS");
        let helper=if bundle {dir.parent().unwrap().join("Resources/semantic/Mags.Symbols.dll")} else {dir.join("semantic/Mags.Symbols.dll")};
        if !helper.symlink_metadata().is_ok_and(|s|s.is_file()){return}
        let assembly=|path:&str|owners.iter().filter(|(prefix,_)|path.starts_with(prefix)).max_by_key(|(prefix,_)|prefix.len())
            .map(|(_,name)|name.clone()).unwrap_or_else(||if path.contains("/Editor/"){"Assembly-CSharp-Editor".into()}else{"Assembly-CSharp".into()});
        let mut include=candidates.iter().map(|(_,v)|assembly(&v.file)).collect::<std::collections::BTreeSet<_>>();
        while include.len()<=256{
            let prior=include.len();
            let more=include.iter().filter_map(|k|references.get(k)).flatten().cloned().collect::<Vec<_>>();
            include.extend(more);
            if include.len()==prior{break}
        }
        if include.len()>256{return}
        let assemblies=self.scripts.keys().map(|path|(path,assembly(path))).filter(|(_,a)|include.contains(a)).collect::<BTreeMap<_,_>>();
        let files=assemblies.keys().map(|p|(*p,&self.scripts[*p])).collect::<BTreeMap<_,_>>();
        if files.values().map(|s|s.len()).sum::<usize>()>24*1024*1024{return}
        let cases=candidates.iter().map(|(_,v)|serde_json::json!({"File":v.file,"Line":v.line,"Symbol":v.symbol})).collect::<Vec<_>>();
        let Ok(input)=serde_json::to_vec(&serde_json::json!({"Sources":files,"Findings":cases,"Assemblies":assemblies,"References":references,"Context":compiler,"Detailed":true})) else{return};
        let Ok(mut child)=studio_proc::std_command("dotnet").arg(&helper).current_dir(dir)
            .env_remove("DOTNET_STARTUP_HOOKS").env_remove("DOTNET_ADDITIONAL_DEPS")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else{return};
        let Some(mut pipe)=child.stdin.take() else{return};
        let writer=std::thread::spawn(move||pipe.write_all(&input));
        let start=std::time::Instant::now();
        loop {
            match child.try_wait(){
                Ok(Some(_))=>break,
                Ok(None) if start.elapsed()<std::time::Duration::from_secs(20)=>std::thread::sleep(std::time::Duration::from_millis(20)),
                _=>{let _=child.kill();let _=child.wait();return}
            }
        }
        if !matches!(writer.join(),Ok(Ok(()))){return}
        let Ok(out)=child.wait_with_output() else{return};
        if !out.status.success()||out.stdout.len()>16384{return}
        #[derive(serde::Deserialize)]
        #[serde(rename_all="PascalCase",deny_unknown_fields)]
        struct Verdict { verified:Vec<usize>,inconclusive:Vec<usize> }
        let Ok(verdict)=serde_json::from_slice::<Verdict>(&out.stdout) else{return};
        let found=verdict.verified;
        if verdict.inconclusive.iter().any(|i| *i>=candidates.len() || found.contains(i)){return}
        *unknown=verdict.inconclusive.len();
        if found.iter().any(|i|*i>=candidates.len()){return}
        let mut remove=found.into_iter().map(|i|candidates[i].0).collect::<Vec<_>>();
        remove.sort_unstable();remove.dedup();
        for i in remove.into_iter().rev(){violations.remove(i);}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;
    use crate::code_health::guardrails::preset;
    use crate::worktree::git;

    const CORE: &str = "Assets/_Project/Scripts/Core/Hud.cs";
    const UI: &str = "Assets/_Project/Scripts/UI/Hud.cs";
    const PLAYER: &str = "Assets/_Project/Scripts/Gameplay/Player.cs";
    const HUD: &str = "namespace Game { public class Hud {} }";
    const CALLER: &str = "namespace Game { public class Player { Hud hud; } }";

    #[test]
    fn replay_supplied_architecture_revisions() {
        let Some(root) = std::env::var_os("MAGS_ARCH_REPLAY_ROOT") else { return };
        let root = Path::new(&root);
        let base = std::env::var("MAGS_ARCH_REPLAY_BASE").unwrap();
        let candidate = std::env::var("MAGS_ARCH_REPLAY_CANDIDATE").unwrap();
        let cfg = ArchitectureConfig::load(root).unwrap().expect("missing layer configuration");
        let result = check_refs(&cfg, root, &base, &candidate).unwrap();
        println!("{}", result.summary());
        assert!(result.checked_files > 0 && result.blocking.is_empty(), "{}", result.summary());
    }

    fn fixture() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "core.autocrlf", "false"],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "test"],
        ] {
            git(r, args).unwrap();
        }
        d
    }

    fn commit(root: &Path, message: &str) {
        git(root, &["add", "-A"]).unwrap();
        git(root, &["commit", "-qm", message]).unwrap();
    }

    fn layers() -> ArchitectureConfig {
        let mut cfg = preset("clean-layers").unwrap();
        cfg.naming = Default::default();
        cfg
    }

    #[test]
    fn moving_a_declaration_checks_unchanged_and_whitespace_only_consumers() {
        for touch in [false, true] {
            let d = fixture();
            let r = d.path();
            write(r, CORE, HUD);
            write(r, PLAYER, CALLER);
            commit(r, "base");
            git(r, &["checkout", "-qb", "feature"]).unwrap();
            write(r, UI, HUD);
            std::fs::remove_file(r.join(CORE)).unwrap();
            if touch {
                write(r, PLAYER, &format!("\n{CALLER}\n"));
            }
            commit(r, "move Hud to UI");
            // Neither untracked nor locally modified worktree files affect committed snapshots.
            write(r, PLAYER, "namespace Game { public class Player {} }");
            write(r, CORE, "namespace Other { public class Hud {} }");
            let result = check_with(&layers(), r, "main").unwrap();
            assert_eq!(result.blocking.len(), 1, "{result:#?}");
            assert_eq!(result.blocking[0].rule, "layer-dependency");
            assert_eq!(result.blocking[0].file, PLAYER);
        }
    }

    #[test]
    fn engine_checks_named_integration_even_when_another_branch_is_checked_out() {
        let d = fixture();
        let r = d.path();
        layers().save(r).unwrap();
        write(r, CORE, HUD);
        write(r, PLAYER, CALLER);
        commit(r, "base");
        git(r, &["checkout", "-qb", "studio/test/integration"]).unwrap();
        write(r, UI, HUD);
        std::fs::remove_file(r.join(CORE)).unwrap();
        commit(r, "integration with forbidden dependency");
        git(r, &["checkout", "-q", "main"]).unwrap();
        let result = check_integration(r, "main", "studio/test/integration").unwrap().unwrap();
        assert_eq!(result.blocking.len(), 1, "{result:#?}");
        assert!(check_integration(r, "main", "does-not-exist").is_err());
    }

    #[test]
    fn changing_assembly_guid_metadata_checks_unchanged_assembly_references() {
        const CORE_DEF: &str = "Assets/_Project/Scripts/Core/Core.asmdef";
        const UI_DEF: &str = "Assets/_Project/Scripts/UI/UI.asmdef";
        const PLAYER_DEF: &str = "Assets/_Project/Scripts/Gameplay/Player.asmdef";
        const A: &str = "11111111111111111111111111111111";
        const B: &str = "22222222222222222222222222222222";
        for (guid_ref, touch) in [(true, false), (true, true), (false, false)] {
            let d = fixture();
            let r = d.path();
            let meta = |def: &str, id: &str| write(r, &format!("{def}.meta"), &format!("guid: {id}\n"));
            let reference = if guid_ref { format!("GUID:{A}") } else { "Demo.Core".into() };
            let player_def = serde_json::json!({"name":"Demo.Gameplay","references":[reference]}).to_string();
            write(r, CORE_DEF, r#"{"name":"Demo.Core"}"#);
            write(r, UI_DEF, r#"{"name":"Demo.UI"}"#);
            write(r, PLAYER_DEF, &player_def);
            meta(CORE_DEF, A);
            meta(UI_DEF, B);
            commit(r, "base");
            git(r, &["checkout", "-qb", "feature"]).unwrap();
            meta(CORE_DEF, B);
            meta(UI_DEF, A);
            if touch {
                write(r, PLAYER_DEF, &format!("\n{player_def}"));
            }
            commit(r, "swap assembly GUIDs");
            let result = check_with(&layers(), r, "main").unwrap();
            assert_eq!(result.blocking.len(), usize::from(guid_ref), "{result:#?}");
            if guid_ref {
                assert_eq!(result.blocking[0].rule, "asmdef-reference");
                assert_eq!(result.blocking[0].file, PLAYER_DEF);
            }
        }
    }

    #[test]
    fn an_unverifiable_configured_snapshot_is_an_error_not_an_opt_out() {
        let d = fixture();
        let r = d.path();
        let rules = tempfile::tempdir().unwrap();
        assert!(check(rules.path(), r, "main").unwrap().is_none());
        layers().save(rules.path()).unwrap();
        write(r, PLAYER, CALLER);
        commit(r, "base");
        assert!(check(rules.path(), r, "missing-base").is_err());
        git(r, &["checkout", "-qb", "feature"]).unwrap();
        write(r, "Assets/_Project/Scripts/UI/Broken.asmdef", "{");
        commit(r, "malformed assembly definition");
        let err = check(rules.path(), r, "main").unwrap_err();
        assert!(format!("{err:#}").contains("Broken.asmdef"), "{err:#}");
        let mut disabled = layers();
        disabled.mode = "off".into();
        disabled.save(rules.path()).unwrap();
        assert!(check(rules.path(), r, "main").unwrap().unwrap().blocking.is_empty());
        let bad_policy = ArchitectureConfig::path(rules.path());
        std::fs::write(bad_policy, "[").unwrap();
        assert!(check(rules.path(), r, "main").is_err());
    }

    #[test]
    fn diverged_default_branch_uses_the_shared_ancestor() {
        let d = fixture();
        let r = d.path();
        write(r, UI, HUD);
        write(r, PLAYER, CALLER);
        commit(r, "base with existing debt");
        git(r, &["branch", "feature"]).unwrap();
        write(r, PLAYER, "namespace Game { public class Player {} }");
        commit(r, "unrelated debt fix on main");
        git(r, &["checkout", "-q", "feature"]).unwrap();
        write(r, PLAYER, &format!("\n{CALLER}"));
        commit(r, "only whitespace on feature");
        assert!(check_with(&layers(), r, "main").unwrap().blocking.is_empty());
    }

    #[test]
    fn only_new_violations_and_rules_from_the_project_root() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git(r, &["init", "-q", "-b", "main"]).unwrap();
        git(r, &["config", "core.autocrlf", "false"]).unwrap();
        git(r, &["config", "user.email", "t@example.com"]).unwrap();
        git(r, &["config", "user.name", "t"]).unwrap();
        write(r, "Assets/_Project/Scripts/UI/Hud.cs", "namespace Game.UI { public class Hud { } }");
        // an existing violation (Gameplay → UI) stays on the books but is not "new"
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay {\n  public class Player { Hud hud; }\n}\n");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "base"]).unwrap();
        git(r, &["checkout", "-qb", "feature"]).unwrap();
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay {\n\n  public class Player {\n    Hud hud;\n    void Go() { var h = FindObjectOfType<Hud>(); }\n  }\n}\n");
        write(r, "Assets/_Project/Scripts/Gameplay/Enemy.cs", "namespace Game.Gameplay { public class Enemy { public static Enemy Instance; } }");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "feature"]).unwrap();

        let rules = tempfile::tempdir().unwrap();
        assert!(check(rules.path(), r, "main").unwrap().is_none(), "no rules file → no gate");
        preset("clean-layers").unwrap().save(rules.path()).unwrap();
        let g = check(rules.path(), r, "main").unwrap().unwrap();
        assert_eq!(g.checked_files, 3);
        let rules_hit: Vec<&str> = g.introduced.iter().map(|v| v.rule.as_str()).collect();
        assert!(rules_hit.contains(&"forbidden-api") && rules_hit.contains(&"singleton"), "{rules_hit:?}");
        assert!(!g.introduced.iter().any(|v| v.rule == "layer-dependency"), "the Hud reference existed before (moved, not new): {:#?}", g.introduced);
        assert_eq!(g.blocking.iter().map(|v| v.rule.as_str()).collect::<Vec<_>>(), vec!["forbidden-api"], "singleton only warns");
        assert!(g.summary().contains("1 blocking"));
        // warn mode: nothing blocks
        let mut warn = preset("clean-layers").unwrap();
        warn.mode = "warn".into();
        let g = check_with(&warn, r, "main").unwrap();
        assert!(g.blocking.is_empty() && !g.introduced.is_empty());
    }
}
