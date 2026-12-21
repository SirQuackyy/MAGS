use super::*;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Weak,
};

const SOURCE_LIMIT: u64 = 1024 * 1024;
const CONTEXT: usize = 4;
const CHANGED: &str =
    "Source changed after analysis. Run Code Health again to locate this finding.";

pub(super) struct Selection {
    finding: code_health::Finding,
}

pub(in crate::app) struct Line {
    pub(in crate::app) number: usize,
    pub(in crate::app) text: String,
}

fn source_path(root: &Path, relative: &str) -> Result<PathBuf, &'static str> {
    let path = Path::new(relative);
    if !path.starts_with("Assets") && !path.starts_with("Packages") {
        return Err("The reported file is outside the project's source folders.");
    }
    super::super::editor::project_path(root, path).map_err(|_| "The project file is unavailable.")
}

fn read(
    root: &Path,
    finding: &code_health::Finding,
    started: SystemTime,
) -> Result<Vec<Line>, &'static str> {
    excerpt(root, &finding.file, finding.line, started, CHANGED)
}

pub(in crate::app) fn excerpt(
    root: &Path,
    relative: &str,
    line: usize,
    observed: SystemTime,
    changed: &'static str,
) -> Result<Vec<Line>, &'static str> {
    let path = source_path(root, relative)?;
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "cs" | "asmdef" | "asmref"
            )
        })
    {
        return Err("This finding has no inline source preview.");
    }
    let mut file = File::open(&path).map_err(|_| "The source file could not be opened.")?;
    let unavailable = "The source file could not be read.";
    let meta = file.metadata().map_err(|_| unavailable)?;
    let modified = meta.modified().map_err(|_| unavailable)?;
    if modified > observed {
        return Err(changed);
    }
    if meta.len() > SOURCE_LIMIT {
        return Err("The source file exceeds the 1 MiB preview limit.");
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(SOURCE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable)?;
    let current = path.symlink_metadata().map_err(|_| unavailable)?;
    if !current.is_file()
        || bytes.len() as u64 != meta.len()
        || current.len() != meta.len()
        || current.modified().map_err(|_| unavailable)? != modified
    {
        return Err(changed);
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "The source file is outside the UTF-8 preview format.")?;
    let first = line.saturating_sub(CONTEXT).max(1);
    let last = line.saturating_add(CONTEXT);
    let mut found = false;
    let lines = text
        .lines()
        .zip(1..)
        .skip(first - 1)
        .take(last - first + 1)
        .map(|(text, number)| {
            found |= number == line;
            let mut chars = text.chars();
            let mut text: String = chars
                .by_ref()
                .take(180)
                .map(|ch| {
                    if ch.is_control() && ch != '\t' {
                        '�'
                    } else {
                        ch
                    }
                })
                .collect::<String>()
                .replace('\t', "    ");
            if chars.next().is_some() {
                text.push('…');
            }
            Line { number, text }
        })
        .collect();
    found
        .then_some(lines)
        .ok_or("The reported line is unavailable in this file.")
}

impl StudioApp {
    pub(super) fn code_health_current(&self, owner: &Weak<Studio>) -> bool {
        self.backend.studio().is_some_and(|studio| {
            owner.ptr_eq(&Arc::downgrade(&studio)) && self.code_health.owner.owns(Some(&studio))
        })
    }

