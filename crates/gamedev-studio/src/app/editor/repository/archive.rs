//! A read-only layer over the current Workspace view. The comparison, selected
//! Git row and Project handoff stay in place underneath it.
use super::*;
use gpui::ObjectFit;
use studio_core::gitops::inspection::{
    recovery::{
        history::{self, Catalog, Inspected, Issue},
        resolve::InterruptionProof,
        Receipt,
    },
    StagePreview,
};

const WARN: u32 = 0xffbe75;
const GOOD: u32 = 0x73d9ae;
const FILES: [&str; 6] = ["copy-0", "copy-1", "copy-2", "copy-3", "copy-4", "copy-5"];

pub(super) struct History {
    pub(super) root: PathBuf,
    ticket: Arc<()>,
    page: Option<Result<Page, Issue>>,
    version: usize,
}

struct Page {
    catalog: Arc<Catalog>,
    at: usize,
    copies: Result<Vec<Version>, Issue>,
    when: Instant,
    prior_missing: bool,
    selected_result: Option<usize>,
}

struct Version {
    data: Inspected,
    image: Option<Arc<RenderImage>>,
}

impl Version {
    fn new(mut data: Inspected) -> Self {
        let image = if let Ok(StagePreview::Image { thumbnail, .. }) = &mut data.preview {
            let mut rgba = std::mem::take(thumbnail);
            for p in rgba.pixels_mut() {
                p.0.swap(0, 2);
            }
            Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
        } else {
            None
        };
        Self { data, image }
    }
    fn card(&self) -> Div {
        let id = &self.data.identity;
        if id.role == "merged" {
            if let Err(err) = &self.data.preview {
                return col()
                    .child(warn(format!("Merged text unavailable · {err}")))
                    .child(label("The original versions are checked separately."));
            }
        }
        let mut card = col()
            .gap_1()
            .p_2()
            .bg(rgb(0x181f29))
            .rounded_sm()
            .child(div().min_w_0().truncate().child(id.path.clone()))
            .child(label(format!(
                "{}   ·   {} B   ·   Git mode {:o}",
                id.role, id.bytes, id.mode
            )))
            .child(hash("Git blob", &id.blob))
            .child(hash("SHA-256", &id.sha256));
        if id.role == "merged" {
            card = card.child(label(
                "Reviewed result from the saved index. Current staging may differ.",
            ));
        }
        match &self.data.preview {
            Err(issue) => card.child(warn(format!("{issue} · Preview withheld"))),
            Ok(StagePreview::Image { width, height, .. }) => {
                if let Some(image) = &self.image {
                    card = card.child(
                        img(image.clone())
                            .h(px(99.))
                            .w_full()
                            .object_fit(ObjectFit::Contain),
                    );
                }
                card.child(label(format!("{width} × {height}")))
            }
            Ok(StagePreview::Text { lines, clipped, .. }) => {
                for line in lines.iter().take(5) {
                    card = card.child(div().truncate().child(line.clone()));
                }
                if *clipped || lines.len() > 5 {
                    card = card.child(label("Text excerpt"));
                }
                card
            }
            Ok(StagePreview::Lfs { sha256, bytes }) => card
                .child(label(format!("LFS pointer · {bytes} B referenced")))
                .child(hash("Object", sha256)),
            Ok(StagePreview::Oversize { .. }) => {
                card.child(label("Verified · Over 4 MiB preview limit"))
            }
            Ok(StagePreview::Binary { .. }) => card.child(label("Binary file")),
            Ok(StagePreview::Absent) => card.child(warn("No saved version")),
        }
    }
}

fn hash(name: &'static str, digest: &str) -> impl IntoElement {
    div()
        .id(name)
        .text_color(rgb(0x9bc1ff))
        .tooltip(crate::app::perf::tip(digest.to_owned()))
        .child(format!("{name}   {}…", digest.get(..16).unwrap_or(digest)))
}
fn warn(text: impl Into<SharedString>) -> Div {
    label(text).text_color(rgb(WARN))
}

enum Requested {
    Saved(Arc<Receipt>),
    Interrupted(InterruptionProof),
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Close,
    Refresh,
    Inspect(isize),
    Select(usize),
}

