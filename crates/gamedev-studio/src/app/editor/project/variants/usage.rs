//! Saved references to the previously approved destination. A text scan and
//! Unity's import database are distinct observations, never approval tokens.
use super::*;
use std::{sync::Weak, time::Instant};
use studio_core::{
    code_health::refs::usage::{self, Matches},
    review::ImportReceipt,
};

const PAGE: usize = 3;

struct Report {
    matches: Matches,
    captured: Instant,
    unity: Option<(String, u64)>,
}

#[derive(Default)]
pub(super) struct Usage {
    token: Option<Arc<()>>,
    result: Option<Report>,
    page: usize,
    failed: bool,
    expanded: Option<usize>,
}

fn same_target(root: &Path, r: &ImportReceipt) -> Result<String> {
    let path = Path::new(&r.destination);
    let id = settings::identity(root, path).ok_or_else(|| anyhow::anyhow!("No asset identity"))?;
    ensure!(
        forge::digest(&forge::read_source(root, path)?) == r.sha256,
        "Approved file changed"
    );
    Ok(id)
}

fn page(
    reply: &Value,
    epoch: &str,
    expected: &ImportReceipt,
    guid: &str,
    revision: &mut Option<u64>,
    previous: usize,
) -> Result<(usize, Option<String>)> {
    let rev = reply["revision"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("Missing project revision"))?;
    ensure!(
        reply["epoch"] == epoch
            && reply["path"] == expected.destination
            && reply["guid"] == guid
            && reply["sha256"] == expected.sha256
            && revision.is_none_or(|old| old == rev),
        "Usage scan changed"
    );
    *revision = Some(rev);
    let n = reply["visited"]
        .as_u64()
        .filter(|n| *n <= 32000)
        .ok_or_else(|| anyhow::anyhow!("Invalid page"))? as usize;
    ensure!(
        n > previous || (previous == 0 && reply["done"] == true),
        "Scan did not advance"
    );
    if reply["done"] == true {
        return Ok((n, None));
    }
    let next = reply["cursor"]
        .as_str()
        .filter(|c| c.len() == 32 && c.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow::anyhow!("Invalid scan continuation"))?;
    ensure!(reply["done"] == false, "Unknown scan state");
    Ok((n, Some(next.into())))
}

fn rows(reply: &Value, destination: &str, visited: usize) -> Result<Matches> {
    let number = |name: &str| {
        reply[name]
            .as_u64()
            .filter(|n| *n <= visited as u64)
            .map(|n| n as usize)
            .ok_or_else(|| anyhow::anyhow!("Invalid count"))
    };
    let checked = number("checked")?;
    let count = number("count")?;
    let skipped = number("skipped")?;
    let limited = reply["limited"]
        .as_bool()
        .ok_or_else(|| anyhow::anyhow!("Missing scan coverage"))?;
    let list = reply["files"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("No references"))?;
    ensure!(
        count <= checked && checked + skipped <= visited && list.len() == count.min(128),
        "Incomplete reference list"
    );
    let mut files = Vec::new();
    for value in list {
        let p = value
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid path"))?;
        ensure!(
            p.starts_with("Assets/")
                && p != destination
                && !p.contains(['\\', ':'])
                && !p.chars().any(char::is_control)
                && p.split('/').all(|c| !c.is_empty() && !c.starts_with('.')),
            "Invalid reference"
        );
        files.push(PathBuf::from(p));
    }
    files.sort();
    files.dedup();
    ensure!(files.len() == list.len(), "Duplicate reference");
    Ok(Matches {
        files,
        checked,
        count,
        skipped,
        limited,
    })
}

async fn from_editor(
    root: &Path,
    r: &ImportReceipt,
    guid: &str,
    epoch: &str,
    cancel: Weak<()>,
) -> Result<Report> {
    let session = EditorSession::attach(root).await?;
    ensure!(session.epoch.as_deref() == Some(epoch), "Editor changed");
    let mut cursor = None::<String>;
    let mut revision = None;
    let mut visited = 0;
    let started = Instant::now();
    loop {
        ensure!(
            cancel.upgrade().is_some() && started.elapsed() < Duration::from_secs(45),
            "Scan expired"
        );
        let mut args =
            json!({"action":"assetUsage","path":r.destination,"sha256":r.sha256,"guid":guid});
        if let Some(c) = &cursor {
            args["cursor"] = json!(c);
        }
        let reply = session.request("editor_objects", args).await?;
        (visited, cursor) = page(&reply, epoch, r, guid, &mut revision, visited)?;
        if cursor.is_none() {
            return Ok(Report {
                matches: rows(&reply, &r.destination, visited)?,
                captured: Instant::now(),
                unity: Some((epoch.into(), revision.unwrap())),
            });
        }
    }
}

