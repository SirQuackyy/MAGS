//! The current side always comes from the exact import path in the role
//! worktree. A manually pinned picture is never evidence for an approval.
use super::*;
use studio_core::review::{import_plan, ImportChange, ImportPlan};

pub(super) struct Comparison {
    pub(super) plan: ImportPlan,
    selected: usize,
    pub(super) current: Option<Photo>,
    pub(super) texture: Option<texture_impact::Report>,
    pub(super) pair: Option<versions::Pair>,
    pair_unavailable: bool,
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
        let (pair, pair_unavailable) = match versions::Pair::prepare(item, change, &active) {
            Ok(v) => (v, false),
            Err(_) => (None, true),
        };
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
            texture,
            plan,
            selected,
            current,
            pair,
            pair_unavailable,
        }))
    }

    pub(super) fn selected(&self) -> &ImportChange {
        &self.plan.files[self.selected]
    }

    /// Name, byte count and digest must all agree. A changed manifest cannot
    /// inherit the operation or delta of a different companion in the same slot.
    pub(super) fn companion(
        &self,
        file: &studio_core::review::IncludedFile,
    ) -> Option<&ImportChange> {
        let mut matches = self
            .plan
            .files
            .iter()
            .skip(1)
            .filter(|row| &row.proposed == file);
        let row = matches.next()?;
        matches.next().is_none().then_some(row)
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
                "{:.1} KiB  ·  {}",
                f.bytes as f64 / 1024.,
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
                    .child(div().text_color(rgb(0x96bbff)).child(entry.action()))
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
        if self.pair_unavailable {
            panel = panel.child(div().text_color(rgb(WARN)).child(
                "File details only for Current. A/B needs two local, self-contained versions under 128 MiB combined.",
            ));
        }
        if self.selected == 0 {
            let mut added = 0;
            let mut replaced = 0;
            let mut delta = 0i128;
            for f in &self.plan.files {
                match &f.current {
                    None => added += 1,
                    Some(now) if now != &f.proposed => replaced += 1,
                    _ => {}
                }
                delta += i128::from(f.proposed.bytes)
                    - i128::from(f.current.as_ref().map_or(0, |v| v.bytes));
            }
            panel = panel
                .child(label("Complete import set"))
                .child(format!(
                    "{added} new · {replaced} replaced · {} identical",
                    self.plan.files.len() - added - replaced
                ))
                .child(format!("{:+.1} KiB on disk", delta as f64 / 1024.));
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use studio_core::{db::Db, review::sha256_file};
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
        };
        let parent = inspect(&item).unwrap();
        let compared = parent.comparison.as_ref().unwrap();
        assert_eq!(
            compared.companion(&parent.included[0]).unwrap().action(),
            "Add"
        );
        let mut changed = parent.included[0].clone();
        changed.bytes += 1;
        assert!(compared.companion(&changed).is_none());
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
