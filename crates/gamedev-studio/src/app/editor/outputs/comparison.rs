//! The current side always comes from the exact import path in the role
//! worktree. A manually pinned picture is never evidence for an approval.
use super::*;
use studio_core::review::{import_plan, ImportChange, ImportPlan};

pub(super) mod impact;

pub(super) struct Comparison {
    pub(super) impact_first: bool,
    pub(super) plan: ImportPlan,
    pub(super) unity: Option<studio_core::review::unity_comparison::Report>,
    selected: usize,
    budget: SourceBudget,
    pub(super) current: Option<Photo>,
    pub(super) texture: Option<texture_impact::Report>,
    pub(super) media: versions::Media,
}

impl Comparison {
    pub(super) fn load(
        item: &Item,
        output: &Loaded,
        active: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let Some(r) = item
            .review
            .as_deref()
            .filter(|r| r.status == ReviewStatus::Pending)
        else {
            return Ok(None);
        };
        ensure!(active(), "Selection changed");
        let plan = import_plan(r)?;
        let selected = plan
            .files
            .iter()
            .position(|change| {
                change.proposed.name == item.name()
                    && change.proposed.sha256 == output.sha
                    && change.proposed.bytes == output.bytes
            })
            .context("Submission changed. Refresh Review.")?;
        let change = &plan.files[selected];
        let mut current = None;
        let media = versions::Media::prepare(item, change, &plan.files, plan.current_model_links(), &active);
        ensure!(active(), "Selection changed");
        if let Some(before) = &change.current {
            // Do not feed imported movies, models or animations to a second
            // decoder. Their file comparison is still available below.
            if output.photo.is_some()
                && output.sequence.is_empty()
                && item.category() == "Image"
                && item.extension() != "gif"
            {
                let target = Item {
                    source: "Current",
                    root: r.worktree.clone(),
                    rel: change.destination.clone().into(),
                    review: None,
                    expected_sha: None,
                };
                let loaded = decode_output(&target, &active)?;
                ensure!(
                    loaded.sha == before.sha256 && loaded.bytes == before.bytes,
                    "Current file changed. Refresh Review."
                );
                current = loaded.photo;
            }
        }
        let texture = texture_impact::Report::read(
            output,
            change.current.is_some(),
            current.as_ref(),
            &active,
        );
        ensure!(active(), "Selection changed");
        Ok(Some(Self {
            impact_first: false,
            unity: None,
            texture,
            plan,
            selected,
            budget: if selected == 0 {
                SourceBudget::recorded(&r.auto_report, &r.path)
            } else {
                SourceBudget::default()
            },
            current,
            media,
        }))
    }

    pub(super) fn selected(&self) -> &ImportChange {
        &self.plan.files[self.selected]
    }

    pub(super) fn budget_label(&self) -> Option<String> {
        let (limit, audited_proposed) = self.budget.triangles?;
        self.media.triangle_budget_label(limit, audited_proposed)
    }

    pub(super) fn verified_triangle_limit(&self) -> Option<u64> {
        let (limit, audited_proposed) = self.budget.triangles?;
        self.media.verified_proposed_triangles(audited_proposed).then_some(limit)
    }

    fn importer(&self) -> Option<Div> {
        use studio_core::review::ImporterPlan;
        let entry = self.selected();
        if entry.destination.ends_with(".meta") {
            return None;
        }
        let mut section = col().gap_1().pt_1().child(label("Unity importer"));
        match self.plan.importer_for(self.selected) {
            Some(ImporterPlan::Generate) => section = section.child("Create metadata on import"),
            Some(ImporterPlan::Retain(hash)) => {
                section = section.child("Keep existing metadata").child(label(format!(
                    "SHA-256 · {}",
                    hash.chars().take(12).collect::<String>()
                )));
            }
            Some(ImporterPlan::Included(file)) => {
                section = section
                    .child(format!("{} included metadata", file.action()))
                    .child(label(format!(
                        "{} · {}",
                        file.proposed.name,
                        file.proposed.sha256.chars().take(12).collect::<String>()
                    )));
            }
            None => {
                section = section.child(
                    div()
                        .text_color(rgb(WARN))
                        .child("Metadata unclear · refresh Review"),
                )
            }
        }
        Some(section)
    }

    pub(super) fn source_model_summary(&self) -> Option<Div> {
        let rows = self.media.geometry_label()?;
        Some(
            col()
                .flex_none()
                .p_2()
                .gap_1()
                .rounded_md()
                .bg(rgb(0x202838))
                .child(label("Source model · Current → Proposed"))
                .children(self.media.resource_labels().into_iter().flatten().map(|value| div().child(value)))
                .children(self.media.resource_budget_labels(self.budget.materials, self.budget.texture_px)
                    .into_iter().flatten().map(|budget| div().text_color(rgb(0x96bbff)).child(budget)))
                .when_some(self.budget_label(), |panel, budget| {
                    panel.child(div().text_color(rgb(0x96bbff)).child(budget))
                })
                .children(rows.map(|value| div().child(value))),
        )
    }

