//! Both sides use files recorded in the import plan. Current may reference
//! preview-only entries in the same exact destination folder.
use super::*;
use std::collections::BTreeMap;

struct Side {
    path: PathBuf,
    linked: BTreeMap<String, IncludedFile>,
    bytes: u64,
}

fn link_labels(
    current: Option<&BTreeMap<String, IncludedFile>>,
    proposed: &BTreeMap<String, IncludedFile>,
) -> BTreeMap<String, &'static str> {
    let mut linked = BTreeMap::new();
    if let Some(current) = current {
        for name in current.keys() {
            linked.insert(name.clone(), "Linked by Current");
        }
    }
    for (name, proposed_file) in proposed {
        let label = match current {
            Some(current) => match current.get(name) {
                Some(before) if before == proposed_file => "Linked by both · same content",
                Some(_) => "Linked by both · content changed",
                None => "Linked by Proposed",
            },
            None => "Linked by Proposed · Current unverified",
        };
        linked.insert(name.clone(), label);
    }
    linked
}

fn collect(
    item: &Item,
    main: &ImportChange,
    files: &[ImportChange],
    current: Option<&BTreeMap<String, IncludedFile>>,
    folder: &Path,
    remaining: &mut u64,
    active: &impl Fn() -> bool,
) -> Result<Side> {
    std::fs::create_dir(folder)?;
    let start = *remaining;
    let mut materialize = |source: Item, expected: &IncludedFile| -> Result<(PathBuf, IncludedFile)> {
        ensure!(active(), "Selection changed");
        ensure!(source.name() == expected.name, "Changed resource name");
        *remaining = remaining
            .checked_sub(expected.bytes)
            .context("Model comparison exceeds 128 MiB")?;
        Ok((copy_verified(&source, expected, folder, active)?, expected.clone()))
    };
    let current_item = |destination: PathBuf| Item {
        root: item.root.clone(),
        rel: destination,
        source: "Current",
        review: None,
        expected_sha: None,
    };
    let input_for = |entry: &ImportChange| -> Result<(Item, IncludedFile)> {
        if current.is_some() {
            let expected = entry.current.as_ref().context("Missing current resource")?;
            ensure!(expected.name == entry.proposed.name, "Changed resource name");
            Ok((current_item(entry.destination.clone().into()), expected.clone()))
        } else {
            Ok((item.attachment(&entry.proposed), entry.proposed.clone()))
        }
    };
    let (source, expected) = input_for(main)?;
    let (path, _) = materialize(source, &expected)?;
    let mut linked = BTreeMap::new();
    for relative in studio_core::review::resources::gltf_review_resources(&path)? {
        // Import plans currently carry sibling files only. Match the full
        // destination too, so similarly named entries cannot be substituted.
        let name = relative
            .file_name()
            .and_then(|v| v.to_str())
            .context("Invalid resource name")?;
        ensure!(
            relative == Path::new(name) && name != main.proposed.name,
            "Expected a sibling resource"
        );
        let target = Path::new(&main.destination).with_file_name(name);
        let mut rows = files
            .iter()
            .filter(|entry| entry.proposed.name == name && Path::new(&entry.destination) == target);
        let row = rows.next();
        ensure!(rows.next().is_none(), "Ambiguous reviewed resource");
        let (_, identity) = if let Some(row) = row {
            let (source, expected) = input_for(row)?;
            materialize(source, &expected)?
        } else {
            let original = current
                .and_then(|links| links.get(name))
                .context("Missing reviewed resource")?;
            materialize(current_item(target), original)?
        };
        linked.insert(name.to_owned(), identity);
    }
    ensure!(active(), "Selection changed");
    Ok(Side {
        path,
        linked,
        bytes: start - *remaining,
    })
}

pub(super) fn prepare(
    item: &Item,
    main: &ImportChange,
    files: &[ImportChange],
    current_links: &BTreeMap<String, IncludedFile>,
    active: &impl Fn() -> bool,
) -> Result<Media> {
    ensure!(
        item.name() == main.proposed.name && active(),
        "Selection changed"
    );
    let dir = tempfile::Builder::new()
        .prefix("mags-model-review-")
        .tempdir()?;
    let mut remaining = LIMIT;
    let new = collect(
        item,
        main,
        files,
        None,
        &dir.path().join("proposed"),
        &mut remaining,
        active,
    )?;
    let mut warning = None;
    let mut note = None;
    let mut linked = link_labels(main.current.is_none().then_some(&BTreeMap::new()), &new.linked);
    let size = |n| comparison::impact::size(u128::from(n));
    if let Some(old) = &main.current {
        match collect(
            item,
            main,
            files,
            Some(current_links),
            &dir.path().join("current"),
            &mut remaining,
            active,
        ) {
            Ok(before) if old != &main.proposed || before.linked != new.linked => {
                if !new.linked.is_empty() || !before.linked.is_empty() {
                    let shared = before.linked.iter().filter_map(|(name, original)| {
                        new.linked.get(name).map(|proposed| original == proposed)
                    });
                    let (unchanged, replaced) = shared.fold((0, 0), |(unchanged, replaced), same| {
                        if same { (unchanged + 1, replaced) } else { (unchanged, replaced + 1) }
                    });
                    let current_only = before.linked.len() - unchanged - replaced;
                    let proposed_only = new.linked.len() - unchanged - replaced;
                    note = Some(format!(
                        "Model + linked files · {} → {}\n{} → {} linked · each side verified\n{unchanged} unchanged · {replaced} changed · {current_only} Current only · {proposed_only} Proposed only",
                        size(before.bytes),
                        size(new.bytes),
                        before.linked.len(),
                        new.linked.len()
                    ));
                }
                return Ok(Media {
                    linked: link_labels(Some(&before.linked), &new.linked),
                    pair: Some(Pair {
                        _dir: dir,
                        current: before.path,
                        proposed: new.path,
                        kind: AssetKind::Model,
                        linked_only: old == &main.proposed,
                    }),
                    note,
                    ..Default::default()
                });
            }
            Ok(before) => {
                linked = link_labels(Some(&before.linked), &new.linked);
            }
            Err(_) => {
                ensure!(active(), "Selection changed");
                warning = Some(
                    "Current model unavailable. A/B requires both models and all recorded linked files within 128 MiB.",
                );
            }
        }
    }
    if !new.linked.is_empty() {
        note = Some(format!(
            "Proposed model · {} linked files verified · {} total",
            new.linked.len(),
            size(new.bytes)
        ));
    }
    Ok(Media {
        linked,
        single: Some((dir, new.path)),
        note,
        warning,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests;
