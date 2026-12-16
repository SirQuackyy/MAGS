//! Prioritize early checks from measured per-test visits. Partial coverage
//! never waives a required suite, even if no changed file matches.
use super::opencover::{project_relative, result_files};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
fn visited(
    xml: &str,
    paths: &BTreeSet<String>,
    scores: &mut BTreeMap<String, usize>,
) -> Result<()> {
    let doc = roxmltree::Document::parse(xml)?;
    anyhow::ensure!(
        doc.root_element().has_tag_name("CoverageSession"),
        "unexpected coverage format"
    );
    for module in doc.descendants().filter(|x| x.has_tag_name("Module")) {
        let matching: BTreeSet<_> = module
            .descendants()
            .filter(|x| x.has_tag_name("File"))
            .filter(|x| {
                x.attribute("fullPath")
                    .is_some_and(|p| paths.contains(&project_relative(p)))
            })
            .filter_map(|x| x.attribute("uid"))
            .collect();
        let methods: BTreeMap<_, _> = module
            .descendants()
            .filter(|x| x.has_tag_name("TrackedMethod"))
            .filter_map(|x| Some((x.attribute("uid")?, x.attribute("name")?)))
            .collect();
        for point in module
            .descendants()
            .filter(|x| x.has_tag_name("SequencePoint"))
        {
            let file = point.attribute("fileid").or_else(|| {
                point
                    .ancestors()
                    .find(|x| x.has_tag_name("Method"))?
                    .children()
                    .find(|x| x.has_tag_name("FileRef"))?
                    .attribute("uid")
            });
            if !file.is_some_and(|x| matching.contains(x)) {
                continue;
            }
            for v in point
                .descendants()
                .filter(|x| x.has_tag_name("TrackedMethodRef"))
            {
                let Some(name) = v.attribute("uid").and_then(|k| methods.get(k)) else {
                    continue;
                };
                if name.len() <= 192
                    && !name.chars().any(char::is_control)
                    && v.attribute("vc")
                        .and_then(|x| x.parse::<u64>().ok())
                        .unwrap_or(0)
                        > 0
                {
                    *scores.entry(name.to_string()).or_default() += 1;
                }
            }
        }
    }
    Ok(())
}
pub fn prioritize(root: &Path, paths: &BTreeSet<String>) -> Vec<String> {
    if paths.is_empty() {
        return vec![];
    }
    let mut scores = BTreeMap::new();
    let mut left = 32 * 1024 * 1024;
    for file in result_files(root).into_iter().take(64) {
        if !file.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            continue;
        }
        let Ok(info) = file.symlink_metadata() else {
            continue;
        };
        if !info.is_file() || info.len() > left {
            continue;
        }
        left -= info.len();
        if let Ok(xml) = std::fs::read_to_string(file) {
            let _ = visited(&xml, paths, &mut scores);
        }
    }
    let mut rows: Vec<_> = scores.into_iter().collect();
    rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    rows.into_iter().take(12).map(|(name, _)| name).collect()
}
#[test]
fn test_visits_are_module_and_file_local() {
    let mut out = BTreeMap::new();
    let xml = r#"<CoverageSession><Module><File uid="1" fullPath="C:\src\Assets\A.cs"/><TrackedMethod uid="7" name="Tests.Hit"/><TrackedMethod uid="8" name="Tests.Unrelated"/><SequencePoint fileid="1"><TrackedMethodRef uid="7" vc="1"/><TrackedMethodRef uid="8" vc="0"/></SequencePoint></Module><Module><SequencePoint fileid="1"><TrackedMethodRef uid="7" vc="1"/></SequencePoint></Module></CoverageSession>"#;
    visited(xml, &["Assets/A.cs".into()].into(), &mut out).unwrap();
    assert_eq!(out, BTreeMap::from([("Tests.Hit".into(), 1)]));
}
