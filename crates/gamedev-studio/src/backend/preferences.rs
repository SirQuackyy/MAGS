//! Only this explicit set crosses the authenticated desktop channel.
//! Never serialize the config, paths, model credentials, grants or command rules.
use super::*;
use anyhow::{ensure, Result};
use std::collections::BTreeMap;
pub type Values = BTreeMap<String, u64>;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    from: u64,
    to: u64,
    version: u64,
}

macro_rules! shared {
    ($($name:literal => $section:ident.$field:ident),*; $($key:literal => $area:ident.$number:ident $min:literal $max:literal),*)=>{
        pub fn values(config:&StudioConfig)->Values{
            let mut out=Values::new();
            $(out.insert($name.into(),config.$section.$field as u64);)*
            $(if ($min..=$max).contains(&(config.$area.$number as u64)) {out.insert($key.into(),config.$area.$number as u64);})*
            out
        }
        pub fn set(c:&mut StudioConfig,k:&str,n:u64)->Result<()>{
            match k{
                $($name if n<=1=>c.$section.$field=n==1,)*
                $($key if ($min..=$max).contains(&n)=>c.$area.$number=n as _,)*
                _=>anyhow::bail!("Unsupported sync preference")
            }
            Ok(())
        }
    }
}
shared! {
    "autopilot"=>autopilot.enabled, "autoResolve"=>autopilot.auto_resolve_conflicts,
    "validateUnity"=>autopilot.validate_unity_drafts, "autoMerge"=>autopilot.auto_merge_to_main,
    "stopOnFailure"=>autopilot.stop_on_failure, "autoApprove"=>autopilot.auto_approve_blueprints,
    "autoAccept"=>autopilot.auto_accept_passing_assets, "quickEdit"=>autopilot.quick_edit_auto,
    "notifications"=>harness.notifications, "autoPresets"=>harness.auto_import_presets,
    "autoPR"=>harness.auto_open_pr, "allowBatch"=>unity.allow_batch,
    "onlineAssets"=>asset_library.online, "defaultFolders"=>asset_library.include_default_folders,
    "updates"=>updates.check_on_startup;
    "parallel"=>harness.max_parallel_agents 1 32, "retries"=>harness.max_task_retries 0 20,
    "parallelFeatures"=>autopilot.max_parallel_features 1 16, "downloadMB"=>asset_library.max_download_mb 1 8192
}

fn patched(current: &StudioConfig, patch: &BTreeMap<String, Edit>) -> Result<StudioConfig> {
    let mut next = current.clone();
    let existing = values(current);
    // Older gateway snapshots can still contain pending count edits. Retire
    // just those keys without dropping simultaneous changes to active fields.
    let retired = |name: &str| matches!(name, "scriptLimit" | "assetLimit");
    ensure!(
        !patch.is_empty() && patch.keys().filter(|k| !retired(k)).count() <= existing.len(),
        "Invalid setting count"
    );
    for (name, edit) in patch {
        if retired(name) { continue; }
        ensure!(
            edit.version > 0 && existing.contains_key(name),
            "Unknown preference"
        );
        if existing.get(name) == Some(&edit.from) {
            set(&mut next, name, edit.to)?
        }
    }
    next.validate()?;
    Ok(next)
}
impl Backend {
    pub fn receive_settings(&self, raw: &str) -> Values {
        let Ok(patch) = serde_json::from_str::<BTreeMap<String, Edit>>(raw) else {
            return Values::new();
        };
        let attempted = || -> Result<()> {
            let mut current = self.config.lock().unwrap();
            let next = patched(&current, &patch)?;
            if values(&next) == values(&current) {
                return Ok(());
            }
            ensure!(self.config_path.is_some(), "No configuration store");
            self.persist_locked(&mut current, next)?;
            self.log(
                Level::Info,
                "sync",
                "Companion settings applied to this desktop.",
            );
            Ok(())
        };
        if let Err(e) = attempted() {
            self.log(
                Level::Warn,
                "sync",
                format!("Could not save Companion settings. {e}"),
            );
            return patch
                .into_iter()
                .map(|(name, e)| (name, e.version))
                .collect();
        }
        Values::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_updates_reject_wrong_types_stale_bases_and_private_fields() {
        let c = StudioConfig::default();
        let apply = |name: &str, from, to| {
            patched(
                &c,
                &BTreeMap::from([(
                    name.into(),
                    Edit {
                        from,
                        to,
                        version: 2,
                    },
                )]),
            )
        };
        assert!(
            apply("autoResolve", 0, 1)
                .unwrap()
                .autopilot
                .auto_resolve_conflicts
        );
        assert!(
            !apply("autoResolve", 1, 1)
                .unwrap()
                .autopilot
                .auto_resolve_conflicts
        );
        assert!(apply("autoResolve", 0, 2).is_err());
        assert!(apply("parallelFeatures", 1, 42).is_err());
        assert!(apply("auto_approve_commands", 0, 1).is_err());
        assert_eq!(values(&c).len(), 19);
        let mut changes = BTreeMap::new();
        for name in ["scriptLimit", "assetLimit"] {
            assert!(!values(&c).contains_key(name));
            assert!(set(&mut c.clone(), name, 30).is_err());
            changes.insert(name.into(), Edit { from: 30, to: 10, version: 1 });
        }
        changes.insert("autoResolve".into(), Edit { from: 0, to: 1, version: 2 });
        assert!(patched(&c, &changes).unwrap().autopilot.auto_resolve_conflicts);
        changes.insert("unrecognized".into(), Edit { from: 0, to: 1, version: 3 });
        assert!(patched(&c, &changes).is_err());
        assert_eq!(
            apply("parallelFeatures", 1, 3)
                .unwrap()
                .autopilot
                .max_parallel_features,
            3
        );
    }
}