    pub(super) fn details(&self) -> Div {
        let entry = self.selected();
        let display = |f: &studio_core::review::IncludedFile| {
            format!(
                "{}  ·  {}",
                impact::size(u128::from(f.bytes)),
                f.sha256.chars().take(12).collect::<String>()
            )
        };
        let current = entry
            .current
            .as_ref()
            .map(display)
            .unwrap_or_else(|| "No file at destination".into());
        let mut panel = col()
            .flex_none()
            .p_2()
            .gap_1()
            .rounded_md()
            .bg(rgb(0x202838))
            .child(
                row()
                    .child(div().text_color(rgb(0x96bbff)).child(
                        if self.media.pair.as_ref().is_some_and(|pair| pair.linked_only) {
                            "Model file unchanged"
                        } else { entry.action() }
                    ))
                    .child(div().flex_1())
                    .child(label("Role worktree")),
            )
            .when_some(self.plan.base(), |d, (branch, head)| {
                d.child(
                    label(format!(
                        "{}  ·  {}",
                        branch,
                        head.chars().take(10).collect::<String>()
                    ))
                    .truncate(),
                )
            })
            .child(entry.destination.clone())
            .child(label("Current"))
            .child(current)
            .child(label("Proposed"))
            .child(display(&entry.proposed))
            .children(self.importer());
        if let Some(note) = &self.media.note {
            panel = panel.child(div().text_color(rgb(0x94c9ff)).child(note.clone()));
        }
        if self.selected == 0 && self.media.pair.is_some() {
            panel = panel.children(self.plan.current_model_links().values().filter(|file| {
                self.media.link_label(&file.name) == Some("Linked by Current")
            }).map(|file| label(format!(
                "{} · Current model reference only · {}", file.name, impact::size(u128::from(file.bytes))
            ))));
        }
        if let Some(why) = self.media.warning {
            panel = panel.child(div().text_color(rgb(WARN)).child(why));
        }
        if self.selected == 0 {
            let (counts, sizes) = self.summary();
            panel = panel
                .child(label("File sizes · full submission"))
                .child(sizes)
                .child(counts);
        } else {
            panel = panel.child(format!("{}{}", entry.action(), impact::difference(entry)));
        }
        panel
    }
}

#[derive(Default)]
struct SourceBudget {
    triangles: Option<(u64, u64)>,
    materials: Option<(u64, u64)>,
    texture_px: Option<(u64, u64)>,
}

