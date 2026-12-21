//! Local Workspace browser. All labels are inert. No action here accepts a
//! shortened hash or a displayed filename as a target for a Git operation.
mod archive;
mod compare;
mod lfs;
mod facts;
mod origin;
#[cfg(debug_assertions)]
mod manual_check;
mod save_point;
use super::shell::{col, label, row};
use super::*;
use gpui::{Div, FontWeight};
use studio_core::gitops::inspection::{CacheCheck, Details, Pointer, RepositoryStatus};

const PAGE: usize = 5;
const VIEWS: [&str; 5] = ["History", "Changes", "Conflicts", "LFS", "Transfer"];
const SELECTED: u32 = 0x24478a;

#[derive(Default)]
pub(super) struct Browser {
    pub(super) view: usize,
    pub(super) index: usize,
    compare: compare::Compare,
    archive: Option<archive::History>,
    // Preserve the receipt across conflict-list refreshes and navigation.
    staging: Option<Arc<()>>,
    staged: Option<studio_core::gitops::inspection::recovery::resolve::Staged>,
    download: lfs::Download,
    transfers: lfs::Transfers,
    origin: origin::Preview,
    save: save_point::Save,
    save_scope: Option<Arc<save_point::Scope>>,
    checking: Option<Arc<()>>,
    checked: Option<(Pointer, CacheCheck, Instant)>,
    // A Project handoff is tied to content, never to a list offset.
    from_project: Option<Pointer>,
    lost_pointer: bool,
}

fn count(d: &Details, view: usize) -> usize {
    match view {
        0 => d.history.as_ref().map_or(0, Vec::len),
        1 => d.changes.as_ref().map_or(0, |(_, v)| v.len()),
        2 => d.conflicts.as_ref().map_or(0, Vec::len),
        4 => d.transfer.as_ref().map_or(0, |v| v.files.len()),
        _ => d.pointers.len(),
    }
}

impl Browser {
    pub(super) fn invalidate(&mut self) {
        self.index = 0;
        self.origin = Default::default();
        self.compare = Default::default();
        self.download = Default::default();
        self.checked = None;
        self.checking = None;
    }

    fn transfer_busy(&self) -> bool {
        self.download.busy() || self.transfers.pending()
    }

    pub(super) fn ready_for_pointer(&self) -> bool {
        self.archive.is_none()
            && self.checking.is_none()
            && !self.transfer_busy()
            && self.staging.is_none()
            && !self.compare.recovery_busy()
    }
    pub(super) fn begin_pointer_handoff(&mut self) -> bool {
        if !self.ready_for_pointer() {
            return false;
        }
        // Returning to Workspace after a declined handoff must not expose a
        // confirmation for the previously reviewed file.
        self.checked = None;
        self.download = Default::default();
        true
    }

    pub(super) fn point_to(&mut self, target: Pointer, index: usize) {
        self.invalidate();
        self.view = 3;
        self.index = index;
        self.from_project = Some(target);
        self.lost_pointer = false;
    }
    pub(super) fn refresh(&mut self, status: Option<&RepositoryStatus>) {
        self.invalidate();
        // A Scene-only refresh omits the pointer list. Defer selection until
        // Workspace has a fresh full inspection, keeping every action disarmed.
        if status.is_some_and(|repo| repo.details.is_none()) {
            return;
        }
        if let Some(target) = &self.from_project {
            if let Some(index) = status.and_then(|r| pointer_index(r, target)) {
                self.index = index;
            } else {
                self.lost_pointer = true;
                self.from_project = None;
            }
        }
    }

    fn receipt(&self, target: &Pointer) -> String {
        if self.checking.is_some() {
            return "Checking local object…".to_owned();
        }
        let Some((_, result, when)) = self.checked.as_ref().filter(|(p, _, _)| p == target) else {
            return "Local cache unchecked".to_owned();
        };
        let label = match result {
            CacheCheck::Matched => "Local size and SHA-256 matched",
            CacheCheck::Missing => "Absent from standard cache",
            CacheCheck::Stale => "Pointer changed · refresh Workspace",
            CacheCheck::Different => "Size or SHA-256 mismatch",
            CacheCheck::Unsupported => "Custom or linked cache unchecked",
            CacheCheck::Oversize => "Over 256 MiB · unchecked",
            CacheCheck::Unreadable => "Could not read cache",
        };
        format!("{label}  ·  {}s ago", when.elapsed().as_secs())
    }