fn control(
    id: &'static str,
    text: impl Into<SharedString>,
    action: Action,
    owner: Option<&Arc<()>>,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let owner = owner.cloned();
    let key_owner = owner.clone();
    let button = div()
        .id(id)
        .tab_index(0)
        .rounded_sm()
        .px_2()
        .py_1()
        .flex_none()
        .cursor_pointer()
        .text_color(rgb(0xb3cdff))
        .hover(|d| d.bg(rgb(0x354661)))
        .focus(|d| d.border_1().border_color(rgb(0x739fff)))
        .child(text.into())
        .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, w, cx| {
            if ev.keystroke.key == "enter" && ev.keystroke.modifiers == Default::default() {
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    w.focus(&app.pane_focus(w), cx);
                    app.open_backup(action, key_owner.as_ref(), None, cx);
                }
            }
        }))
        .on_click(cx.listener(move |app, _, w, cx| {
            w.focus(&app.pane_focus(w), cx);
            app.open_backup(action, owner.as_ref(), None, cx);
        }));
    compare::measure(id, button, cx)
}

pub(super) fn open(cx: &mut Context<StudioApp>) -> gpui::Stateful<Div> {
    control(
        "recovery-history",
        "Recovery copies",
        Action::Open,
        None,
        cx,
    )
}

impl History {
    fn copies(&self) -> &[Version] {
        self.page
            .as_ref()
            .and_then(|p| p.as_ref().ok())
            .and_then(|p| p.copies.as_deref().ok())
            .unwrap_or_default()
    }
    fn pair(&self) -> Option<[&Version; 2]> {
        let versions = self.copies();
        let selected = &versions.get(self.version)?.data.identity;
        if !matches!(selected.stage, 2 | 3) {
            return None;
        }
        let side = |stage: usize| {
            versions
                .iter()
                .find(|v| v.data.identity.path == selected.path && v.data.identity.stage == stage)
        };
        Some([side(2)?, side(3)?])
    }
    #[cfg(debug_assertions)]
    pub(super) fn selected_proof(&self) -> Option<(&str, &str, &str)> {
        let v = &self.copies().get(self.version)?.data;
        v.preview.as_ref().ok()?;
        Some((&v.identity.role, &v.identity.blob, &v.identity.sha256))
    }

    #[cfg(debug_assertions)]
    pub(super) fn verified_pair(&self) -> Option<[&str; 2]> {
        let pair = self.pair()?;
        pair.iter()
            .all(|v| v.data.preview.is_ok())
            .then(|| pair.map(|v| v.data.identity.sha256.as_str()))
    }
    pub(super) fn navigate(&mut self, cmd: Command) {
        let last = self.copies().len().saturating_sub(1);
        self.version = match cmd {
            Command::Row(true) | Command::Branch(false) => self.version.saturating_sub(1),
            Command::Row(false) | Command::Branch(true) => (self.version + 1).min(last),
            _ => self.version,
        };
    }
    #[cfg(debug_assertions)]
    pub(super) fn sample(&self) -> Option<[usize; 4]> {
        self.page.as_ref()?;
        let copies = self.copies();
        let missing = copies
            .iter()
            .filter(|v| matches!(v.data.preview, Err(Issue::Missing)))
            .count();
        let altered = copies
            .iter()
            .filter(|v| matches!(v.data.preview, Err(Issue::Mismatch)))
            .count();
        Some([copies.len(), self.version, missing, altered])
    }