impl StudioApp {
    fn usage_epoch(&self) -> Option<String> {
        let e = &self.editor;
        (e.connected && e.state["assetUsage"] == 1 && e.state["playing"] == false)
            .then(|| e.state["epoch"].as_str().map(str::to_owned))
            .flatten()
    }
    pub(super) fn scan_usage(&mut self, unity: bool, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        let epoch = if unity {
            let Some(e) = self.usage_epoch() else { return };
            Some(e)
        } else {
            None
        };
        let v = &mut self.editor.variants;
        let Some(receipt) = v.history.current_receipt.clone() else {
            return;
        };
        if v.root.as_ref() != Some(&root)
            || v.busy.is_some()
            || v.set.as_ref().is_none_or(|s| s.detached)
        {
            return;
        }
        let token = Arc::new(());
        let stop = Arc::downgrade(&token);
        v.usage = Usage {
            token: Some(token),
            ..Usage::default()
        };
        v.decision = Decision::default();
        cx.notify();
        let back = root.clone();
        let expected = receipt.clone();
        let task = self.backend.rt.spawn(async move {
            let inspect = |path: PathBuf, item: ImportReceipt| {
                tokio::task::spawn_blocking(move || same_target(&path, &item))
            };
            let guid = inspect(root.clone(), receipt.clone()).await??;
            let report = if let Some(epoch) = epoch {
                from_editor(&root, &receipt, &guid, &epoch, stop).await?
            } else {
                let path = root.clone();
                let id = guid.clone();
                let matches = tokio::task::spawn_blocking(move || {
                    usage::scan(&path, &id, || stop.upgrade().is_none())
                })
                .await??;
                Report {
                    matches,
                    captured: Instant::now(),
                    unity: None,
                }
            };
            ensure!(
                inspect(root, receipt).await?? == guid,
                "Asset identity changed"
            );
            anyhow::Ok(report)
        });
        let key = Arc::downgrade(v.usage.token.as_ref().unwrap());
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.output_root().as_ref() != Some(&back) {
                    return;
                }
                let v = &mut s.editor.variants;
                if !v
                    .usage
                    .token
                    .as_ref()
                    .is_some_and(|t| key.ptr_eq(&Arc::downgrade(t)))
                    || v.history.current_receipt.as_ref() != Some(&expected)
                {
                    return;
                }
                v.usage.token = None;
                match result {
                    Ok(Ok(report)) => v.usage.result = Some(report),
                    _ => v.usage.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn usage_valid(&self, report: &Report) -> bool {
        report.captured.elapsed() < Duration::from_secs(90)
            && report.unity.as_ref().is_none_or(|(epoch, revision)| {
                self.usage_epoch().as_ref() == Some(epoch)
                    && self.editor.state["assetRevision"].as_u64() == Some(*revision)
            })
    }

    pub(super) fn usage_panel(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let v = &self.editor.variants;
        let receipt = v.history.current_receipt.as_ref()?;
        let u = &v.usage;
        let linked = self.usage_epoch().is_some();
        let mut head = row()
            .flex_wrap()
            .child(div().text_xs().child("Used by"))
            .child(div().flex_1());
        if u.token.is_some() {
            head = head.child(label("Checking…").text_xs()).child(
                button("stop-usage", "Cancel", MUTED).on_click(cx.listener(|s, _, _, cx| {
                    s.editor.variants.usage = Usage::default();
                    cx.notify()
                })),
            );
        } else {
            head = head.child(
                measure(self, "scan-files", button("scan-files", "Files", MUTED))
                    .on_click(cx.listener(|s, _, _, cx| s.scan_usage(false, cx))),
            );
            if linked && receipt.files > 0 {
                head = head.child(
                    measure(
                        self,
                        "scan-unity",
                        button("scan-unity", "Check in Unity", ACCENT),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.scan_usage(true, cx))),
                );
            }
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(0x171d29))
            .child(head);
        if u.failed {
            return Some(
                panel.child(
                    label("Check unavailable. Reload the asset or retry.")
                        .text_xs()
                        .text_color(rgb(WARN)),
                ),
            );
        }
        let Some(report) = u.result.as_ref() else {
            if u.token.is_none() {
                panel = panel
                    .child(label("Inspect the current project copy before replacing it.").text_xs())
            }
            return Some(panel);
        };
        if !self.usage_valid(report) {
            return Some(
                panel.child(
                    label("Snapshot expired · Check again")
                        .text_xs()
                        .text_color(rgb(WARN)),
                ),
            );
        }
        let m = &report.matches;
        let kind = if report.unity.is_some() {
            "Unity · direct links"
        } else {
            "Saved text · GUID matches"
        };
        panel = panel.child(
            row()
                .child(chip(format!("{}", m.count), ACCENT))
                .child(label(kind).text_xs())
                .child(div().flex_1())
                .child(label(format!("{} checked", m.checked)).text_xs()),
        );
        if m.skipped > 0 || m.limited || m.count > m.files.len() {
            panel = panel.child(
                label(format!(
                    "Partial · {} skipped · {} listed",
                    m.skipped,
                    m.files.len()
                ))
                .text_xs()
                .text_color(rgb(WARN)),
            );
        }
        for (i, p) in m.files.iter().enumerate().skip(u.page * PAGE).take(PAGE) {
            let path = p.to_string_lossy().replace('\\', "/");
            let tag = match p.extension().and_then(|x| x.to_str()) {
                Some("prefab") => "Prefab",
                Some("unity") => "Scene",
                Some("mat") => "Material",
                _ => "Asset",
            };
            let open = u.expanded == Some(i);
            panel = panel.child(
                div()
                    .id(("usage-file", i))
                    .rounded_sm()
                    .p_1()
                    .text_xs()
                    .cursor_pointer()
                    .bg(rgb(if open { 0x273e60 } else { 0x222b3b }))
                    .hover(|s| s.bg(rgb(0x2a405c)))
                    .child(
                        row()
                            .child(div().flex_1().min_w_0().truncate().child(name(p)))
                            .child(label(tag).text_xs()),
                    )
                    .when(open, |d| {
                        d.child(div().text_color(rgb(0xacbdda)).child(path.clone()))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.editor.variants.usage.expanded = (!open).then_some(i);
                        cx.notify()
                    })),
            );
            if open {
                panel = panel.child(
                    button("copy-user-path", "Copy asset path", ACCENT).on_click(cx.listener(
                        move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()))
                        },
                    )),
                );
            }
        }
        let pages = m.files.len().div_ceil(PAGE);
        if pages > 1 {
            let mut pager = row()
                .child(label(format!("Page {} / {}", u.page + 1, pages)).text_xs())
                .child(div().flex_1());
            for (dir, available, tag, caption) in [
                (false, u.page > 0, "usage-back", "Prev"),
                (true, u.page + 1 < pages, "usage-next", "Next"),
            ] {
                if available {
                    pager = pager.child(measure(self, tag, button(tag, caption, ACCENT)).on_click(
                        cx.listener(move |s, _, _, cx| {
                            let u = &mut s.editor.variants.usage;
                            u.page = if dir {
                                (u.page + 1).min(pages - 1)
                            } else {
                                u.page.saturating_sub(1)
                            };
                            u.expanded = None;
                            cx.notify()
                        }),
                    ))
                }
            }
            panel = panel.child(pager);
        }
        Some(
            panel.child(
                label(if report.unity.is_some() {
                    "Saved imports · Runtime loads may differ"
                } else {
                    "Candidates only · Binary references may be missing"
                })
                .text_xs(),
            ),
        )
    }
}

#[cfg(debug_assertions)]
impl Usage {
    pub(super) fn sample(&self) -> Value {
        json!({"busy":self.token.is_some(),"page":self.page,"failed":self.failed,
            "files":self.result.as_ref().map(|r|&r.matches.files),"unity":self.result.as_ref().is_some_and(|r|r.unity.is_some())})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_list_cannot_be_misrepresented_as_complete() {
        let mut r = json!({"files":["Assets/Pier.prefab","Assets/Dock.unity"],"checked":3,"count":2,"skipped":1,"limited":false});
        let m = rows(&r, "Assets/Lamp.glb", 4).unwrap();
        assert_eq!(m.skipped, 1);
        for path in [
            "Assets/../bad",
            "/outside",
            "Assets/Lamp.glb",
            "Assets/Dock.unity",
            "Assets/linked\\bad",
        ] {
            r["files"][0] = json!(path);
            assert!(rows(&r, "Assets/Lamp.glb", 4).is_err());
        }
        r["files"] = json!([]);
        assert!(rows(&r, "Assets/Lamp.glb", 4).is_err());
    }
}
