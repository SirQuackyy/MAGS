//! Explicit Unity validation is separate from a local approval. It cannot
//! approve a review, start an Editor or replay an uncertain import.
use super::*;
use studio_core::review::ImportReceipt;
mod intent;
pub(super) use intent::Intent;

pub(super) fn describe(path: &Path, reply: &Value) -> Result<String> {
    let kind = reply["type"].as_str().unwrap_or("Unknown");
    let positive = |field: &str| {
        reply[field]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| anyhow::anyhow!("Missing importer details"))
    };
    let ext = path.extension().and_then(|s| s.to_str());
    if reply["usable"] != true {
        return Ok(if ext == Some("glb") {
            "Unity did not load a mesh. Check the GLB importer."
        } else {
            "Unity could not load this asset. Check its import settings."
        }
        .into());
    }
    let info = match (ext, kind) {
        (Some("glb"), "GameObject") => {
            let meshes = positive("meshes")?;
            let mut description = format!("{meshes} mesh use{}", if meshes == 1 { "" } else { "s" });
            if let (Ok(unique), Ok(vertices), Some(triangles)) = (
                positive("uniqueMeshes"),
                positive("importedVertices"),
                reply["importedTriangles"].as_u64(),
            ) {
                if unique <= meshes {
                    description.push_str(&format!(
                        " · {unique} distinct · {vertices} vertices · {triangles} triangles in triangle submeshes",
                    ));
                }
            }
            description
        }
        (Some("wav"), "AudioClip") => format!(
            "{} Hz · {} ch · {:.2} s",
            positive("rate")?,
            positive("channels")?,
            positive("samples")? as f64 / positive("rate")? as f64
        ),
        (Some("png"), "Texture2D") => {
            let mut description = format!("{} × {} px", positive("width")?, positive("height")?);
            if let Ok(levels) = positive("mipLevels") {
                description.push_str(&format!(" · {levels} mip level{}", if levels == 1 { "" } else { "s" }));
            }
            if let Some(format) = reply["graphicsFormat"].as_str().filter(|format| {
                !format.is_empty() && format.len() <= 64
                    && format.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            }) {
                description.push_str(&format!(" · {format}"));
            }
            description
        }
        _ => anyhow::bail!("Unrecognized Unity import"),
    };
    Ok(format!("Unity loaded {kind} · {info}"))
}

pub(super) struct Check {
    pub epoch: String,
    pub note: String,
    pub fix: Option<String>,
    measurement: Option<forge::UnityImportMeasurement>,
}

fn sprite_fix(path: &Path, reply: &Value) -> Option<String> {
    if path.extension()? != "png" || reply["usable"] != false || reply["type"] != "Cubemap" {
        return None;
    }
    let hash = reply["fixSprite"].as_str()?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_string())
}

async fn inspect(
    root: PathBuf,
    epoch: String,
    receipt: ImportReceipt,
    fix: Option<String>,
) -> Result<Check> {
    let path = Path::new(&receipt.destination);
    let same =
        || forge::read_source(&root, path).is_ok_and(|b| forge::digest(&b) == receipt.sha256);
    let guid = settings::identity(&root, path).ok_or_else(|| anyhow::anyhow!("No Unity ID"))?;
    ensure!(same(), "Approved bytes changed");
    let session = EditorSession::attach(&root).await?;
    ensure!(
        session.epoch.as_deref() == Some(&epoch),
        "Editor reconnected"
    );
    let meta = PathBuf::from(format!("{}.meta", receipt.destination));
    let metadata = forge::digest(&forge::read_source(&root, &meta)?);
    let args = json!({"action":"assetVerify","path":receipt.destination,"guid":guid,"sha256":receipt.sha256,"fixSprite":fix,"metadata":metadata});
    let result = session.request("editor_objects", args).await?;
    ensure!(
        result["epoch"] == epoch
            && result["path"] == receipt.destination
            && result["sha256"] == receipt.sha256
            && result["guid"] == guid
            && settings::identity(&root, path).as_ref() == Some(&guid)
            && result.get("metadata").is_none_or(|hash| {
                hash.as_str().is_some_and(|expected| {
                    forge::read_source(&root, &meta).is_ok_and(|bytes| forge::digest(&bytes) == expected)
                })
            })
            && same(),
        "Import changed"
    );
    let repair = sprite_fix(path, &result);
    let mut note = if repair.is_some() {
        "Unity loaded a cubemap. Set one 2D sprite? This edits local import settings.".to_owned()
    } else {
        let mut summary = describe(path, &result)?;
        if fix.is_some() {
            summary.push_str(" · Settings changed locally");
        }
        summary
    };
    let measurement = match forge::record_unity_import(&root, &receipt, &result, &note) {
        Ok(record) => record,
        Err(_) => {
            note.push_str(" · Measurement not retained");
            None
        }
    };
    Ok(Check {
        epoch,
        note,
        fix: repair,
        measurement,
    })
}