    fn select(&mut self, view: usize, index: usize) {
        if self.archive.is_some() || self.staging.is_some() || self.compare.recovery_busy() {
            return;
        }
        self.from_project = None;
        self.lost_pointer = false;
        if self.view != view {
            self.origin = Default::default();
        }
        if (view, index) != (self.view, self.index) {
            self.compare = Default::default();
            self.download = Default::default();
        }
        self.view = view;
        self.index = index;
    }
    fn navigate(&mut self, cmd: Command, data: &Details) {
        match cmd {
            Command::Branch(forward) => {
                let delta = if forward { 1 } else { VIEWS.len() - 1 };
                self.select((self.view + delta) % VIEWS.len(), 0);
            }
            Command::Row(up) => {
                let last = count(data, self.view).saturating_sub(1);
                let index = if up {
                    self.index.saturating_sub(1)
                } else {
                    self.index.saturating_add(1)
                }
                .min(last);
                self.select(self.view, index);
            }
            _ => {}
        }
    }
}

impl Editor {
    pub(super) fn repository_command(&mut self, cmd: Command) {
        if let Some(history) = &mut self.repo_browser.archive {
            history.navigate(cmd);
            return;
        }
        if self.repo_browser.save.navigate(cmd) {
            return;
        }
        if let Some(data) = self.repo.as_ref().and_then(|r| r.details.as_ref()) {
            self.repo_browser.navigate(cmd, data);
        }
    }
}

pub(super) fn pointer_index(repo: &RepositoryStatus, target: &Pointer) -> Option<usize> {
    let mut entries = repo
        .details
        .as_ref()?
        .pointers
        .iter()
        .enumerate()
        .filter(|(_, p)| p.path == target.path);
    let (index, pointer) = entries.next()?;
    (pointer == target && entries.next().is_none()).then_some(index)
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn summary(repo: &RepositoryStatus, d: &Details, view: usize) -> String {
    match view {
        0 => match &d.history {
            Some(v) => format!("First-parent history  ·  {} recent commits", v.len()),
            None if repo.head.is_none() => "No commit resolved".into(),
            None => "Local history unavailable".into(),
        },
        1 => match &d.changes {
            Some((0, _)) => "No visible changes  ·  Submodules excluded".into(),
            Some((n, v)) => format!("{} of {n} paths  ·  Untracked folders grouped", v.len()),
            None => "Working tree status unavailable".into(),
        },
        2 => repo
            .conflicts
            .map_or("Conflict status unavailable".into(), |n| {
                format!("{} of {n} unresolved index entries", count(d, view))
            }),
        4 => match (&d.transfer, repo.upstream) {
            (Some(t), _) => format!(
                "{} incoming   ·   {} outgoing   ·   {} shown",
                t.incoming,
                t.outgoing,
                t.files.len()
            ),
            (None, Some((0, 0))) => "Same commit as cached upstream".into(),
            (None, None) => "No cached upstream available for this branch".into(),
            _ => "Cannot establish a shared base for these revisions".into(),
        },
        _ => facts::pointer_rows(repo, d.pointers.len()),
    }
}

fn item(d: &Details, view: usize, index: usize) -> Option<(&str, String)> {
    Some(match view {
        0 => {
            let commit = d.history.as_ref()?.get(index)?;
            (commit.summary.as_str(), short(&commit.id).to_owned())
        }
        1 => {
            let change = d.changes.as_ref()?.1.get(index)?;
            (
                change.path.as_str(),
                format!("{}  /  {}", change.staged, change.working),
            )
        }
        2 => {
            let conflict = d.conflicts.as_ref()?.get(index)?;
            let name = conflict
                .local
                .as_ref()
                .or(conflict.incoming.as_ref())
                .or(conflict.base.as_ref())?;
            let kind = if conflict.local.is_none() {
                "No local"
            } else if conflict.incoming.is_none() {
                "No incoming"
            } else if conflict.base.is_none() {
                "Both added"
            } else {
                "Compare"
            };
            (name.path.as_str(), kind.to_owned())
        }
        4 => {
            let v = d.transfer.as_ref()?.files.get(index)?;
            let direction = if v.incoming { "Incoming" } else { "Outgoing" };
            (v.path.as_str(), format!("{direction}   ·   {}", v.change))
        }
        _ => {
            let pointer = d.pointers.get(index)?;
            (pointer.path.as_str(), format!("{} B", pointer.bytes))
        }
    })
}

fn details(d: &Details, view: usize, index: usize) -> Option<Div> {
    let mut panel = col()
        .flex_none()
        .gap_1()
        .p_2()
        .rounded_sm()
        .bg(rgb(0x181b20));
    let (title, _) = item(d, view, index)?;
    panel = panel.child(
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.to_owned()),
    );
    Some(match view {
        0 => {
            let v = d.history.as_ref()?.get(index)?;
            let parents = v
                .parents
                .iter()
                .map(|s| short(s))
                .collect::<Vec<_>>()
                .join("  ·  ");
            panel
                .child(label(v.id.clone()))
                .child(label(if v.parent_count == 0 {
                    "Root commit".to_string()
                } else {
                    format!("Parents ({})  ·  {parents}", v.parent_count)
                }))
        }
        1 => {
            let v = d.changes.as_ref()?.1.get(index)?;
            panel.child(label(format!(
                "Staged  ·  {}     Working tree  ·  {}",
                v.staged, v.working
            )))
        }
        2 => {
            let v = d.conflicts.as_ref()?.get(index)?;
            for (caption, stage) in [
                ("Base", &v.base),
                ("Local", &v.local),
                ("Incoming", &v.incoming),
            ] {
                let line = match stage {
                    Some(s) if s.path != title => {
                        format!("{caption}   {}   {}", short(&s.id), s.path)
                    }
                    Some(s) => format!("{caption}   {}", short(&s.id)),
                    None => format!("{caption}   Absent"),
                };
                panel = panel.child(label(line));
            }
            panel.child(label("Index versions only  ·  No resolution applied"))
        }
        4 => {
            let v = d.transfer.as_ref()?.files.get(index)?;
            let before = v.before.as_deref().map_or("Absent", short);
            let after = v.after.as_deref().map_or("Absent", short);
            let side = if v.incoming {
                "Upstream"
            } else {
                "Local commit"
            };
            panel.child(label(format!(
                "Base   {before}      →      {side}   {after}"
            )))
        }
        _ => {
            let v = d.pointers.get(index)?;
            panel
                .child(label(format!("SHA-256  ·  {} bytes declared", v.bytes)))
                .child(label(v.sha256[..32].to_owned()))
                .child(label(v.sha256[32..].to_owned()))
                .child(label("Remote availability unchecked"))
        }
    })
}

