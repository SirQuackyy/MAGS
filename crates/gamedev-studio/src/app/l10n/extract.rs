use crate::widgets::{TextInput, button, theme::*};
use anyhow::{Context as _, Result, bail, ensure};
use gpui::{Context, Entity, div, prelude::*, rgb};
use std::fs;
use std::path::Path;
use studio_core::guard::resolve_in_root;
use studio_media::localization::{self, ExtractReport, WriteReport};

use super::{StudioApp, input};

const ROWS_PER_PAGE: usize = 6;

#[derive(Default)]
pub(super) struct ExtractUi {
    source: Option<Entity<TextInput>>,
    table: Option<Entity<TextInput>>,
    review: Option<Extraction>,
    page: usize,
    busy: bool,
    status: Option<String>,
}

struct Extraction {
    source: String,
    output: String,
    previous: Option<Vec<u8>>,
    csv: Vec<u8>,
    strings: ExtractReport,
    merge: WriteReport,
}

fn current_csv(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(fs::read(path)?)),
        Ok(_) => bail!("Expected a regular CSV file at the review destination."),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Extraction {
    fn prepare(root: &Path, source: String, table: &str) -> Result<Self> {
        let (path, source) = resolve_in_root(root, &source)?;
        let metadata =
            fs::symlink_metadata(&path).context("Find the UXML or C# source in this project")?;
        ensure!(
            metadata.is_dir()
                || (metadata.is_file()
                    && matches!(
                        path.extension().and_then(|v| v.to_str()),
                        Some("uxml" | "cs")
                    )),
            "Choose a project folder or a UXML or C# source file."
        );
        ensure!(
            table.chars().any(|ch| ch.is_ascii_alphanumeric()),
            "Enter a table name with at least one letter or number."
        );
        let table = studio_core::db::slugify(table.trim(), 40);
        let output = format!("Assets/_Project/Localization/{table}.csv");
        let destination = resolve_in_root(root, &output)?.0;
        let previous = current_csv(&destination)?;
        let strings = localization::extract(root, &[path])?;
        let scratch = tempfile::tempdir()?;
        let staged_csv = scratch.path().join("preview.csv");
        if let Some(bytes) = &previous {
            if !bytes.is_empty() {
                let sheet = studio_core::l10n::from_csv(std::str::from_utf8(bytes)?)
                    .context("The existing file is not a supported localization CSV")?;
                ensure!(
                    !sheet
                        .locales
                        .iter()
                        .any(|code| code.eq_ignore_ascii_case("en"))
                        || bytes
                            .split(|byte| *byte == b'\n')
                            .next()
                            .is_some_and(|line| {
                                String::from_utf8_lossy(line)
                                    .split(',')
                                    .any(|field| field.trim().trim_matches('"') == "English(en)")
                            }),
                    "Use the English(en) column header in the existing CSV to avoid creating a second English column."
                );
            }
            fs::write(&staged_csv, bytes)?;
        }
        let merge = localization::write_table_csv(&staged_csv, &strings.entries, "English(en)")?;
        let csv = fs::read(staged_csv)?;
        Ok(Self {
            source,
            output,
            previous,
            csv,
            strings,
            merge,
        })
    }

    fn write(&self, root: &Path) -> Result<()> {
        ensure!(self.merge.added > 0, "There are no new strings to write.");
        let (source, _) = resolve_in_root(root, &self.source)?;
        let current = localization::extract(root, &[source])?;
        ensure!(
            current.entries == self.strings.entries,
            "Source strings changed. Prepare another preview."
        );
        let (destination, _) = resolve_in_root(root, &self.output)?;
        let directory = destination
            .parent()
            .context("The CSV has no parent directory")?;
        fs::create_dir_all(directory)?;
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        use std::io::Write as _;
        staged.write_all(&self.csv)?;
        ensure!(
            current_csv(&destination)? == self.previous,
            "The CSV changed. Prepare another preview."
        );
        if self.previous.is_some() {
            staged.persist(&destination)?;
        } else {
            staged.persist_noclobber(&destination)?;
        }
        Ok(())
    }
}