impl SourceBudget {
    fn recorded(report: &serde_json::Value, staged_path: &str) -> Self {
        if report["path"].as_str() != Some(staged_path) {
            return Self::default();
        }
        let audit = &report["audit"];
        let limit = |name: &str, measured| audit["budget"][name].as_u64().zip(measured);
        let materials = audit["materials"].as_array().and_then(|slots| {
            let names = slots.iter().map(serde_json::Value::as_str).collect::<Option<std::collections::HashSet<_>>>()?;
            (names.len() == slots.len()).then_some(names.len() as u64)
        });
        let texture_px = audit["textures"].as_array().and_then(|textures| {
            textures.iter().try_fold(0, |largest: u64, texture| {
                let width = texture["width"].as_u64()?;
                let height = texture["height"].as_u64()?;
                (width > 0 && height > 0).then_some(largest.max(width.max(height)))
            })
        });
        Self {
            triangles: limit("maxTris", audit["triangles"].as_u64()),
            materials: limit("maxMaterials", materials),
            texture_px: limit("maxTexturePx", texture_px),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use studio_core::{db::Db, review::sha256_file};

    #[test]
    fn triangle_limit_is_only_taken_from_the_matching_submission_audit() {
        let mut audit = json!({"path":"_Staging/lamp.glb","audit":{"budget":{"maxTris":2000},"triangles":1250}});
        assert_eq!(SourceBudget::recorded(&audit, "_Staging/lamp.glb").triangles, Some((2000, 1250)));
        assert_eq!(SourceBudget::recorded(&audit, "_Staging/lamp2.glb").triangles, None);
        audit["audit"]["budget"]["maxTris"] = serde_json::Value::Null;
        assert_eq!(SourceBudget::recorded(&audit, "_Staging/lamp.glb").triangles, None);
    }

    #[test]
    fn resource_limits_require_exact_audit_and_complete_measurements() {
        let path = "_Staging/lamp.glb";
        let mut audit = json!({"path":path,"audit":{
            "budget":{"maxMaterials":3,"maxTexturePx":1024},
            "materials":["glass","metal"],
            "textures":[{"width":512,"height":1024},{"width":256,"height":256}]
        }});
        let result = SourceBudget::recorded(&audit, path);
        assert_eq!(result.materials, Some((3, 2)));
        assert_eq!(result.texture_px, Some((1024, 1024)));
        let wrong = SourceBudget::recorded(&audit, "_Staging/other.glb");
        assert_eq!((wrong.materials, wrong.texture_px), (None, None));
        audit["audit"]["textures"][0]["width"] = json!(0);
        audit["audit"]["materials"][1] = json!("glass");
        let incomplete = SourceBudget::recorded(&audit, path);
        assert_eq!((incomplete.materials, incomplete.texture_px), (None, None));
        audit["audit"]["textures"] = json!([]);
        assert_eq!(SourceBudget::recorded(&audit, path).texture_px, Some((1024, 0)));
    }
    #[test]
    fn staged_companion_compares_the_role_destination_and_never_a_same_named_project_file() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let rel = "_Staging/pier/models/lamp.glb";
        let path = root.join(rel);
        let adjacent = path.with_file_name("lamp_main.png");
        let dest = root.join("Assets/_Project/Art/Models/pier/lamp_main.png");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"geometry").unwrap();
        let make = |p: &Path, w: u32| {
            image::RgbaImage::from_pixel(w, 4, image::Rgba([120, 12, 14, 255]))
                .save(p)
                .unwrap()
        };
        make(&adjacent, 17);
        make(&root.join("Assets/lamp_main.png"), 32);
        let db = Db::open_in_memory().unwrap();
        let id = db
            .insert_review_item(
                "pier",
                Some("lamp"),
                AssetKind::Model,
                Role::Modeling3d,
                &root,
                rel,
                &json!({}),
                true,
                "",
                &[],
                &sha256_file(&path).unwrap(),
            )
            .unwrap();
        let item = Item {
            root,
            rel: rel.into(),
            source: "Review",
            review: db.review_item(id).unwrap().map(Box::new),
            expected_sha: None,
        };
        let parent = inspect(&item).unwrap();
        let compared = parent.comparison.as_ref().unwrap();
        assert_eq!(
            compared.companions(&parent.included).unwrap().0[0].action(),
            "Add"
        );
        let mut changed = parent.included[0].clone();
        changed.bytes += 1;
        assert!(compared.companions(&[changed]).is_none());
        let side = item.attachment(&parent.included[0]);
        let new = inspect(&side).unwrap().comparison.unwrap();
        assert!(new.current.is_none());
        assert_eq!(new.selected().action(), "Add");
        make(&dest, 7);
        let before = sha256_file(&dest).unwrap();
        let pair = inspect(&side).unwrap();
        let compared = pair.comparison.unwrap();
        assert_eq!(compared.current.as_ref().unwrap().width, 7);
        assert_eq!(pair.photo.unwrap().width, 17);
        assert_eq!(compared.selected().action(), "Replace");
        assert_eq!(compared.selected().current.as_ref().unwrap().sha256, before);
        assert_eq!(sha256_file(&dest).unwrap(), before);
        assert!(side.decision_target().is_none());
        assert!(side.parent_submission().unwrap().same(&item));
        assert!(inspect_active(&side, || false).is_err());
    }
}

#[test]
fn unopened_pointer_companion_blocks_an_import_preview() {
    use std::fs;
    use studio_core::{db::Db, review::sha256_file};
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path().canonicalize().unwrap();
    let staged = "_Staging/pier/models/lamp.glb";
    let main = root.join(staged);
    fs::create_dir_all(main.parent().unwrap()).unwrap();
    fs::write(&main, b"model").unwrap();
    fs::write(
        main.with_file_name("lamp_n.png"),
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 4194304\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let db = Db::open_in_memory().unwrap();
    let id = db
        .insert_review_item(
            "pier",
            Some("lamp"),
            AssetKind::Model,
            Role::Modeling3d,
            &root,
            staged,
            &json!({}),
            true,
            "",
            &[],
            &sha256_file(&main).unwrap(),
        )
        .unwrap();
    let item = Item {
        root,
        rel: staged.into(),
        source: "Review",
        review: db.review_item(id).unwrap().map(Box::new),
        expected_sha: None,
    };
    assert!(inspect(&item)
        .err()
        .unwrap()
        .to_string()
        .contains("Git LFS pointer only"));
    assert_eq!(
        db.review_item(id).unwrap().unwrap().status,
        ReviewStatus::Pending
    );
    assert_eq!(fs::read(main).unwrap(), b"model");
}