fn choice(
    cx: &mut Context<StudioApp>,
    kind: &'static str,
    view: usize,
    index: usize,
    title: impl Into<SharedString>,
    extra: Option<String>,
    active: bool,
) -> impl IntoElement {
    row()
        .id((kind, view * 1000 + index))
        .px_2()
        .h(px(24.))
        .flex_none()
        .rounded_sm()
        .cursor_pointer()
        .when(active, |d| d.bg(rgb(SELECTED)))
        .hover(|d| d.bg(rgb(0x384865)))
        .child(div().min_w_0().truncate().child(title.into()))
        .when_some(extra, |d, text| {
            d.w_full()
                .child(div().flex_1())
                .child(div().flex_none().text_color(rgb(0xbbc9df)).child(text))
        })
        .on_click(cx.listener(move |s, _, w, cx| {
            if s.editor.drag.is_some() {
                return;
            }
            w.focus(&s.pane_focus(w), cx);
            s.editor.release();
            s.editor.dock.scene_focus = false;
            s.editor.repo_browser.select(view, index);
            cx.notify();
        }))
}

impl StudioApp {
    pub(super) fn verify_local_lfs(&mut self, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let browser = &mut e.repo_browser;
        if browser.archive.is_some()
            || browser.view != 3
            || browser.lost_pointer
            || browser.checking.is_some()
            || browser.transfer_busy()
            || e.repo_pending
            || e.repo_checked.is_none()
        {
            return;
        }
        let Some(target) = e
            .repo
            .as_ref()
            .and_then(|r| r.details.as_ref())
            .and_then(|d| d.pointers.get(browser.index))
            .cloned()
        else {
            return;
        };
        let Some(root) = e.link.as_ref().map(|link| link.root.clone()) else {
            return;
        };
        let ticket = Arc::new(());
        browser.checking = Some(ticket.clone());
        browser.checked = None;
        browser.download = Default::default();
        let trace = e.lab.is_some();
        cx.spawn(async move |this, cx| {
            let (target, result) = cx
                .background_executor()
                .spawn(async move {
                    let result =
                        studio_core::gitops::inspection::check_cached_pointer(&root, &target);
                    (target, result)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let browser = &mut s.editor.repo_browser;
                if !browser
                    .checking
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(t, &ticket))
                {
                    return;
                }
                browser.checking = None;
                if trace {
                    println!("MAGS_LOCAL_LFS {result:?}");
                }
                browser.checked = Some((target, result, Instant::now()));
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn repository_panel(&self, cx: &mut Context<Self>) -> Div {
        if let Some(preview) = self.save_panel(cx) {
            return preview;
        }
        let e = &self.editor;
        if let Some(history) = &e.repo_browser.archive {
            if self.output_root().as_ref() == Some(&history.root) {
                return history.panel(cx);
            }
        }
        let refresh = div()
            .id("refresh-git")
            .cursor_pointer()
            .text_color(rgb(ACCENT))
            .child(if e.repo_pending { "Checking…" } else { "Check again" })
            .on_click(cx.listener(|s, _, _, cx| {
                if !s.editor.repo_pending {
                    // Local refresh never reads an origin implicitly. Even an
                    // equal status must retire the previous sample and action.
                    s.editor.repo_browser.origin = Default::default();
                    s.editor.repo_checked = None;
                    cx.notify();
                }
            }));
        #[cfg(debug_assertions)]
        let refresh = e.repo_browser.origin.measure_refresh(refresh);
        let mut panel = col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_md()
            .text_xs()
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Local repository"),
                    )
                    .child(div().flex_1())
                    .when(e.repo.is_some(), |d| d.child(self.review_save_button(cx)))
                    .child(refresh),
            );
        let root = e
            .lab
            .clone()
            .or_else(|| self.backend.studio().map(|s| s.paths.root.clone()));
        if e.repo_checked.is_none() || e.link.as_ref().map(|v| &v.root) != root.as_ref() {
            return panel.child(label("Checking the active folder…"));
        }
        let Some(repo) = &e.repo else {
            if e.repo_resample {
                return panel.child(label(
                    "The checkout changed during inspection. Check again before reviewing files or transfers.",
                ).text_color(rgb(WARN)));
            }
            return panel.child(label(
                "No readable Git repository at this project root. LFS status unavailable.",
            ));
        };
        let head = repo.head.as_deref().map_or("No commit", short);
        panel = panel
            .child(
                row()
                    .child(div().min_w_0().truncate().child(e.branch.clone()))
                    .child(div().flex_1())
                    .child(label(head.to_owned())),
            )
            .child(label(match repo.upstream {
                Some((a, b)) => format!("Cached upstream  ·  {a} ahead  ·  {b} behind"),
                None => "Cached upstream unavailable".into(),
            }));
        let Some(data) = &repo.details else {
            return panel.child(label("Loading local history…"));
        };
        if let Some(proof) = &data.interruption_proof {
            panel = panel.child(self.interruption_card(proof, cx));
        } else if let Some(interrupted) = &data.interrupted {
            let warning = label(format!(
                "{} Inspect .git/mags-resolve.pending and index.lock in Git. No retry was made.",
                interrupted.message()
            ))
            .id("interruption-unavailable")
            .text_color(rgb(0xffbe75));
            panel = panel.child(compare::measure("interruption-unavailable", warning, cx));
        }
        if let Some(saved) = &e.repo_browser.staged {
            let proof = format!(
                "Git blob   {}\nIndex SHA-256   {}\nRecovery SHA-256   {}",
                saved.blob, saved.index, saved.receipt
            );
            panel = panel.child(
                row()
                    .flex_wrap()
                    .child(
                        div()
                            .id("resolution-receipt")
                            .tooltip(crate::app::perf::tip(proof))
                            .text_color(rgb(0x73d9ae))
                            .child(format!(
                                "Last staged   {}   ·   {}   ·   Recovery saved   ·   No commit",
                                saved.path,
                                short(&saved.blob)
                            )),
                    )
                    .child(
                        div()
                            .id("close-resolution-receipt")
                            .text_color(rgb(ACCENT))
                            .cursor_pointer()
                            .child("Dismiss")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.editor.repo_browser.staged = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        let view = e.repo_browser.view;
        let lost = view == 3 && e.repo_browser.lost_pointer;
        let n = count(data, view);
        let index = e.repo_browser.index.min(n.saturating_sub(1));
        let first = index / PAGE * PAGE;
        let mut tabs = row().flex_wrap();
        for (i, name) in VIEWS.iter().enumerate() {
            tabs = tabs.child(choice(cx, "repo-view", i, 0, *name, None, i == view));
        }
        tabs = tabs.child(archive::open(cx));
        panel = panel.child(tabs).child(label(summary(repo, data, view)));
        if lost {
            panel = panel.child(label("Project pointer changed or disappeared. Choose a row or reopen the asset in Project.").text_color(rgb(0xffbe75)));
        } else if view == 3 && e.repo_browser.from_project.is_some() {
            panel = panel.child(label("Selected from Project").text_color(rgb(0x9bc1ff)));
        }
        if view == 2 {
            if let Some(conflicts) = data.conflicts.as_deref() {
                if let Some(target) = conflicts.get(index) {
                    panel = panel.child(e.repo_browser.compare.panel(cx, target, conflicts));
                    if !e.repo_browser.compare.visible() {
                        panel = panel.children(details(data, view, index));
                    }
                }
            }
        }
        // Keep the exact path, digest, receipt and confirmation together.
        // A second page of results must not push consent below the viewport.
        if view == 3 && !lost {
            panel = panel.children(details(data, view, index));
            if let Some(pointer) = data.pointers.get(index) {
                let cmd = Command::VerifyLocalLfs;
                panel = panel.child(label(e.repo_browser.receipt(pointer)));
                panel = self.lfs_panel(panel, pointer, cx);
                if e.repo_browser.checking.is_none()
                    && !e.repo_pending
                    && !e.repo_browser.transfer_busy()
                {
                    panel = panel.child(
                        div()
                            .id("verify-cache")
                            .cursor_pointer()
                            .text_color(rgb(ACCENT))
                            .child(shortcuts::label(cmd))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                w.focus(&s.pane_focus(w), cx);
                                s.editor.dock.scene_focus = false;
                                s.editor_command(cmd, cx);
                            })),
                    );
                }
            }
        }
        if view == 4 {
            let push = self.push_target_line().unwrap_or_else(|| compare::Compare::push_scope_panel(repo, data, e));
            panel = panel.child(push).child(self.origin_panel(cx));
            if let Some(t) = &data.transfer {
                panel = panel.child(e.repo_browser.compare.transfer_panel(t, index, repo, e, cx));
            }
        }
        if view == 1 && n > 0 {
            panel = panel.child(
                row()
                    .child(label("Path"))
                    .child(div().flex_1())
                    .child(label("Staged / Working tree")),
            );
        }
        for i in first..(first + PAGE).min(n) {
            if let Some((title, extra)) = item(data, view, i) {
                panel = panel.child(choice(
                    cx,
                    "repo-row",
                    view,
                    i,
                    title.to_owned(),
                    Some(extra),
                    !lost && i == index,
                ));
            }
        }
        if n > PAGE {
            panel = panel.child(
                row()
                    .when(first != 0, |d| {
                        d.child(choice(
                            cx,
                            "repo-back",
                            view,
                            first - PAGE,
                            "Previous",
                            None,
                            false,
                        ))
                    })
                    .child(div().flex_1())
                    .child(label(format!(
                        "{}–{} of {n}",
                        first + 1,
                        (first + PAGE).min(n)
                    )))
                    .child(div().flex_1())
                    .when(first + PAGE < n, |d| {
                        d.child(choice(
                            cx,
                            "repo-next",
                            view,
                            first + PAGE,
                            "Next",
                            None,
                            false,
                        ))
                    }),
            );
        }
        if lost {
            return panel;
        }
        if !matches!(view, 2 | 3) {
            panel = panel.children(details(data, view, index));
        }
        if view != 2 && repo.conflicts.is_some_and(|n| n > 0) {
            panel = panel.child(choice(
                cx,
                "repo-alert",
                2,
                0,
                format!("Inspect {} unresolved conflicts", repo.conflicts.unwrap()),
                None,
                false,
            ));
        }
        panel.child(label("← → Views    ↑ ↓ Items    ·    Local status"))
    }
}

#[test]
fn project_pointer_tracks_exact_content_across_refresh_and_disarms_if_lost() {
    let target = Pointer {
        path: "Assets/Zeta/Lantern.glb".into(),
        sha256: "a".repeat(64),
        bytes: 19,
    };
    let other = Pointer {
        path: "Assets/Alpha/Lantern.glb".into(),
        ..target.clone()
    };
    let snapshot = |pointers| RepositoryStatus {
        details: Some(Details {
            pointers,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut ui = Browser::default();
    for pointers in [
        vec![],
        vec![other.clone()],
        vec![Pointer {
            sha256: "b".repeat(64),
            ..target.clone()
        }],
        vec![Pointer {
            bytes: 18,
            ..target.clone()
        }],
        vec![target.clone(), target.clone()],
    ] {
        assert!(pointer_index(&snapshot(pointers), &target).is_none());
    }
    let repo = snapshot(vec![other.clone(), target.clone()]);
    assert_eq!(pointer_index(&repo, &target), Some(1));
    ui.point_to(target.clone(), 1);
    ui.checked = Some((target.clone(), CacheCheck::Missing, Instant::now()));
    ui.download = lfs::Download::Saved;
    assert!(ui.begin_pointer_handoff());
    assert!(ui.checked.is_none() && matches!(ui.download, lfs::Download::Idle));
    ui.checked = Some((target.clone(), CacheCheck::Missing, Instant::now()));
    ui.refresh(Some(&RepositoryStatus::default()));
    assert_eq!(ui.from_project.as_ref(), Some(&target));
    assert!(ui.checked.is_none());
    ui.refresh(Some(&snapshot(vec![target.clone(), other.clone()])));
    assert_eq!((ui.view, ui.index), (3, 0));
    assert!(ui.checked.is_none() && !ui.lost_pointer);
    assert_eq!(ui.from_project.as_ref(), Some(&target));
    ui.refresh(Some(&snapshot(vec![other])));
    assert!(ui.lost_pointer && ui.from_project.is_none());
    ui.refresh(Some(&repo));
    assert!(ui.lost_pointer);
    ui.select(3, 1);
    assert!(!ui.lost_pointer && ui.checked.is_none());
}

#[test]
fn browse_stays_bounded_and_handles_a_refresh_to_no_rows() {
    use studio_core::gitops::inspection::Change;
    let mut ui = Browser::default();
    let mut data = Details {
        changes: Some((
            8,
            vec![
                Change {
                    path: "Prop.mesh".into(),
                    staged: "Added",
                    working: "Modified"
                };
                8
            ],
        )),
        ..Default::default()
    };
    ui.navigate(Command::Branch(true), &data);
    for _ in 0..20 {
        ui.navigate(Command::Row(false), &data);
    }
    assert_eq!((ui.view, ui.index), (1, 7));
    assert_eq!(
        item(&data, ui.view, ui.index).unwrap().1,
        "Added  /  Modified"
    );
    data.changes = None;
    ui.navigate(Command::Row(true), &data);
    assert_eq!(ui.index, 0);
    assert!(item(&data, ui.view, 0).is_none());
    ui.navigate(Command::Branch(false), &data);
    ui.navigate(Command::Branch(false), &data);
    assert_eq!(ui.view, 4);
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(super) fn check_repository(&mut self, cx: &mut Context<Self>) {
        use gpui::{AppContext, Keystroke};
        self._tasks.push(cx.spawn(async move |this,cx| {
            let compare=std::env::var("MAGS_TRANSFER_COMPARE").as_deref()==Ok("1");
            let risk=compare && std::env::var("MAGS_TRANSFER_RISK").as_deref()==Ok("1");
            let peer=std::env::var("MAGS_TRANSFER_RISK_PEER").ok();
            if peer.as_ref().is_some_and(|id|!risk || id.len()!=32 || !id.bytes().all(|b|b.is_ascii_hexdigit())) {
                cx.update(|cx|cx.quit());
                return;
            }
            let started=Instant::now();
            let window=loop {
                let handle=this.update(cx,|s,_|s.editor.windows.main).ok().flatten();
                if let Some(handle)=handle {break handle}
                if started.elapsed()>Duration::from_secs(4){cx.update(|cx|cx.quit());return}
                cx.background_executor().timer(Duration::from_millis(80)).await;
            };
            if std::env::var_os("MAGS_ORIGIN_PREVIEW").is_some() {
                if let Err(error)=origin::check::run(&this,cx,window).await {
                    eprintln!("MAGS_ORIGIN_FAILURE {error}");
                }
                cx.update(|cx|cx.quit());
                return;
            }
            let mut activations=0;
            let mut keys=vec!["ctrl-0","ctrl-alt-i","down","right","down","down","down","down","down","up",
                "right","ctrl-alt-i","down","ctrl-alt-i","right","ctrl-alt-l","right"];
            if risk {
                keys=vec!["ctrl-0","left","ctrl-alt-i","down","ctrl-alt-i","down","ctrl-alt-i",
                    "down","ctrl-alt-i","ctrl-1","ctrl-alt-i"];
            } else {
                if compare {
                    keys.extend(["ctrl-alt-i","down","ctrl-alt-i","down","ctrl-alt-i","down","ctrl-alt-i"]);
                } else {
                    keys.push("down");
                }
                keys.extend(["left","left","ctrl-1","ctrl-alt-i"]);
            }
            let mut owner=None;
            for (number,key) in keys.into_iter().enumerate() {
                cx.background_executor().timer(Duration::from_millis(260)).await;
                let mut delivered=false;
                let mut requested=false;
                let mut blocked="window unavailable";
                // Validate the same fixture and actual keyboard focus immediately
                // before each key. A transient loss can recur between steps.
                // Never dispatch again after a key was sent.
                for attempt in 0..if compare {60}else{1} {
                    let sent=cx.update_window(window,|_,w,cx| {
                        if compare {
                            let ready=this.update(cx,|s,_|{
                                let e=&s.editor;
                                let Some(root)=e.lab.as_ref() else {return "no fixture"};
                                if e.windows.main!=Some(window) || w.window_handle()!=window
                                    || s.backend.studio().is_some() || e.capture
                                    || std::env::var("MAGS_DISABLE_STREAM").as_deref()!=Ok("1")
                                    || !root.join(".mags-disposable").is_file()
                                    || !root.join(".git/mags-transfer-fixture").is_file()
                                    || (risk && !root.join(".git/mags-transfer-risk-fixture").is_file())
                                    || root.join("ProjectSettings").exists() {return "unsafe fixture"}
                                if !Arc::ptr_eq(owner.get_or_insert_with(||e.keys.clone()), &e.keys) {
                                    return "session changed"
                                }
                                if let Some(epoch)=peer.as_ref() {
                                    let marker=root.join(".git/mags-transfer-dirty-fixture");
                                    if !(e.connected && e.modern && !e.busy && e.picture.is_none()
                                        && e.version=="Workspace status fixture"
                                        && e.link.as_ref().is_some_and(|v|&v.root==root)
                                        && e.state["epoch"].as_str()==Some(epoch.as_str()) && e.state["playing"]==false
                                        && marker.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()==32)
                                        && std::fs::read(&marker).is_ok_and(|v|v==epoch.as_bytes())) {
                                        return "status peer not ready"
                                    }
                                    if key=="ctrl-alt-i" && s.tab==Tab::Workspace
                                        && (e.repo_browser.view!=4 || e.state["revision"].as_u64()!=Some(41+e.repo_browser.index as u64)) {
                                        return "wrong scene sample"
                                    }
                                } else if e.connected {return "unexpected live session"}
                                if !w.is_window_active() {return "inactive window"}
                                if !s.focus.is_focused(w) {return "pane unfocused"}
                                if !s.editor_unobstructed() || e.drag.is_some() || e.camera_drag.is_some() {
                                    return "blocked by another mode"
                                }
                                if s.tab==Tab::Workspace && (e.repo_pending || e.repo_checked.is_none()
                                    || e.repo.as_ref().is_none_or(|r|r.details.is_none())) {
                                    return "repository pending"
                                }
                                ""
                            }).unwrap_or("owner unavailable");
                            if !ready.is_empty() {
                                blocked=ready;
                                if ready=="inactive window" && attempt>=3 && !requested && activations<4 {
                                    requested=true;
                                    activations+=1;
                                    cx.activate(true);
                                    w.activate_window();
                                }
                                return false;
                            }
                        }
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                        true
                    });
                    match sent {
                        Ok(true)=>{delivered=true; break}
                        Err(_)=>break,
                        _=>cx.background_executor().timer(Duration::from_millis(75)).await,
                    }
                }
                if !delivered {
                    eprintln!("MAGS_TRANSFER_GUARD step={number} key={key} reason={blocked} activations={activations}");
                    break
                }
                for _ in 0..60 {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    if this.update(cx,|s,_|s.editor.repo.as_ref().is_some_and(|r| r.details.is_some())).unwrap_or(false) { break; }
                }
                this.update(cx,|s,_| {
                    let e=&s.editor;
                    let view=e.repo_browser.view;
                    let index=e.repo_browser.index;
                    let n=e.repo.as_ref().and_then(|r|r.details.as_ref()).map(|d|count(d,view));
                    println!("MAGS_REPOSITORY key={key} tab={:?} view={} row={index} count={n:?} live={}",s.tab,VIEWS[view],e.connected);
                }).unwrap();
                if risk && key=="left" {
                    this.update(cx,|s,_|{
                        if let Some(plan)=s.editor.repo.as_ref().and_then(|r|r.details.as_ref()).and_then(|d|d.transfer.as_ref()) {
                            let p=plan.incoming_risk;
                            println!("MAGS_TRANSFER_DELTA {}",json!({"incoming":plan.incoming,"outgoing":plan.outgoing,
                                "deleted":p.deleted,"modified":p.modified,"types":p.type_changed}));
                        }
                    }).unwrap();
                }
                if matches!(key,"right"|"ctrl-0"|"ctrl-alt-l"|"ctrl-alt-i") {
                    cx.background_executor().timer(Duration::from_millis(1150)).await;
                }
            }
            cx.update(|cx|cx.quit());
        }));
    }
}

impl StudioApp {
    /// Identity of the last Git observation, for stale UI callbacks only.
    /// This snapshot cannot authorize a transfer or establish a service digest.
    pub(in crate::app) fn workspace_branch_observation(
        &self,
    ) -> Option<(Option<String>, Option<String>, bool)> {
        let e = &self.editor;
        if self.output_root().as_ref() != Some(&e.link.as_ref()?.root)
            || e.repo_checked.is_none()
            || e.repo_resample
        {
            return None;
        }
        let repo = e.repo.as_ref()?;
        Some((repo.branch.clone(), repo.head.clone(), repo.detached))
    }

    pub(in crate::app) fn workspace_repository_labels(&self) -> (String, String) {
        use crate::app::workspace::sections::age;
        let e = &self.editor;
        let root = self.output_root();
        if root.is_none() || e.link.as_ref().map(|v| &v.root) != root.as_ref() || e.repo_checked.is_none() {
            return ("Checking folder".into(), "Local Git status pending".into());
        }
        let Some(repo) = e.repo.as_ref() else {
            if e.repo_resample {
                return ("Git changed".into(), "Branch, changes and LFS need a new check".into());
            }
            return ("Unavailable".into(), "No local repository verified for this folder".into());
        };
        if !e.repo_browsed || repo.details.is_none() {
            return ("Checking Git".into(), "Inspecting branch, changes and LFS pointers…".into());
        }
        facts::labels(repo, &e.branch, &age(e.repo_checked), e.repo_pending)
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app::editor) fn check_workspace_sections(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = workspace_replay(&this, cx).await {
                eprintln!("MAGS_WORKSPACE_GUARD {error}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

#[cfg(debug_assertions)]
async fn workspace_replay(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) -> Result<()> {
    use gpui::{AppContext, Keystroke};
    use std::io::Write;
    let session = |s: &StudioApp| {
        let e = &s.editor;
        let lab = e.lab.as_ref()?;
        if s.backend.studio().is_some()
            || e.connected
            || !s.editor_visible()
            || !lab.join(".mags-disposable").is_file()
            || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
        {
            return None;
        }
        Some((
            e.windows.main?,
            lab.clone(),
            e.keys.clone(),
            s.focus.clone(),
        ))
    };
    let started = Instant::now();
    let (window, root, owner, pane) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "No marked offline main window"
        );
        if let Some(ready) = this.update(cx, |s, _| session(s))? {
            break ready;
        }
    };
    let capture = std::env::var("MAGS_WORKSPACE_CAPTURE").as_deref() == Ok("1");
    let mut activation_used = false;
    let mut ack = None::<usize>;
    for (index, key) in [
        "ctrl-0",
        "right",
        "ctrl-alt-right",
        "right",
        "ctrl-alt-i",
        "ctrl-alt-right",
        "down",
        "ctrl-alt-right",
        "ctrl-alt-right",
        "ctrl-alt-left",
        "ctrl-alt-left",
        "ctrl-alt-left",
        "ctrl-alt-left",
        "ctrl-1",
        "ctrl-alt-right",
    ]
    .into_iter()
    .enumerate()
    {
        cx.background_executor()
            .timer(Duration::from_millis(280))
            .await;
        let started = Instant::now();
        let mut requested = false;
        // A screenshot helper or a separate test app can take the display. Wait
        // before delivery only. Never retry a key based on its resulting state.
        let (active, main_focus, same_window, scene_focus) = loop {
            let sent = cx.update_window(window, |_, w, cx| -> Result<_> {
                let (same_window, scene_focus, unobstructed) = this.update(cx, |s, _| {
                    let same = session(s).is_some_and(|(handle, path, keys, _)| {
                        handle == window
                            && handle == w.window_handle()
                            && path == root
                            && Arc::ptr_eq(&keys, &owner)
                    });
                    (
                        same,
                        s.editor.dock.scene_focus,
                        s.editor_unobstructed()
                            && !s.editor.capture
                            && s.editor.drag.is_none()
                            && s.editor.camera_drag.is_none()
                            && !s.editor.components.field_open()
                            && s.editor.delete_review.is_none(),
                    )
                })?;
                ensure!(
                    same_window && unobstructed && !scene_focus,
                    "Wrong Workspace owner at {index}"
                );
                let active = w.is_window_active();
                let main_focus = pane.is_focused(w);
                ensure!(
                    started.elapsed() < Duration::from_secs(3),
                    "No Workspace focus at {index} active={active} mainFocus={main_focus}"
                );
                if !active {
                    if !activation_used && started.elapsed() >= Duration::from_millis(240) {
                        activation_used = true;
                        requested = true;
                        cx.activate(true);
                        w.activate_window();
                    }
                    return Ok(None);
                }
                if !main_focus {
                    return Ok(None);
                }
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                Ok(Some((active, main_focus, same_window, scene_focus)))
            })??;
            if let Some(receipt) = sent {
                break receipt;
            }
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
        };
        for _ in 0..55 {
            cx.background_executor()
                .timer(Duration::from_millis(90))
                .await;
            if this.update(cx, |s, _| {
                s.editor.repo.as_ref().is_some_and(|r| r.details.is_some())
            })? {
                break;
            }
        }
        if std::env::var_os("MAGS_WORKSPACE_SYNC").is_some() && [2,11].contains(&index) {
            manual_check::run(this,cx,window,&owner,index==11).await?;
        }
        let picture = capture && [1, 2, 5, 7].contains(&index);
        let marker = root
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No capture folder"))?
            .join(format!(
                ".workspace-captured-{}-{index}",
                std::process::id()
            ));
        ensure!(
            !picture || !marker.try_exists()?,
            "Pre-existing capture acknowledgment"
        );
        this.update(cx, |s, _| -> Result<()> {
            ensure!(
                session(s).is_some_and(|(handle, path, keys, _)| {
                    handle == window && path == root && Arc::ptr_eq(&keys, &owner)
                }),
                "Workspace changed after input {index}"
            );
            let e = &s.editor;
            ensure!(
                e.repo.as_ref().is_some_and(|repo| repo.details.is_some()),
                "No verified fixture index at {index}"
            );
            println!(
                "MAGS_WORKSPACE {}",
                serde_json::json!({
                    "i":index,"key":key,"tab":format!("{:?}",s.tab),
                    "section":s.workspace_section_key(),"view":VIEWS[e.repo_browser.view],
                    "index":e.repo_browser.index,"live":e.connected,
                    "project":s.backend.studio().is_some(),"checked":e.repo_checked.is_some(),
                    "active":active, "mainFocus":main_focus, "sameWindow":same_window,
                    "sceneFocus":scene_focus, "activationRequested":requested, "captureAck":ack
                })
            );
            Ok(())
        })??;
        ack = None;
        if picture {
            std::io::stdout().flush()?;
            let waiting = Instant::now();
            loop {
                if let Ok(m) = marker.symlink_metadata() {
                    ensure!(
                        m.is_file() && m.len() == 0,
                        "Invalid capture acknowledgment"
                    );
                    ack = Some(index);
                    break;
                }
                ensure!(
                    waiting.elapsed() < Duration::from_secs(10),
                    "No capture acknowledgment at {index}"
                );
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }
        }
    }
    Ok(())
}