impl StudioApp {
    pub(super) fn extraction_section(
        &mut self,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let section = self.nav.sections.clone();
        let ui = &mut self.l10n_ui.extract;
        let source = ui
            .source
            .get_or_insert_with(|| input(cx, "Project source file or folder", "Assets".into()))
            .clone();
        let table = ui
            .table
            .get_or_insert_with(|| input(cx, "Table name", "UI".into()))
            .clone();
        let mut panel = section.panel("Extract strings")
            .child(div().text_xs().text_color(rgb(MUTED)).child("Review player-facing text found in UXML and C#. Export an English source CSV for import in Unity."))
            .child(source.clone())
            .child(table.clone());
        if ui.busy {
            return panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Checking source strings…"),
            );
        }
        panel = panel.child(
            button("l10n-extract", "Preview extraction", ACCENT).on_click(cx.listener(
                move |app, _, _, cx| {
                    if app.backend.project_generation() != generation || app.l10n_ui.extract.busy {
                        return;
                    }
                    let Some(studio) = app.backend.studio() else {
                        return;
                    };
                    let root = studio.paths.root.clone();
                    let source = source.read(cx).text.clone();
                    let table = table.read(cx).text.clone();
                    let ui = &mut app.l10n_ui.extract;
                    ui.review = None;
                    ui.status = None;
                    ui.busy = true;
                    app.run_bg(
                        "l10n",
                        async move {
                            Ok(tokio::task::spawn_blocking(move || {
                                Extraction::prepare(&root, source, &table)
                            })
                            .await
                            .context("Extraction worker failed")
                            .and_then(|result| result))
                        },
                        cx,
                        move |app, result| {
                            if app.backend.project_generation() == generation {
                                let ui = &mut app.l10n_ui.extract;
                                ui.busy = false;
                                ui.page = 0;
                                match result {
                                    Ok(review) => ui.review = Some(review),
                                    Err(error) => ui.status = Some(format!("{error:#}")),
                                }
                            }
                        },
                    );
                    cx.notify();
                },
            )),
        );
        if let Some(status) = &ui.status {
            panel = panel.child(div().text_xs().text_color(rgb(TEXT)).child(status.clone()));
        }
        let Some(review) = &ui.review else {
            return panel;
        };
        let report = &review.strings;
        let additions = review.merge.added;
        let total = report.entries.len() + report.skipped.len() + review.merge.conflicts.len();
        let page = ui.page;
        let pages = total.div_ceil(ROWS_PER_PAGE).max(1);
        let rows = review
            .merge
            .conflicts
            .iter()
            .map(|row| {
                (
                    format!("Existing value kept · {}", row.key),
                    format!("Current  {}\nExtracted  {}", row.existing, row.incoming),
                    WARN,
                )
            })
            .chain(report.entries.iter().map(|row| {
                (
                    format!("{}:{} · {}", row.file, row.line, row.key),
                    row.text.clone(),
                    TEXT,
                )
            }))
            .chain(report.skipped.iter().map(|row| {
                (
                    format!("{}:{} · Skipped · {}", row.file, row.line, row.reason),
                    row.text.clone(),
                    MUTED,
                )
            }));
        let mut actions = div().flex().flex_wrap().gap_2();
        for (label, next) in [
            ("Previous", page.checked_sub(1)),
            ("Next", (page + 1 < pages).then_some(page + 1)),
        ] {
            if let Some(next) = next {
                actions = actions.child(
                    button(("l10n-extract-page", next as u64), label, ACCENT).on_click(
                        cx.listener(move |app, _, _, cx| {
                            if app.backend.project_generation() == generation {
                                app.l10n_ui.extract.page = next;
                                cx.notify();
                            }
                        }),
                    ),
                );
            }
        }
        if additions > 0 {
            actions = actions.child(
                button(
                    "l10n-extract-write",
                    format!("Write {additions} new strings to CSV"),
                    OK,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.backend.project_generation() != generation || app.l10n_ui.extract.busy {
                        return;
                    }
                    let Some(studio) = app.backend.studio() else {
                        return;
                    };
                    let Some(review) = app.l10n_ui.extract.review.take() else {
                        return;
                    };
                    let root = studio.paths.root.clone();
                    app.l10n_ui.extract.busy = true;
                    app.run_bg(
                        "l10n",
                        async move {
                            Ok(tokio::task::spawn_blocking(move || {
                                review.write(&root)?;
                                Ok::<_, anyhow::Error>(review.output)
                            })
                            .await
                            .context("Export worker failed")
                            .and_then(|result| result))
                        },
                        cx,
                        move |app, result| {
                            if app.backend.project_generation() == generation {
                                let ui = &mut app.l10n_ui.extract;
                                ui.busy = false;
                                ui.status = Some(match result {
                                    Ok(path) => format!("Exported the reviewed CSV to {path}"),
                                    Err(error) => format!("{error:#}"),
                                });
                            }
                        },
                    );
                    cx.notify();
                })),
            );
        }
        panel.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} files scanned · {additions} new strings · {} existing values kept · {} skipped · Page {} of {pages}",
            report.files_scanned, review.merge.conflicts.len(), report.skipped.len(), page + 1,
        )))
        .child(div().text_xs().text_color(rgb(TEXT)).child(review.output.clone()))
        .children(rows.skip(page * ROWS_PER_PAGE).take(ROWS_PER_PAGE).map(|(location, value, color)| {
            div().flex().flex_col().p_2().bg(rgb(PANEL2))
                .child(div().text_xs().text_color(rgb(MUTED)).child(location))
                .child(div().text_sm().text_color(rgb(color)).child(value))
        }))
        .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_read_only_and_refuses_new_source_or_destination() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let source = root.join("Menu.uxml");
        let first = br#"<Label text="Harbor lanterns" />"#;
        fs::write(&source, first).unwrap();
        let review = Extraction::prepare(root, "Menu.uxml".into(), "Menu").unwrap();
        let destination = root.join(&review.output);
        assert!(!destination.exists());
        fs::write(&source, br#"<Label text="Closing the harbor" />"#).unwrap();
        assert!(review.write(root).is_err());
        assert!(!destination.exists());
        fs::write(&source, first).unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, b"External text").unwrap();
        assert!(review.write(root).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"External text");
        fs::remove_file(&destination).unwrap();
        review.write(root).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), review.csv);
    }
}