    pub(super) fn open_code_health_source(
        &mut self,
        report: &Weak<HealthReport>,
        finding: &code_health::Finding,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        if !self.code_health.owner.owns(Some(&studio))
            || self
                .code_health
                .report
                .as_ref()
                .is_none_or(|current| !report.ptr_eq(&Arc::downgrade(current)))
        {
            return;
        }
        let Some(started) = self.code_health.scan_started else {
            return;
        };
        let selection = Arc::new(Selection {
            finding: finding.clone(),
        });
        self.code_health.source = Some(selection.clone());
        self.code_health.excerpt = None;
        let owner = Arc::downgrade(&studio);
        let root = studio.paths.root.clone();
        let requested = selection.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read(&root, &requested.finding, started) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.code_health_current(&owner)
                    && app
                        .code_health
                        .source
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &selection))
                {
                    app.code_health.excerpt = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn code_health_source(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(selection) = self.code_health.source.clone() else {
            return div();
        };
        let finding = &selection.finding;
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button("ch-source-back", "Back to findings", ACCENT).on_click(cx.listener(
                    |app, _, _, cx| {
                        app.code_health.source = None;
                        app.code_health.excerpt = None;
                        cx.notify();
                    },
                )),
            )
            .child(chip(
                finding.severity.label(),
                severity_color(finding.severity),
            ))
            .child(chip(finding.rule.clone(), MUTED));
        if matches!(self.code_health.excerpt, Some(Ok(_))) {
            let target = selection.clone();
            header = header.child(
                button("ch-source-open", "Open file externally", MUTED).on_click(cx.listener(
                    move |app, _, _, cx| {
                        let Some(studio) = app.backend.studio() else {
                            return;
                        };
                        if app.code_health.owner.owns(Some(&studio))
                            && app
                                .code_health
                                .source
                                .as_ref()
                                .is_some_and(|current| Arc::ptr_eq(current, &target))
                        {
                            if let Ok(file) = source_path(&studio.paths.root, &target.finding.file)
                            {
                                cx.open_with_system(&file);
                            }
                        }
                    },
                )),
            );
        }
        let mut view = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(header)
            .child(
                div()
                    .text_sm()
                    .font_family(MONO)
                    .text_color(rgb(TEXT))
                    .child(format!("{}:{}", finding.file, finding.line)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(finding.message.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(finding.hint.clone()),
            );
        match &self.code_health.excerpt {
            None => view.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Opening source…"),
            ),
            Some(Err(reason)) => view.child(div().text_xs().text_color(rgb(WARN)).child(*reason)),
            Some(Ok(lines)) => {
                let mut body = div()
                    .id("ch-excerpt")
                    .w_full()
                    .overflow_x_scroll()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .py_1();
                for line in lines {
                    let active = line.number == finding.line;
                    body = body.child(
                        div()
                            .flex()
                            .items_start()
                            .min_w_full()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .font_family(MONO)
                            .text_xs()
                            .when(active, |d| d.bg(rgb(0x283e63)))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(57.))
                                    .text_color(rgb(if active { TEXT } else { MUTED }))
                                    .child(format!(
                                        "{} {}",
                                        if active { "▶" } else { " " },
                                        line.number
                                    )),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_color(rgb(TEXT))
                                    .child(line.text.clone()),
                            ),
                    );
                }
                view = view
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Project source · Read-only"),
                    )
                    .child(body);
                view
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_targets_the_actual_line_and_refuses_changed_or_outside_sources() {
        let root = tempfile::tempdir().unwrap();
        let asset = root.path().join("Assets/Beacon.cs");
        std::fs::create_dir_all(asset.parent().unwrap()).unwrap();
        let script = (1..=55)
            .map(|i| format!("// line {i}"))
            .collect::<Vec<_>>()
            .join("\r\n");
        std::fs::write(&asset, script).unwrap();
        let finding =
            code_health::Finding::new("fixture", "Assets/Beacon.cs", 50, "", String::new(), "");
        let lines = read(root.path(), &finding, SystemTime::now()).ok().unwrap();
        assert_eq!(lines.len(), 9);
        assert_eq!(
            (lines[4].number, lines[4].text.as_str()),
            (50, "// line 50")
        );
        assert_eq!(
            read(root.path(), &finding, SystemTime::UNIX_EPOCH).err(),
            Some(CHANGED)
        );
        assert!(source_path(root.path(), "Assets/../.env").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&asset, root.path().join("Assets/Linked.cs")).unwrap();
            assert!(source_path(root.path(), "Assets/Linked.cs").is_err());
        }
    }
}
