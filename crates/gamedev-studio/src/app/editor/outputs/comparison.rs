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
    triangle_budget: Option<(u64, u64)>,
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
        let media = versions::Media::prepare(item, change, &plan.files, &active);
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
            triangle_budget: (selected == 0)
                .then(|| recorded_triangle_budget(&r.auto_report, &r.path))
                .flatten(),
            current,
            media,
        }))
    }

    pub(super) fn selected(&self) -> &ImportChange {
        &self.plan.files[self.selected]
    }

    pub(super) fn budget_label(&self) -> Option<String> {
        let (limit, audited_proposed) = self.triangle_budget?;
        self.media.triangle_budget_label(limit, audited_proposed)
    }

    pub(super) fn verified_triangle_limit(&self) -> Option<u64> {
        let (limit, audited_proposed) = self.triangle_budget?;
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
        if let Some(rows) = self.media.geometry_label() {
            panel = panel
                .child(label("Source geometry · Current → Proposed"))
                .when_some(self.budget_label(), |d, budget| {
                    d.child(div().text_color(rgb(0x96bbff)).child(budget))
                })
                .children(rows.map(|value| div().child(value)));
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

fn recorded_triangle_budget(report: &serde_json::Value, staged_path: &str) -> Option<(u64, u64)> {
    if report.get("path")?.as_str()? != staged_path {
        return None;
    }
    let audit = report.get("audit")?;
    Some((
        audit.get("budget")?.get("maxTris")?.as_u64()?,
        audit.get("triangles")?.as_u64()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use studio_core::{db::Db, review::sha256_file};

    #[test]
    fn triangle_limit_is_only_taken_from_the_matching_submission_audit() {
        let mut audit = json!({"path":"_Staging/lamp.glb","audit":{"budget":{"maxTris":2000},"triangles":1250}});
        assert_eq!(recorded_triangle_budget(&audit, "_Staging/lamp.glb"), Some((2000, 1250)));
        assert_eq!(recorded_triangle_budget(&audit, "_Staging/lamp2.glb"), None);
        audit["audit"]["budget"]["maxTris"] = serde_json::Value::Null;
        assert_eq!(recorded_triangle_budget(&audit, "_Staging/lamp.glb"), None);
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