    pub(super) fn panel(&self, cx: &mut Context<StudioApp>) -> Div {
        let button = |id, title: &str, action, cx: &mut Context<StudioApp>| {
            control(id, title.to_owned(), action, Some(&self.ticket), cx)
        };
        let mut panel = col()
            .gap_1()
            .p_2()
            .text_xs()
            .flex_none()
            .rounded_md()
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Recovery copies"),
                    )
                    .child(div().flex_1())
                    .child(button("recovery-back", "Back", Action::Close, cx)),
            );
        let Some(loaded) = &self.page else {
            return panel.child(label("Checking private copies…"));
        };
        let mut actions = row().flex_wrap().child(button(
            "recovery-refresh",
            "Refresh list",
            Action::Refresh,
            cx,
        ));
        let p = match loaded {
            Err(err) => return panel.child(actions).child(warn(err.to_string())),
            Ok(p) => p,
        };
        if p.at > 0 {
            actions = actions.child(button("recovery-newer", "Newer", Action::Inspect(-1), cx));
        }
        if p.at + 1 < p.catalog.entries.len() {
            actions = actions.child(button("recovery-older", "Older", Action::Inspect(1), cx));
        }
        let Some(entry) = p.catalog.entries.get(p.at) else {
            return panel
                .child(actions)
                .child(label("No private copies found."))
                .child(label(
                    "Choose a conflict and compare its Git versions to save a copy.",
                ));
        };
        let date = entry
            .modified
            .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|v| jiff::Timestamp::from_second(v.as_secs() as i64).ok())
            .map(|t| {
                t.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%b %d, %Y %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "Date unavailable".into());
        panel = panel.child(actions).child(label(format!(
            "{} of {}   ·   Folder modified {date}",
            p.at + 1,
            p.catalog.entries.len()
        )));
        if p.prior_missing {
            panel = panel.child(warn(
                "The previous receipt disappeared or changed. Showing the newest copy.",
            ));
        }
        if p.catalog.limited {
            panel = panel.child(warn("Showing a limited set of recent copies."));
        }
        let summary = match &entry.summary {
            Ok(v) => v,
            Err(err) => return panel.child(warn(format!("Receipt unavailable · {err}"))),
        };
        panel = panel
            .child(div().min_w_0().truncate().child(summary.selected.clone()))
            .child(
                label(format!(
                    "{}   ·   {}   ·   {} B original files",
                    summary.branch.as_deref().unwrap_or("Detached"),
                    short(&summary.head),
                    summary.bytes
                ))
                .truncate(),
            )
            .child(hash("Manifest", &summary.digest))
            .child(row().child(button(
                "recovery-recheck",
                "Check files again",
                Action::Inspect(0),
                cx,
            )));
        let versions = match &p.copies {
            Err(issue) => return panel.child(warn(issue.to_string())),
            Ok(v) => v,
        };
        let ok = versions.iter().filter(|v| v.data.preview.is_ok()).count();
        panel = panel.child(
            label(format!(
                "{ok} of {} match the local receipt   ·   {}s ago",
                versions.len(),
                p.when.elapsed().as_secs()
            ))
            .text_color(rgb(if ok == versions.len() { GOOD } else { WARN })),
        );
        if ok != versions.len() {
            let missing = versions
                .iter()
                .filter(|v| matches!(v.data.preview, Err(Issue::Missing)))
                .count();
            let changed = versions
                .iter()
                .filter(|v| matches!(v.data.preview, Err(Issue::Mismatch)))
                .count();
            let other = versions.len() - ok - missing - changed;
            panel = panel.child(warn(format!(
                "{missing} missing   ·   {changed} changed   ·   {other} unreadable"
            )));
        }
        let mut choices = row().flex_wrap();
        for (i, v) in versions.iter().enumerate() {
            let id = &v.data.identity;
            let group = if id.role == "merged" {
                "Result"
            } else if id.path.ends_with(".meta") {
                "Meta"
            } else {
                "Asset"
            };
            let title = format!(
                "{group} · {}{}",
                id.role,
                if v.data.preview.is_err() { " !" } else { "" }
            );
            choices = choices.child(
                control(FILES[i], title, Action::Select(i), Some(&self.ticket), cx)
                    .when(i == self.version, |b| b.bg(rgb(SELECTED)))
                    .when(v.data.preview.is_err(), |b| b.text_color(rgb(WARN))),
            );
        }
        panel = panel.child(choices);
        if let Some([ours, theirs]) = self.pair() {
            // Keep the cards scoped independently so identical hash controls
            // and image previews do not share a GPUI element identity.
            let selected = versions[self.version].data.identity.stage;
            let side = |id: &'static str, title: &'static str, copy: &Version| {
                div()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if selected == copy.data.identity.stage {
                        0x648ae4
                    } else {
                        0x303b49
                    }))
                    .child(div().p_1().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(copy.card())
            };
            panel = panel.child(
                row()
                    .items_start()
                    .child(side("preserved-ours", "Ours", ours))
                    .child(side("preserved-theirs", "Theirs", theirs)),
            );
        } else if let Some(copy) = versions.get(self.version) {
            panel = panel.child(copy.card());
        }
        panel.child(label("↑ ↓  Versions   ·   Esc  Back   ·   Read only"))
    }
}

