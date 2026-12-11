//! Items & system kits backend: "Build in Unity" for Design/items (the bridge's `items_build`)
//! and "Add to scene" for the common systems kits (`system_kit_hookup`). Both talk to the open
//! Editor through the file-mailbox bridge (no sockets) and only run on a click.

use super::Backend;
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::time::Duration;
use studio_core::events::{Level, StudioEvent};
use studio_core::items::{self, validate, ItemsDb};
use studio_core::unity::{CallOptions, UnityBridge};

impl Backend {
    fn online_bridge(&self, root: &Path, what: &str) -> Result<UnityBridge> {
        let bridge = UnityBridge::new(root, self.config().unity.editor_path.clone());
        if !bridge.is_online() {
            bail!("open the project in Unity first — {what} runs inside the Editor");
        }
        Ok(bridge)
    }

    /// Validate Design/items, then build the inventory kit's assets in the open Editor.
    pub async fn items_build(&self, root: &Path) -> Result<()> {
        let r2 = root.to_path_buf();
        let (plan, report) = tokio::task::spawn_blocking(move || -> Result<_> {
            let db = ItemsDb::load(&r2)?.context("no Design/items/*.toml yet — Create template first")?;
            Ok((items::build_plan(&r2, &db), validate::analyze(&db)))
        })
        .await??;
        if report.errors > 0 {
            bail!("Design/items has {} error(s) — fix them (see the findings) before building", report.errors);
        }
        if !root.join(studio_core::unity_requests::starter_kit("inventory").map(|k| k.install_dir()).unwrap_or_default()).is_dir() {
            bail!("install the inventory starter kit first (Setup → Starter kits, or the Install kit button)");
        }
        let bridge = self.online_bridge(root, "the items build")?;
        let opts = CallOptions { timeout: Duration::from_secs(300), role: "studio".into(), allow_batch: false };
        let r = bridge.call("items_build", serde_json::json!({ "plan": plan }), &opts).await?.into_result()?;
        let n = |k: &str| r[k].as_array().map(|a| a.len()).unwrap_or(0);
        self.log(
            Level::Info,
            "items",
            format!(
                "items built: {} created, {} updated, {} unchanged{}{}{}",
                n("created"),
                n("updated"),
                r["unchanged"].as_u64().unwrap_or(0),
                if n("missingIcons") > 0 { format!(", {} without icon", n("missingIcons")) } else { String::new() },
                if n("orphans") > 0 { format!(", {} old asset(s) no longer in Design/items (kept)", n("orphans")) } else { String::new() },
                if n("warnings") > 0 { format!(" — warnings: {}", r["warnings"]) } else { String::new() },
            ),
        );
        let _ = self.tx.try_send(StudioEvent::Toast { title: "Items built".into(), body: "ItemDefinition / recipe / loot assets are up to date in Unity.".into() });
        Ok(())
    }

    /// Add a system kit's components to the open scene (after installing the kit).
    pub async fn system_kit_hookup(&self, root: &Path, kit: &str) -> Result<()> {
        let starter = studio_core::unity_requests::starter_kit(kit).with_context(|| format!("unknown kit {kit}"))?;
        if !root.join(starter.install_dir()).is_dir() {
            self.install_starter(root, kit, None).await?;
            bail!("installed the {kit} kit — let Unity compile, then click Add to scene again");
        }
        let args = studio_core::system_kits::hookup_args(kit, None)?;
        let bridge = self.online_bridge(root, "adding the kit to a scene")?;
        let opts = CallOptions { timeout: Duration::from_secs(120), role: "studio".into(), allow_batch: false };
        let r = bridge.call("system_kit_hookup", args, &opts).await?.into_result()?;
        let added: Vec<String> = r["added"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.rsplit('.').next().unwrap_or(s).to_owned())).collect()).unwrap_or_default();
        self.log(
            Level::Info,
            "starter",
            format!(
                "{kit}: {} on {} in {}{}",
                if added.is_empty() { "already set up".to_string() } else { format!("added {}", added.join(", ")) },
                r["gameObject"].as_str().unwrap_or("?"),
                r["scene"].as_str().filter(|s| !s.is_empty()).unwrap_or("the open scene"),
                r["warnings"].as_array().filter(|w| !w.is_empty()).map(|w| format!(" — {}", w.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; "))).unwrap_or_default()
            ),
        );
        Ok(())
    }
}
