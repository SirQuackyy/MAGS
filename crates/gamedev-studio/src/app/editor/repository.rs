//! Local Workspace browser. All labels are inert. No action here accepts a
//! shortened hash or a displayed filename as a target for a Git operation.
mod compare;
mod lfs;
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
    download: lfs::Download,
    checking: Option<Arc<()>>,
    checked: Option<(Pointer, CacheCheck, Instant)>,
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
        self.compare = Default::default();
        self.download = Default::default();
        self.checked = None;
        self.checking = None;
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
        if let Some(data) = self.repo.as_ref().and_then(|r| r.details.as_ref()) {
            self.repo_browser.navigate(cmd, data);
        }
    }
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
        _ => repo
            .pointers
            .map_or("LFS pointer inspection unavailable".into(), |n| {
                format!(
                    "{} of {n} pointers  ·  {}/{} entries scanned",
                    d.pointers.len(),
                    repo.inspected,
                    repo.total
                )
            }),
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
        if browser.view != 3
            || browser.checking.is_some()
            || browser.download.busy()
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
        let e = &self.editor;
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
                    .child(
                        div()
                            .id("refresh-git")
                            .cursor_pointer()
                            .text_color(rgb(ACCENT))
                            .child(if e.repo_pending {
                                "Checking…"
                            } else {
                                "Check again"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if !s.editor.repo_pending {
                                    s.editor.repo_checked = None;
                                    cx.notify();
                                }
                            })),
                    ),
            );
        let root = e
            .lab
            .clone()
            .or_else(|| self.backend.studio().map(|s| s.paths.root.clone()));
        if e.repo_checked.is_none() || e.link.as_ref().map(|v| &v.root) != root.as_ref() {
            return panel.child(label("Checking the active folder…"));
        }
        let Some(repo) = &e.repo else {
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
        let view = e.repo_browser.view;
        let n = count(data, view);
        let index = e.repo_browser.index.min(n.saturating_sub(1));
        let first = index / PAGE * PAGE;
        let mut tabs = row().flex_wrap();
        for (i, name) in VIEWS.iter().enumerate() {
            tabs = tabs.child(choice(cx, "repo-view", i, 0, *name, None, i == view));
        }
        panel = panel.child(tabs).child(label(summary(repo, data, view)));
        if view == 4 {
            panel = panel.child(label(
                "Cached Git commits only   ·   No fetch or sync requested",
            ));
            if let Some(t) = &data.transfer {
                panel = panel.child(label(format!(
                    "Shared base   {}      Upstream   {}",
                    short(&t.base),
                    short(&t.upstream)
                )));
                let caution = match repo.upstream {
                    Some((a, b)) if a > 0 && b > 0 => {
                        "Branches diverged. Compare both sides before integrating."
                    }
                    Some((_, b)) if b > 0 => "Pull preview   ·   Includes incoming committed files",
                    _ => "Push preview   ·   Excludes staged and working files",
                };
                panel = panel.child(label(caution));
                if !matches!(data.changes, Some((0, _))) || repo.conflicts != Some(0) {
                    panel = panel.child(
                        label(
                            "Working files, conflicts or unknown status block an incoming update.",
                        )
                        .text_color(rgb(0xffbe75)),
                    );
                }
                if !e.connected
                    || e.state["dirty"] != false
                    || e.state["playing"] != false
                    || e.busy
                {
                    panel = panel.child(
                        label("A clean, idle Unity session has not been verified.")
                            .text_color(rgb(0xffbe75)),
                    );
                }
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
                    i == index,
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
        if view != 2 || !e.repo_browser.compare.visible() {
            panel = panel.children(details(data, view, index));
        }
        if view == 2 {
            if let Some(conflicts) = data.conflicts.as_deref() {
                if let Some(target) = conflicts.get(index) {
                    panel = panel.child(e.repo_browser.compare.panel(cx, target, conflicts));
                }
            }
        }
        if view == 3 {
            if let Some(pointer) = data.pointers.get(index) {
                let cmd = Command::VerifyLocalLfs;
                panel = panel.child(label(e.repo_browser.receipt(pointer)));
                panel = self.lfs_panel(panel, pointer, cx);
                if e.repo_browser.checking.is_none() && !e.repo_pending && !e.repo_browser.download.busy() {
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
            let window=cx.update(|cx|cx.windows()[0]);
            for key in ["ctrl-0","ctrl-alt-i","down","right","down","down","down","down","down","up","right","ctrl-alt-i","down","ctrl-alt-i","right","ctrl-alt-l","right","down","left","left","ctrl-1","ctrl-alt-i"] {
                cx.background_executor().timer(Duration::from_millis(260)).await;
                cx.update_window(window,|_,w,cx| {
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                }).unwrap();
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
                if matches!(key,"right"|"ctrl-0"|"ctrl-alt-l"|"ctrl-alt-i") {
                    cx.background_executor().timer(Duration::from_millis(1150)).await;
                }
            }
            cx.update(|cx|cx.quit());
        }));
    }
}