impl StudioApp {
    pub(super) fn interruption_card(
        &self,
        proof: &InterruptionProof,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = self.editor.keys.clone();
        let observed = self.editor.repo_checked;
        let owner = self.backend.studio().as_ref().map(Arc::downgrade);
        let shown = proof.clone();
        let inspect =
            move |app: &mut StudioApp, window: &mut Window, cx: &mut Context<StudioApp>| {
                let e = &app.editor;
                let Some(link) = &e.link else { return };
                let published = app.backend.studio();
                let active = app.backend.engines.active();
                if !window.is_window_active()
                    || Some(window.window_handle()) != e.windows.main
                    || !app.editor_unobstructed()
                    || !Arc::ptr_eq(&session, &e.keys)
                    || observed.is_none()
                    || e.repo_pending
                    || e.repo_checked != observed
                    || !scene_dispatch::same_project(
                        &link.root,
                        e.lab.as_deref(),
                        owner.as_ref(),
                        published.as_ref().map(|s| (s.paths.root.as_path(), s)),
                    )
                    || (e.lab.is_none()
                        && !published
                            .as_ref()
                            .zip(active.as_ref())
                            .is_some_and(|(a, b)| Arc::ptr_eq(a, b)))
                    || e.repo
                        .as_ref()
                        .and_then(|r| r.details.as_ref())
                        .and_then(|d| d.interruption_proof.as_ref())
                        != Some(&shown)
                {
                    return;
                }
                window.focus(&app.pane_focus(window), cx);
                app.open_backup(
                    Action::Open,
                    None,
                    Some(Requested::Interrupted(shown.clone())),
                    cx,
                );
            };
        let key = inspect.clone();
        let button = div()
            .id("inspect-interrupted-copy")
            .tab_index(0)
            .text_color(rgb(0xb3cdff))
            .cursor_pointer()
            .px_1()
            .rounded_sm()
            .hover(|d| d.bg(rgb(0x354661)))
            .focus(|d| d.border_1().border_color(rgb(0x739fff)))
            .child("Inspect reviewed copy")
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "enter" && event.keystroke.modifiers == Default::default()
                {
                    cx.stop_propagation();
                    if !event.is_held && !event.prefer_character_input {
                        key(s, w, cx);
                    }
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| inspect(s, w, cx)));
        let lock = if proof.candidate_lock {
            "Candidate lock present"
        } else {
            "No index lock observed"
        };
        let evidence = format!(
            "File   {}\nHEAD   {}\nReviewed Git blob   {}\nWorking SHA-256   {}\nOriginal index SHA-256   {}\nReviewed index SHA-256   {}\nBackup SHA-256   {}\n{}",
            proof.path, proof.head, proof.blob, proof.working_sha256, proof.original_index,
            proof.reviewed_index, proof.manifest, lock);
        col()
            .flex_none()
            .gap_1()
            .child(warn(proof.state.message()))
            .child(
                row()
                    .flex_wrap()
                    .child(
                        div()
                            .id("interrupted-evidence")
                            .truncate()
                            .tooltip(crate::app::perf::tip(evidence))
                            .child(format!(
                                "{}   ·   Blob {}   ·   {}",
                                proof.path,
                                short(&proof.blob),
                                lock
                            )),
                    )
                    .child(compare::measure("inspect-interrupted-copy", button, cx)),
            )
            .child(label("Read only. No commit, lock cleanup or retry."))
    }

    pub(super) fn inspect_saved_backup(&mut self, receipt: Arc<Receipt>, cx: &mut Context<Self>) {
        self.open_backup(Action::Open, None, Some(Requested::Saved(receipt)), cx);
    }

    fn open_backup(
        &mut self,
        action: Action,
        owner: Option<&Arc<()>>,
        requested: Option<Requested>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        let e = &mut self.editor;
        let b = &mut e.repo_browser;
        if self.tab != Tab::Workspace
            || !self.workspace_ui.browsing_repository()
            || self.palette_open
            || e.drag.is_some()
            || e.capture
            || e.link.as_ref().is_none_or(|l| l.root != root)
            || !matches!(b.save, save_point::Save::Idle)
        {
            return;
        }
        let mut source = None;
        let mut prior = None;
        let mut version = 0;
        if matches!(action, Action::Open) {
            if !b.ready_for_pointer() || b.compare.loading_copy() {
                return;
            }
        } else {
            let Some(live) = b
                .archive
                .as_mut()
                .filter(|a| a.root == root && owner.is_some_and(|o| Arc::ptr_eq(o, &a.ticket)))
            else {
                return;
            };
            match action {
                Action::Close => {
                    b.archive = None;
                    cx.notify();
                    return;
                }
                Action::Select(n) => {
                    if n < live.copies().len() {
                        live.version = n;
                        cx.notify();
                    }
                    return;
                }
                Action::Inspect(delta) => {
                    let Some(Ok(p)) = &live.page else {
                        return;
                    };
                    let Some(at) =
                        p.at.checked_add_signed(delta)
                            .filter(|at| *at < p.catalog.entries.len())
                    else {
                        return;
                    };
                    if delta == 0 {
                        version = live.version;
                    }
                    source = Some((p.catalog.clone(), at));
                }
                Action::Refresh => {
                    if let Some(Ok(page)) = &live.page {
                        prior = page.catalog.entries.get(page.at).cloned();
                        version = live.version;
                    }
                }
                Action::Open => return,
            }
        }
        let ticket = Arc::new(());
        let focus_saved = requested.is_some();
        b.archive = Some(History {
            root: root.clone(),
            ticket: ticket.clone(),
            page: None,
            version,
        });
        e.dock.scene_focus = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let dir = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (catalog, at, prior_missing) = match source {
                        Some((catalog, at)) => (catalog, at, false),
                        None => {
                            let catalog = Arc::new(history::scan(&dir)?);
                            let position = if let Some(target) = &requested {
                                Some(match target {
                                    Requested::Saved(receipt) => {
                                        catalog.position_for_receipt(receipt)?
                                    }
                                    Requested::Interrupted(proof) => {
                                        catalog.position_for_interruption(&dir, proof)?
                                    }
                                })
                            } else {
                                prior.as_ref().and_then(|shown| {
                                    catalog.entries.iter().position(|e| e.same_copy(shown))
                                })
                            };
                            (
                                catalog,
                                position.unwrap_or(0),
                                prior.is_some() && position.is_none(),
                            )
                        }
                    };
                    let copies: Result<Vec<Version>, Issue> = catalog.entries.get(at).map_or_else(
                        || Ok(Vec::new()),
                        |entry| {
                            entry
                                .inspect(&dir)
                                .map(|rows| rows.into_iter().map(Version::new).collect())
                        },
                    );
                    let selected_result = if let Some(Requested::Interrupted(proof)) = &requested {
                        if catalog.position_for_interruption(&dir, proof)? != at {
                            return Err(Issue::Replaced);
                        }
                        let versions = copies.as_ref().map_err(|issue| *issue)?;
                        let mut selected = versions.iter().enumerate().filter(|(_, version)| {
                            let file = &version.data.identity;
                            file.path == proof.path
                                && file.stage != 1
                                && file.blob == proof.blob
                                && file.sha256 == proof.working_sha256
                                && version.data.preview.is_ok()
                        });
                        let (i, _) = selected.next().ok_or(Issue::Replaced)?;
                        if selected.next().is_some() {
                            return Err(Issue::Mismatch);
                        }
                        Some(i)
                    } else {
                        None
                    };
                    Ok::<_, Issue>(Page {
                        selected_result,
                        catalog,
                        at,
                        copies,
                        when: Instant::now(),
                        prior_missing,
                    })
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.output_root().as_ref() != Some(&root) {
                    return;
                }
                let Some(live) = s
                    .editor
                    .repo_browser
                    .archive
                    .as_mut()
                    .filter(|a| Arc::ptr_eq(&a.ticket, &ticket))
                else {
                    return;
                };
                if focus_saved {
                    live.version = result
                        .as_ref()
                        .ok()
                        .and_then(|page| {
                            if let Some(i) = page.selected_result {
                                return Some(i);
                            }
                            let file = &page
                                .catalog
                                .entries
                                .get(page.at)?
                                .summary
                                .as_ref()
                                .ok()?
                                .selected;
                            let versions = page.copies.as_ref().ok()?;
                            versions
                                .iter()
                                .position(|v| {
                                    &v.data.identity.path == file && v.data.identity.stage == 2
                                })
                                .or_else(|| {
                                    versions.iter().position(|v| &v.data.identity.path == file)
                                })
                        })
                        .unwrap_or(0);
                } else if result.as_ref().is_ok_and(|p| p.prior_missing) {
                    live.version = 0;
                }
                live.page = Some(result);
                cx.notify();
            });
        })
        .detach();
    }
}
