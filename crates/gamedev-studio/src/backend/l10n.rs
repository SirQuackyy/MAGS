//! UXML overflow check for the localization autopilot: every UXML text that the
//! `localization_string_extractor` keyed is re-rendered with the longest pending translation
//! of that key through the `ui_resolution_matrix_renderer` layout (16:9 1080p/4K, 21:9,
//! 16:10). Translations that overflow their element get a review flag.

use anyhow::Result;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::l10n::{OverflowCheck, Proposal};
use studio_media::localization::StringSource;

pub fn uxml_overflow_check() -> OverflowCheck {
    Arc::new(|root: &Path, props: &mut [Proposal]| {
        if let Err(e) = check(root, props) {
            tracing::warn!("l10n overflow check skipped: {e:#}");
        }
    })
}

fn xml_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Flags proposals whose text overflows a UXML element (only the longest translation per key
/// is rendered). Returns how many proposals were flagged.
pub fn check(root: &Path, props: &mut [Proposal]) -> Result<usize> {
    if props.is_empty() || !root.join("Assets").is_dir() {
        return Ok(0);
    }
    let rep = studio_media::localization::extract(root, &[PathBuf::from("Assets")])?;
    // key → index of its longest proposal
    let mut longest: HashMap<&str, usize> = HashMap::new();
    for (i, p) in props.iter().enumerate() {
        let e = longest.entry(p.key.as_str()).or_insert(i);
        if p.text.chars().count() > props[*e].text.chars().count() {
            *e = i;
        }
    }
    let mut by_file: BTreeMap<&str, Vec<(&studio_media::localization::Entry, usize)>> = BTreeMap::new();
    for e in rep.entries.iter().filter(|e| e.source == StringSource::Uxml) {
        if let Some(&i) = longest.get(e.key.as_str()) {
            by_file.entry(e.file.as_str()).or_default().push((e, i));
        }
    }
    let mut flags: Vec<(usize, String)> = vec![];
    for (file, items) in by_file {
        let path = root.join(file);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let mut subst: Vec<(String, usize)> = vec![];
        for (e, i) in items {
            let Some(line) = lines.get_mut(e.line.saturating_sub(1)) else { continue };
            let from = format!("=\"{}\"", xml_attr(&e.text));
            if line.contains(&from) {
                *line = line.replacen(&from, &format!("=\"{}\"", xml_attr(&props[i].text)), 1);
                subst.push((props[i].text.clone(), i));
            }
        }
        if subst.is_empty() {
            continue;
        }
        // Dot-prefixed: Unity never imports it; same folder so relative style sheets resolve.
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("screen");
        let tmp = path.with_file_name(format!(".{stem}.l10n-check.uxml"));
        std::fs::write(&tmp, lines.join("\n"))?;
        let report = studio_media::uxml::render_matrix(&tmp, &studio_media::uxml::MatrixOptions::default());
        let _ = std::fs::remove_file(&tmp);
        let Ok(report) = report else { continue };
        let mut done: HashSet<usize> = HashSet::new();
        for res in &report.per_resolution {
            for o in &res.text_overflow {
                let Some((_, i)) = subst.iter().find(|(t, _)| *t == o.text) else { continue };
                if done.insert(*i) {
                    flags.push((
                        *i,
                        format!(
                            "overflows {} in {file} at {} (needs {:.0}×{:.0} px, has {:.0}×{:.0})",
                            o.element, res.name, o.needed_px[0], o.needed_px[1], o.available_px[0], o.available_px[1]
                        ),
                    ));
                }
            }
        }
    }
    let n = flags.len();
    for (i, f) in flags {
        props[i].flags.push(f);
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_the_longest_translation_that_overflows() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let ui = root.join("Assets/_Project/UI");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(
            ui.join("Menu.uxml"),
            "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n  <ui:Button name=\"play\" text=\"Play\" style=\"width: 120px; height: 40px; font-size: 20px; white-space: nowrap;\" />\n</ui:UXML>\n",
        )
        .unwrap();
        let entries = studio_media::localization::extract(root, &[PathBuf::from("Assets")]).unwrap().entries;
        let key = entries.iter().find(|e| e.text == "Play").map(|e| e.key.clone()).expect("extractor keys the button");
        let p = |locale: &str, text: &str| Proposal { collection: "UI".into(), key: key.clone(), locale: locale.into(), source: "Play".into(), text: text.into(), ..Default::default() };
        let mut props = vec![p("fr", "Jouer"), p("de", "Jetzt das Abenteuer beginnen & spielen"), Proposal { key: "other".into(), ..p("fr", "x") }];
        assert_eq!(check(root, &mut props).unwrap(), 1);
        assert!(props[0].flags.is_empty() && props[2].flags.is_empty());
        assert!(props[1].flags[0].starts_with("overflows Button#play in Assets/_Project/UI/Menu.uxml"), "{:?}", props[1].flags);
        // the temporary copy is gone and the original is untouched
        let names: Vec<_> = std::fs::read_dir(&ui).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["Menu.uxml"]);
        let mut fits = vec![p("fr", "Jouer")];
        assert_eq!(check(root, &mut fits).unwrap(), 0);
    }
}