impl StudioApp {
    pub(super) fn forge_epoch(&self) -> Option<String> {
        let e = &self.editor;
        (e.connected
            && e.state["assetVerify"] == true
            && e.state["playing"] == false
            && e.project_move_available())
        .then(|| e.state["epoch"].as_str().map(str::to_owned))
        .flatten()
    }
    pub(super) fn check_import(&mut self, shown: &Intent, cx: &mut Context<Self>) {
        let Some(epoch) = self.forge_epoch() else {
            return;
        };
        let Some(root) = self.output_root() else {
            return;
        };
        if self.tab != Tab::Forge {
            return;
        }
        let v = &mut self.editor.variants;
        if v.busy.is_some()
            || v.archived()
            || v.error
            || v.root.as_ref() != Some(&root)
            || v.history.pending.is_some()
        {
            return;
        }
        let Some(take) = v.set.as_ref().and_then(|s| s.takes.get(v.selected)) else {
            return;
        };
        if v.history.current.as_ref() != Some(&take.sha) || take.bytes > 16 * 1024 * 1024 {
            return;
        }
        let Some(r) = v
            .history
            .current_receipt
            .as_ref()
            .filter(|r| r.sha256 == take.sha)
        else {
            return;
        };
        let fix = if shown.repair() {
            let Some(hash) = v
                .unity
                .as_ref()
                .filter(|c| c.epoch == epoch)
                .and_then(|c| c.fix.clone())
            else {
                return;
            };
            Some(hash)
        } else {
            None
        };
        if v.decision.pending.is_some()
            || !shown.matches(
                &v.decision.controls,
                &self.editor.dock.visit_token,
                &epoch,
                r,
                fix.as_deref(),
            )
        {
            return;
        }
        let receipt = r.clone();
        let visit = Arc::downgrade(&self.editor.dock.visit_token);
        // Retire both buttons before handing work to the runtime. A queued
        // second click stays stale even after the first operation finishes.
        v.decision = Decision::default();
        let key = Arc::new(());
        v.busy = Some(key.clone());
        v.unity = None;
        let task =
            self.backend
                .rt
                .spawn(inspect(root.clone(), epoch.clone(), receipt.clone(), fix));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                let attached = s.tab == Tab::Forge
                    && visit.ptr_eq(&Arc::downgrade(&s.editor.dock.visit_token))
                    && s.output_root().as_ref() == Some(&root)
                    && s.forge_epoch().as_ref() == Some(&epoch);
                let v = &mut s.editor.variants;
                if !v.is_current(&key) {
                    return;
                }
                v.busy = None;
                if !attached || v.history.current_receipt.as_ref() != Some(&receipt) {
                    v.unity = None;
                    v.notice = Some("Import check lost its original context. Inspect Unity before trying again.".into());
                    cx.notify();
                    return;
                }
                v.unity = Some(match result {
                    Ok(Ok(mut check)) => {
                        v.history.current_import_measurement = check.measurement.take();
                        check
                    }
                    _ => Check {
                        epoch,
                        note: "Unity result unverified. Check the Editor and reload.".into(),
                        fix: None,
                        measurement: None,
                    },
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_explicit_cubemap_mismatch_carries_a_repair_hash() {
        let mut result = json!({"type":"Cubemap","usable":false,"fixSprite":"a".repeat(64)});
        assert!(sprite_fix(Path::new("image.png"), &result).is_some());
        assert!(sprite_fix(Path::new("image.wav"), &result).is_none());
        result["fixSprite"] = json!("old");
        assert!(sprite_fix(Path::new("image.png"), &result).is_none());
    }

    #[test]
    fn never_equate_a_default_asset_or_mismatched_type_with_a_loaded_model() {
        let model = Path::new("lamp.glb");
        assert!(
            describe(model, &json!({"type":"DefaultAsset","usable":false}))
                .unwrap()
                .contains("did not load")
        );
        assert!(
            describe(
                model,
                &json!({"type":"Texture2D","usable":true,"width":12,"height":23})
            )
            .is_err()
        );
        assert!(
            describe(
                model,
                &json!({"type":"GameObject","usable":true,"meshes":0})
            )
            .is_err()
        );
        assert!(
            describe(
                model,
                &json!({"type":"GameObject","usable":true,"meshes":2})
            )
            .unwrap()
            .contains("2 mesh")
        );
        assert!(
            describe(
                Path::new("take.wav"),
                &json!({"type":"AudioClip","usable":true,"rate":48000,"channels":2,"samples":96000})
            )
            .unwrap()
            .contains("2.00 s")
        );
    }

    #[test]
    fn exposes_unity_imported_geometry_and_texture_settings_when_available() {
        let mut model = json!({
            "type":"GameObject", "usable":true, "meshes":3, "uniqueMeshes":2,
            "importedVertices":50, "importedTriangles":16,
        });
        assert_eq!(describe(Path::new("lamp.glb"), &model).unwrap(),
            "Unity loaded GameObject · 3 mesh uses · 2 distinct · 50 vertices · 16 triangles in triangle submeshes");
        model["uniqueMeshes"] = json!(4);
        assert_eq!(describe(Path::new("lamp.glb"), &model).unwrap(), "Unity loaded GameObject · 3 mesh uses");
        let texture = json!({"type":"Texture2D","usable":true,"width":32,"height":16,
            "mipLevels":1,"graphicsFormat":"R8G8B8A8_SRGB"});
        assert_eq!(describe(Path::new("lamp.png"), &texture).unwrap(),
            "Unity loaded Texture2D · 32 × 16 px · 1 mip level · R8G8B8A8_SRGB");
    }
}
