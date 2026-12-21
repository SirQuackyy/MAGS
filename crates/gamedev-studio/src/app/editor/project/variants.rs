//! Local material, pixel and gain variants. Keep the agent brief on its existing route.
use super::*;
use crate::widgets::{
    button, chip,
    theme::{ACCENT, MUTED, OK, WARN},
};
use studio_core::{
    blueprint::AssetKind,
    review::{forge, Recovery},
};
mod approved;
mod audit;
mod channels;
mod geometry;
#[cfg(debug_assertions)]
mod input;
mod inspect;
mod mips;
mod recipe;
mod shelf;
mod scratch;
mod usage;
mod verify;
use super::super::shortcuts::Command;
pub(super) use recipe::supported;
use recipe::Set;

#[derive(Default)]
pub(in crate::app::editor) struct Variants {
    pub(in crate::app::editor) source: Option<PathBuf>,
    root: Option<PathBuf>,
    shelf: Option<shelf::Shelf>,
    set: Option<Arc<Set>>,
    viewer: Option<Entity<AssetPreview>>,
    preview_ready: Option<gpui::Subscription>,
    history: forge::History,
    selected: usize,
    compare: usize,
    return_to: Option<usize>,
    fill: bool,
    plane: channels::Plane,
    mip: usize,
    enlarged: bool,
    busy: Option<Arc<()>>,
    decision: Decision,
    notice: Option<String>,
    error: bool,
    unity: Option<verify::Check>,
    scratch_error: Option<String>,
    checking_scratch: bool,
    usage: usage::Usage,
    geometry: geometry::View,
    audit: Option<audit::Audit>,
    archive: Option<approved::Snapshot>,
    archive_error: Option<approved::Failure>,
    archive_only: bool,
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum Act {
    Stage,
    Discard,
    Approve,
}

// A click carries the exact generation of controls that was painted. Repeated
// clicks on "Approve…" must never count as a click on "Confirm import".
#[derive(Default)]
struct Decision {
    controls: Arc<()>,
    pending: Option<Act>,
}

impl Decision {
    fn submit(&mut self, shown: &Arc<()>, action: Act) -> bool {
        if !Arc::ptr_eq(shown, &self.controls) || self.pending.is_some_and(|p| p != action) {
            return false;
        }
        let execute = action == Act::Stage || self.pending == Some(action);
        self.controls = Arc::new(());
        self.pending = (!execute).then_some(action);
        execute
    }

    fn cancel(&mut self, shown: &Arc<()>) {
        if Arc::ptr_eq(shown, &self.controls) {
            *self = Self::default();
        }
    }
}

impl Variants {
    pub(in crate::app::editor) fn active(&self) -> bool {
        self.source.is_some() || self.shelf.is_some()
    }
    pub(in crate::app::editor) fn close(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(v) = self.viewer.take() {
            v.update(cx, |v, cx| v.clear(cx));
        }
        if let Some(set) = self.set.take() {
            for (i, take) in set.takes.iter().enumerate() {
                if let Some(report) = &take.report {
                    if !set.takes[..i]
                        .iter()
                        .filter_map(|t| t.report.as_ref())
                        .any(|r| Arc::ptr_eq(&r.geometry, &report.geometry))
                    {
                        report.geometry.release(cx);
                    }
                }
                take.release_images(cx);
            }
        }
        *self = Self::default();
    }
    fn is_current(&self, key: &Arc<()>) -> bool {
        self.busy.as_ref().is_some_and(|v| Arc::ptr_eq(key, v))
    }
    fn ready(&self, cx: &gpui::App) -> bool {
        let Some(set) = &self.set else { return false };
        set.kind == AssetKind::Sprite
            || self
                .viewer
                .as_ref()
                .is_some_and(|v| v.read(cx).variant_ready(&set.takes[self.selected].path))
    }
    fn choose(&mut self, index: usize, cx: &mut Context<StudioApp>) {
        let Some(set) = &self.set else { return };
        let Some(take) = set.takes.get(index) else {
            return;
        };
        self.archive_error = None;
        self.unity = None;
        self.audit = None;
        if let Some(r) = &take.report {
            let map = r.geometry.channel(self.geometry.channel);
            if map.number != self.geometry.channel || !map.has_issues() {
                self.geometry.flags = false;
            }
            self.geometry.channel = map.number;
        }
        self.selected = index;
        self.return_to = None;
        if (1..=3).contains(&index) {
            self.compare = index;
        }
        self.decision = Decision::default();
        if set.kind != AssetKind::Sprite {
            let viewer = self
                .viewer
                .get_or_insert_with(|| cx.new(|_| AssetPreview::compact()));
            let path = take.path.clone();
            let mut notified = false;
            self.preview_ready = Some(cx.observe(viewer, move |_, view, cx| {
                if !notified && view.read(cx).variant_ready(&path) {
                    notified = true;
                    cx.notify();
                }
            }));
            viewer.update(cx, |v, cx| {
                if v.path.as_ref() != Some(&take.path) {
                    v.switch_version(take.path.clone(), set.kind, false, cx);
                }
            });
        }
        cx.notify();
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn short(sha: &str) -> String {
    sha.chars().take(10).collect()
}

fn measure(
    _app: &StudioApp,
    _name: &'static str,
    button: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> {
    #[cfg(debug_assertions)]
    if _app.editor.lab.is_some()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("forge-variants")
    {
        let hit = _app.editor.lab_targets.clone();
        return button.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    hit.borrow_mut().insert(_name, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    button
}

impl StudioApp {
    pub(in crate::app) fn manual_writes(&self) -> bool {
        if self.editor.lab.is_none() {
            return self.backend.studio().is_some();
        }
        #[cfg(debug_assertions)]
        if let Some(lab) = &self.editor.lab {
            return self.backend.studio().is_none()
                && std::env::var("MAGS_FORGE_LAB").as_deref() == Ok("1")
                && (!lab.join("ProjectSettings").exists() || input::live_lab(lab))
                && lab.join(".mags-disposable").is_file()
                && lab.join(".git/mags-allow-forge").is_file();
        }
        false
    }

    pub(in crate::app::editor) fn open_variants(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_variant_family(path, None, None, cx);
    }

    pub(in crate::app::editor) fn open_variant_family(
        &mut self,
        path: PathBuf,
        mode: Option<bool>,
        expected: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.load_variant_family(path, mode, expected, None, cx);
    }

    pub(in crate::app) fn open_staged_forge_variant(
        &mut self,
        staged: forge::Pending,
        cx: &mut Context<Self>,
    ) {
        self.load_variant_family(
            staged.origin.source.clone(),
            None,
            None,
            Some((staged.origin, forge::StagedRevision::from(&staged.item))),
            cx,
        );
    }

    fn load_variant_family(
        &mut self,
        path: PathBuf,
        mode: Option<bool>,
        expected: Option<String>,
        resume: Option<(forge::Origin, forge::StagedRevision)>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        if !supported(&path) || self.editor.variants.busy.is_some() {
            return;
        }
        self.editor_command(Command::Page(Tab::Forge), cx);
        let writes = self.manual_writes();
        let state = &mut self.editor.variants;
        let shelf = state
            .shelf
            .take()
            .filter(|s| writes && s.follows(&root, &path));
        state.close(cx);
        state.shelf = shelf;
        let token = Arc::new(());
        state.root = Some(root.clone());
        state.source = Some(path.clone());
        state.busy = Some(token.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let history = if writes {
                        forge::history(&root, &path)?
                    } else {
                        forge::History::default()
                    };
                    if let Some((shown, revision)) = resume {
                        ensure!(
                            history.pending.as_ref().is_some_and(|p| {
                                p.origin == shown && forge::StagedRevision::from(&p.item) == revision
                            }),
                            "This staged revision changed. Reload to review the current version."
                        );
                    }
                    let set = recipe::build(&root, path, &history, mode, expected.as_deref())?;
                    anyhow::Ok((set, history))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let v = &mut app.editor.variants;
                if !v.is_current(&token) {
                    return;
                }
                v.busy = None;
                match result {
                    Ok((set, history)) => {
                        let index = if set.prepared_pair {
                            1
                        } else {
                            history
                                .pending
                                .as_ref()
                                .map(|p| p.item.sha256.as_str())
                                .or(history.current.as_deref())
                                .and_then(|sha| set.takes.iter().take(4).position(|t| t.sha == sha))
                                .unwrap_or(1.min(set.takes.len() - 1))
                        };
                        v.set = Some(Arc::new(set));
                        v.history = history;
                        v.choose(index, cx);
                        if v.history.current_receipt.is_some() {
                            app.scan_usage(false, cx);
                        }
                    }
                    Err(e) => {
                        v.error = true;
                        v.notice = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn variant_action(&mut self, action: Act, shown: &Arc<()>, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        if self.tab != Tab::Forge || !self.manual_writes() {
            return;
        }
        let v = &mut self.editor.variants;
        let Some(set) = v.set.clone() else { return };
        if v.archived()
            || !v.history.writable
            || v.busy.is_some()
            || v.root.as_ref() != Some(&root)
            || v.error
        {
            return;
        }
        let index = v.selected;
        let draft = v.history.pending.clone();
        let recovering = draft.as_ref().is_some_and(|draft| matches!(draft.plan.recovery, Some(Recovery::Confirm(_))));
        if action != Act::Discard && ((set.detached && !recovering) || !v.ready(cx)) {
            return;
        }
        match action {
            Act::Stage
                if set.prepared_pair
                    || !(1..=3).contains(&index)
                    || draft.is_some()
                    || v.history.current.as_ref() == Some(&set.takes[index].sha)
                    || set.takes[index].sha == set.takes[0].sha =>
            {
                return;
            }
            Act::Approve
                if !draft.as_ref().is_some_and(|d| {
                    d.item.sha256 == set.takes[index].sha
                        && (!set.prepared_pair || index == 1)
                        && (recovering || d.origin.sha256 == set.takes[0].sha)
                }) =>
            {
                return;
            }
            Act::Discard if draft.is_none() => return,
            _ => {}
        }
        if !v.decision.submit(shown, action) {
            cx.notify();
            return;
        }
        let token = Arc::new(());
        v.busy = Some(token.clone());
        v.notice = None;
        v.scratch_error = None;
        let current = root.clone();
        let work = self.backend.rt.spawn_blocking(move || -> Result<_> {
            let take = &set.takes[index];
            let message = match action {
                Act::Stage => {
                    let origin = forge::Origin {
                        source: set.source.clone(),
                        sha256: set.takes[0].sha.clone(),
                        recipe: take.title.into(),
                    };
                    let staged = forge::stage(
                        &root,
                        &origin,
                        set.kind,
                        &std::fs::read(&take.path)?,
                        &take.sha,
                    )?;
                    format!(
                        "Staged revision {} · Original unchanged",
                        staged.item.revision
                    )
                }
                Act::Approve => {
                    let pending = draft.as_ref().unwrap();
                    let receipt = forge::approve(&root, pending)?;
                    let action = if recovering {
                        "Recovered existing receipt".to_owned()
                    } else if pending.is_sprite_sheet() {
                        "Imported sprite sheet and manifest".to_owned()
                    } else if pending.is_upscale() {
                        "Imported texture and sidecars".to_owned()
                    } else {
                        format!("Imported {}", take.title)
                    };
                    format!("{action}  ·  {}  ·  {}", receipt.branch, short(&receipt.commit))
                }
                Act::Discard => {
                    forge::discard(&root, draft.as_ref().unwrap())?;
                    "Staged copy discarded · Original unchanged".into()
                }
            };
            Ok((message, forge::history(&root, &set.source)?))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |app, cx| {
                if app.output_root().as_ref() != Some(&current) {
                    return;
                }
                let v = &mut app.editor.variants;
                if !v.is_current(&token) {
                    return;
                }
                v.busy = None;
                match result {
                    Ok(Ok((message, history))) => {
                        if v.history.current_receipt != history.current_receipt {
                            v.usage = Default::default();
                        }
                        v.history = history;
                        v.notice = Some(message);
                        if action == Act::Discard && v.set.as_ref().is_some_and(|set| set.detached)
                        {
                            app.return_to_forge_list(cx);
                        }
                        if action == Act::Approve {
                            app.editor.refresh_project(cx);
                            app.scan_usage(false, cx);
                        }
                    }
                    other => {
                        v.error = true;
                        v.notice = Some(match other {
                            Ok(Err(e)) => e.to_string(),
                            _ => "Result unknown. Reload the receipt before acting.".into(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn variant_sources(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut bar = row().flex_wrap();
        let selected = self.editor.project.selected();
        let listed = selected.into_iter().chain(
            self.editor
                .files
                .iter()
                .map(|p| p.as_path())
                .filter(|p| Some(*p) != selected),
        );
        for (index, path) in listed.filter(|p| supported(p)).take(5).enumerate() {
            let source = path.to_owned();
            bar = bar.child(
                button(("forge-source", index), name(path), ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| app.open_variants(source.clone(), cx)),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(self.staged_list(cx), |d, list| d.child(list))
            .when_some(self.approved_list(cx), |d, list| d.child(list))
            .child(row().child(chip("Local", OK)).child("Create variants"))
            .child(label(
                "Choose a GLB, PNG or WAV below, or select one in Project.",
            ))
            .child(bar)
    }

    pub(in crate::app) fn forge_has_preview(&self) -> bool {
        self.tab == Tab::Forge && self.editor_visible() && self.editor.variants.set.is_some()
    }

    /// Keep the exact staged decision above the tool's scrolling preview.
    pub(in crate::app) fn forge_decision_bar(&self, cx: &mut Context<Self>, compact: bool) -> Option<Div> {
        let v = &self.editor.variants;
        if self.tab != Tab::Forge
            || !self.editor_visible()
            || v.busy.is_some()
            || v.error
            || v.archived()
        {
            return None;
        }
        let set = v.set.as_ref()?;
        let selected = set.takes.get(v.selected)?;
        let action = |tag: &'static str, text: &'static str, act: Act, cx: &mut Context<Self>| {
            let btn = if act == Act::Discard {
                button(tag, text, WARN)
            } else {
                primary(tag, text, 0x3569dd).text_color(rgb(0xffffff))
            };
            let shown = v.decision.controls.clone();
            measure(self, tag, btn)
                .on_click(cx.listener(move |s, _, _, cx| s.variant_action(act, &shown, cx)))
        };
        let Some(p) = &v.history.pending else {
            return (!set.prepared_pair
                && self.manual_writes()
                && v.history.writable
                && v.ready(cx)
                && (1..=3).contains(&v.selected)
                && selected.sha != set.takes[0].sha
                && v.history.current.as_ref() != Some(&selected.sha))
            .then(|| {
                row().px_3().py_1().flex_none().justify_end().child(action(
                    "variant-stage",
                    "Send to staging",
                    Act::Stage,
                    cx,
                ))
            });
        };
        let paired_review = p.is_sprite_sheet() || p.is_upscale();
        let imported = v
            .history
            .current
            .as_ref()
            .and_then(|sha| set.takes.iter().position(|t| &t.sha == sha));
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap_1()
            .mx_3()
            .mb_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28));
        let (branch, head) = p.plan.base().unwrap();
        let change = &p.plan.files[0];
        let restore = matches!(p.plan.recovery, Some(Recovery::Confirm(_)));
        let matches = p.item.sha256 == selected.sha
            && (!set.prepared_pair || v.selected == 1)
            && (restore || set.takes[0].sha == p.origin.sha256);
        let changed = set.detached
            || (change.current.is_some() && imported.is_none())
            || p.origin.sha256 != set.takes[0].sha
            || p.item.auto_report["stagedBranch"] != branch
            || p.item.auto_report["stagedHead"] != head
            || p.item.auto_report["previous"] != json!(change.current.as_ref().map(|f| &f.sha256));
        panel = panel
            .child(
                row()
                    .flex_wrap()
                    .child(chip(
                        format!("Staged · {} · r{}", p.origin.recipe, p.item.revision),
                        ACCENT,
                    ))
                    .child(label(format!(
                        "{} · {}   {}",
                        change.action(),
                        branch,
                        short(head)
                    ))),
            )
            .when(!paired_review, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .truncate()
                        .id("staged-destination")
                        .tooltip(crate::app::perf::tip(change.destination.clone()))
                        .child(change.destination.clone()),
                )
            });
        if paired_review {
            let primary = PathBuf::from(&p.item.path);
            let files = p
                .plan
                .files
                .iter()
                .map(|file| studio_core::tool_preview::Asset {
                    relative: primary.with_file_name(&file.proposed.name),
                    sha256: file.proposed.sha256.clone(),
                })
                .collect::<Vec<_>>();
            let names = p.plan.files.iter().map(|f| f.proposed.name.as_str()).collect::<Vec<_>>().join(" + ");
            let paths = p.plan.files.iter().map(|f| f.destination.as_str()).collect::<Vec<_>>().join("\n");
            let (inspect, title) = if p.is_sprite_sheet() {
                ("Inspect atlas and manifest", "Staged sprite sheet")
            } else {
                ("Inspect image and sidecars", "Staged texture")
            };
            panel = panel.child(
                row()
                    .flex_wrap()
                    .child(
                        label(names)
                            .text_xs()
                            .id("sheet-import-paths")
                            .tooltip(crate::app::perf::tip(paths)),
                    )
                    .child(
                        shelf::nav_button(
                            "variant-sheet-files",
                            inspect,
                            ACCENT,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.inspect_saved_capture(
                                files
                                    .iter()
                                    .map(|file| studio_core::tool_preview::Asset {
                                        relative: file.relative.clone(),
                                        sha256: file.sha256.clone(),
                                    })
                                    .collect(),
                                title,
                                cx,
                            );
                        })),
                    ),
            );
        }
        if !self.manual_writes() || !v.history.writable {
            return Some(
                panel.child(label("Review only · Open the writable project to decide.").text_xs()),
            );
        }
        if let Some(action_type) = v.decision.pending {
            let shown = v.decision.controls.clone();
            let (note, cta) = match action_type {
                Act::Discard if p.is_sprite_sheet() => {
                    ("Remove both staged sheet files?", "Discard sheet")
                }
                Act::Discard if p.is_upscale() => ("Discard staged texture and its sidecars?", "Discard texture"),
                Act::Discard => ("Remove only the staged copy?", "Discard copy"),
                _ if restore => ("Restore the existing Git receipt?", "Restore receipt"),
                _ if p.is_sprite_sheet() => (
                    "Commit the reviewed atlas and manifest together?",
                    "Confirm import",
                ),
                _ if p.is_upscale() => ("Commit the reviewed texture and sidecars together?", "Confirm import"),
                _ => (
                    "Import the reviewed bytes and commit locally on the branch shown?",
                    "Confirm import",
                ),
            };
            panel = panel.when(!compact, |d| d.child(label(note).text_xs())).child(
                row()
                    .flex_wrap()
                    .justify_end()
                    .when(compact, |d| d.child(label(note).text_xs().min_w(px(180.)).flex_1()))
                    .child(
                        measure(self, "cancel", button("variant-cancel", "Cancel", MUTED))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.editor.variants.decision.cancel(&shown);
                                cx.notify();
                            })),
                    )
                    .child(action("variant-confirm", cta, action_type, cx)),
            );
        } else if matches!(p.plan.recovery, Some(Recovery::Inspect)) {
            panel = panel.child(label("Inspect the earlier Git import before deciding."));
        } else {
            let mut bar = row().flex_wrap().justify_end();
            if !restore {
                bar = bar.child(action("variant-discard", "Discard…", Act::Discard, cx));
            }
            if set.detached && !restore {
                bar = bar.child(
                    label("Source unavailable or changed. Only the staged copy is shown.")
                        .text_xs()
                        .text_color(rgb(WARN)),
                );
            } else if changed && !restore {
                bar = bar.child(
                    label("Source, branch or target changed. Discard and restage.")
                        .text_xs()
                        .text_color(rgb(WARN)),
                );
            } else if matches && !v.ready(cx) {
                bar = bar.child(label("Approval needs a loaded preview.").text_xs());
            } else if matches {
                bar = bar.child(action(
                    "variant-approve",
                    if restore {
                        "Recover receipt…"
                    } else {
                        "Approve & import…"
                    },
                    Act::Approve,
                    cx,
                ));
            } else {
                bar = bar.child(label("Select the staged version to approve.").text_xs());
            }
            panel = panel.child(bar);
        }
        Some(panel)
    }

    pub(in crate::app) fn variant_panel(&self, cx: &mut Context<Self>, short_pane: Option<f32>) -> Option<gpui::Div> {
        let v = &self.editor.variants;
        let path = v.source.clone()?;
        let shown = v.decision.controls.clone();
        let mut head = row()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        label(name(&path))
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD),
                    )
                    .when(v.shelf.is_some(), |d| {
                        d.child(
                            label(
                                path.parent()
                                    .unwrap_or_else(|| Path::new("Assets"))
                                    .to_string_lossy()
                                    .into_owned(),
                            )
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .truncate(),
                        )
                    }),
            )
            .child(chip("Local", OK));
        if v.archive_only {
            head = head.child(
                measure(
                    self,
                    "all-approvals",
                    shelf::nav_button("all-approvals", "All approvals", ACCENT),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let v = &app.editor.variants;
                    if v.archive_only && Arc::ptr_eq(&shown, &v.decision.controls) {
                        app.return_to_forge_list(cx);
                    }
                })),
            );
        } else if v.busy.is_none() {
            let back = if v.shelf.is_some() {
                "Back to staged"
            } else {
                "Asset brief"
            };
            let reload = shown.clone();
            head = head
                .children(self.history_button(cx))
                .child(
                    shelf::nav_button("variants-refresh", "Reload", MUTED).on_click(cx.listener(
                        move |s, _, _, cx| {
                            if s.tab == Tab::Forge
                                && Arc::ptr_eq(&reload, &s.editor.variants.decision.controls)
                            {
                                s.open_variants(path.clone(), cx);
                            }
                        },
                    )),
                )
                .child(
                    measure(
                        self,
                        "back-to-staged",
                        shelf::nav_button("variants-brief", back, ACCENT),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let v = &s.editor.variants;
                        if v.busy.is_none() && Arc::ptr_eq(&shown, &v.decision.controls) {
                            s.return_to_forge_list(cx);
                        }
                    })),
                );
        }
        if v.busy.is_none()
            && v.ready(cx)
            && v.set
                .as_ref()
                .is_some_and(|s| matches!(s.kind, AssetKind::Model | AssetKind::Sprite))
        {
            let enlarged = v.enlarged;
            head = head.child(
                measure(
                    self,
                    "resize-preview",
                    button(
                        "resize-preview",
                        if enlarged { "Compact" } else { "Enlarge" },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    let v = &mut s.editor.variants;
                    if v.busy.is_some() || v.enlarged != enlarged || !v.ready(cx) {
                        return;
                    }
                    v.enlarged = !enlarged;
                    if let Some(viewer) = &v.viewer {
                        viewer.update(cx, |preview, cx| preview.enlarge_variant(!enlarged, cx));
                    }
                    cx.notify();
                })),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .text_sm()
            .child(head);
        if v.busy.is_some() {
            panel = panel.child(label("Verifying files…"));
        }
        if let Some(error) = &v.archive_error {
            panel = panel.child(self.approval_failure(error, cx));
        }
        if let Some(msg) = v
            .notice
            .as_ref()
            .filter(|_| v.error
                || v.history.pending.is_none()
                    && (v.history.receipts.is_empty()
                        || v.history.receipts.first().is_some_and(|(_, receipt)| receipt.files == 2)))
        {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(if v.error { WARN } else { OK }))
                    .child(msg.clone()),
            );
        }
        let Some(set) = v.set.as_ref() else {
            return Some(panel);
        };
        if v.archived() {
            panel = panel.children(self.approved_sheet_controls(cx));
        }
        let selected = &set.takes[v.selected];
        let paired_review = v.history.pending.as_ref().is_some_and(|p| p.is_sprite_sheet() || p.is_upscale());
        // Show the complete image and keep both decisions in reach on a laptop.
        // Cancel returns to the same channel, crop and variant.
        let deciding_image = v.decision.pending.is_some() && set.kind == AssetKind::Sprite;
        let height = if let Some(pane_height) = short_pane.filter(|_| !v.enlarged) {
            (pane_height - 182.).clamp(88., 174.)
        } else if deciding_image {
            (self.nav.window_height - 530.).clamp(110., 250.)
        } else if v.enlarged {
            // Keep the variant rail and staging action in the window on a laptop.
            // Taller displays can use the full 304-point inspection area.
            let controls = if paired_review || selected.mips.is_some() { 526. } else { 494. };
            (self.nav.window_height - controls).clamp(206., 304.)
        } else if paired_review && self.nav.window_height < 800. {
            144.
        } else if v.geometry.open || v.audit.is_some() {
            136.
        } else {
            174.
        };
        let mut picture = div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .rounded_md()
            .overflow_hidden()
            .bg(rgb(0x111419));
        if let Some(viewer) = &v.viewer {
            picture = picture.child(viewer.clone());
        } else {
            picture = picture.child(
                img(if deciding_image {
                    selected.image.clone()
                } else {
                    selected.mips.as_ref().and_then(|mips| mips.image(v.mip, v.plane))
                        .or_else(|| selected.channels.as_ref().and_then(|views| views.image(v.plane)))
                        .unwrap_or_else(|| selected.image.clone())
                })
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(height))
                    .object_fit(if v.fill && !deciding_image {
                        gpui::ObjectFit::Cover
                    } else {
                        gpui::ObjectFit::Contain
                    }),
            );
        }
        if selected.channels.is_some() && !deciding_image {
            panel = panel.child(self.channel_controls(cx)).children(self.mip_controls(cx));
        }
        let mut caption = row().child(
            label(selected.info.clone())
                .id("take-measurements")
                .tooltip(crate::app::perf::tip(selected.info.clone()))
                .text_xs()
                .flex_1()
                .min_w_0()
                .truncate(),
        );
        let ab = if v.selected == 0 { v.compare } else { 0 };
        if !deciding_image && ab < set.takes.len() && ab != v.selected {
            caption = caption.child(
                measure(
                    self,
                    "compare",
                    button(
                        "variant-compare",
                        format!("A/B · {}", set.takes[ab].title),
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    let v = &mut s.editor.variants;
                    if v.busy.is_none() {
                        v.choose(ab, cx);
                    }
                })),
            );
        }
        let imported = v
            .history
            .current
            .as_ref()
            .and_then(|sha| set.takes.iter().position(|t| &t.sha == sha));
        if let Some(current) = imported.filter(|_| !set.detached && !deciding_image) {
            let back = v.return_to.or_else(|| {
                v.history
                    .pending
                    .as_ref()
                    .and_then(|p| set.takes.iter().position(|t| t.sha == p.item.sha256))
            });
            let comparison = if current != v.selected {
                Some((current, "In project"))
            } else {
                back.filter(|&n| n != current)
                    .map(|n| (n, set.takes[n].title))
            };
            if let Some((to, label)) = comparison {
                let from = v.selected;
                caption = caption.child(
                    measure(
                        self,
                        "compare-import",
                        button("compare-import", format!("↔ {label}"), ACCENT),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let v = &mut s.editor.variants;
                        if v.busy.is_none() && v.selected == from {
                            v.choose(to, cx);
                            if to == current {
                                v.return_to = Some(from);
                            }
                        }
                    })),
                );
            }
        }
        if deciding_image {
            caption = caption.child(chip(selected.title, ACCENT));
        } else if set.kind == AssetKind::Sprite {
            if !set.prepared_pair && !v.archived() && !set.detached && v.history.pending.is_none() && v.busy.is_none() {
                if set.tile_ready {
                    let shown = Arc::downgrade(set);
                    caption = caption.child(
                        measure(
                            self,
                            "tile-mode",
                            button(
                                "variant-tiling",
                                if set.tiling { "Tints" } else { "Tile seams" },
                                ACCENT,
                            ),
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let Some(current) = shown.upgrade() else {
                                return;
                            };
                            let state = &app.editor.variants;
                            if app.tab == Tab::Forge
                                && state.root == app.output_root()
                                && state.busy.is_none()
                                && state.history.pending.is_none()
                                && state.set.as_ref().is_some_and(|s| Arc::ptr_eq(s, &current))
                            {
                                app.open_variant_family(
                                    current.source.clone(),
                                    Some(!current.tiling),
                                    Some(current.takes[0].sha.clone()),
                                    cx,
                                );
                            }
                        })),
                    );
                } else {
                    caption = caption.child(label("Tile unavailable").id("tile-reason").tooltip(
                        crate::app::perf::tip("Requires an opaque PNG, 8–2048 px per side."),
                    ));
                }
            }
            caption = caption.child(
                measure(
                    self,
                    "fill",
                    button(
                        "variant-fill",
                        if v.fill { "Fit image" } else { "Fill frame" },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    let v = &mut s.editor.variants;
                    v.fill = !v.fill;
                    cx.notify();
                })),
            );
        }
        if set.kind == AssetKind::Model {
            let tier = self.default_audit_tier();
            if v.busy.is_none() && v.ready(cx) {
                let shown = v.decision.controls.clone();
                let closing = v.audit.is_some();
                caption = caption.child(
                    measure(
                        self,
                        "audit",
                        button(
                            "audit",
                            if v.audit.is_some() {
                                "Close audit"
                            } else {
                                "Audit"
                            },
                            ACCENT,
                        ),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let v = &mut s.editor.variants;
                        if s.tab != Tab::Forge
                            || !v.audit_current(&shown)
                            || closing != v.audit.is_some()
                        {
                            return;
                        }
                        if v.audit.take().is_none() {
                            s.audit_take(tier, cx);
                        }
                        cx.notify();
                    })),
                );
            }
            caption = caption.flex_wrap().child(
                measure(
                    self,
                    "geometry",
                    button(
                        "geometry",
                        if v.geometry.open {
                            "Hide UVs"
                        } else {
                            "Mesh & UVs"
                        },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.editor.variants.audit = None;
                    let v = &mut s.editor.variants.geometry;
                    v.open = !v.open;
                    cx.notify()
                })),
            );
            if selected.report.as_ref().is_some_and(|r| r.maps.0 > 0)
                && v.viewer
                    .as_ref()
                    .is_some_and(|view| !view.read(cx).wireframe())
            {
                let active = v
                    .viewer
                    .as_ref()
                    .is_some_and(|view| view.read(cx).variant_maps());
                caption = caption.child(
                    measure(
                        self,
                        "maps",
                        button(
                            "variant-maps",
                            if active {
                                "Hide textures"
                            } else {
                                "Show textures"
                            },
                            ACCENT,
                        ),
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(view) = &s.editor.variants.viewer {
                            view.update(cx, |p, cx| p.toggle_variant_maps(cx));
                            cx.notify();
                        }
                    })),
                );
            }
            caption = caption.child(
                measure(
                    self,
                    "wire",
                    button(
                        "variant-wire",
                        if v.viewer
                            .as_ref()
                            .is_some_and(|view| view.read(cx).wireframe())
                        {
                            "Solid"
                        } else {
                            "Wireframe"
                        },
                        ACCENT,
                    ),
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Some(view) = &s.editor.variants.viewer {
                        view.update(cx, |p, cx| p.toggle_variant_wire(cx));
                        cx.notify();
                    }
                })),
            );
        }
        #[cfg(debug_assertions)]
        if self.editor.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("forge-variants")
        {
            let hit = self.editor.lab_targets.clone();
            picture = picture.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hit.borrow_mut().insert("preview", bounds);
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }
        panel = if short_pane.is_some() {
            let controls = self.nav.sections.mark("Preview controls");
            div().flex().flex_col().gap_2().min_w_0().text_sm()
                .child(picture).child(panel.id("forge-preview-controls").anchor_scroll(Some(controls)))
        } else {
            panel.child(picture)
        };
        panel = panel.child(caption);
        let mut choices = row().gap_2();
        for (i, take) in set.takes.iter().take(4).enumerate() {
            let active = i == v.selected;
            let card = div()
                .id(("variant-choice", i))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_xs()
                .text_center()
                .rounded_md()
                .border_1()
                .border_color(rgb(if active { 0x669fff } else { 0x363d47 }))
                .bg(rgb(if active { 0x284a8f } else { 0x171b21 }))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|d| d.border_color(rgb(0x8eb4ee)))
                // In a larger image preview, trade thumbnail height for the
                // channel row. Keep every variant selectable by name.
                .when(!v.geometry.open && v.audit.is_none()
                    && !(v.enlarged && selected.channels.is_some())
                    && !(paired_review && self.nav.window_height < 800.), |d| {
                    d.child(
                        img(take.image.clone())
                            .w_full()
                            .h(px(49.))
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                })
                .child(div().py_1().child(take.title));
            choices = choices.child(
                measure(self, ["original", "first", "second", "third"][i], card).on_click(
                    cx.listener(move |s, _, _, cx| {
                        let v = &mut s.editor.variants;
                        if v.busy.is_none() {
                            v.choose(i, cx);
                        }
                    }),
                ),
            );
        }
        if !v.archive_only && !deciding_image {
            panel = panel.child(choices);
        }
        if let Some(a) = &v.audit {
            panel = panel.child(self.audit_panel(a, cx));
        }
        if v.geometry.open {
            if let Some(report) = &selected.report {
                panel = panel.child(self.geometry_view(&report.geometry, cx));
            }
        }
        panel = panel.child(
            row()
                .flex_wrap()
                .when(imported == Some(v.selected), |r| {
                    r.child(chip("In project", OK))
                })
                .child(label(selected.detail.clone()).text_xs())
                .child(div().flex_1())
                .child(
                    label(format!(
                        "{}   ·   SHA-256 {}",
                        byte_label(selected.bytes as u64),
                        short(&selected.sha)
                    ))
                    .text_xs(),
                ),
        );
        if v.busy.is_some() || v.error {
            return Some(panel);
        }
        if v.archived() {
            return Some(panel.child(self.history_controls(cx)));
        }
        if v.history.pending.is_none() {
            if set.prepared_pair {
                return Some(panel.child(self.history_controls(cx)));
            }
            if !self.manual_writes() || !v.history.writable {
                panel = panel.child(
                    label("Preview only · Staging needs a writable project on a named Git branch.")
                        .text_xs(),
                );
            } else if !v.ready(cx) {
                panel = panel.child(label("Staging needs a loaded preview.").text_xs());
            }
        }
        if v.history.pending.is_none() && v.history.current.as_ref() == Some(&selected.sha) {
            let epoch = self.forge_epoch();
            let mut status = row().flex_wrap();
            let text=match (&v.unity, &v.history.current_import_measurement) {
                (Some(check), _) if epoch.as_ref()==Some(&check.epoch)=>check.note.clone(),
                (_, Some(previous)) => {
                    format!("Previous Unity measurement · {}", previous.summary)
                }
                _ if selected.bytes>16*1024*1024=>"Local commit · Verify files over 16 MiB in Unity.".into(),
                _ if epoch.is_none()=>"Local commit · Unity import unverified. Connect a supported Editor in Edit Mode.".into(),
                _=>"Local commit · Unity import unverified.".into(),
            };
            status = status.child(label(text).text_xs().w_full().min_w_0().whitespace_normal());
            if let (Some(epoch), Some(receipt)) = (
                epoch.as_deref().filter(|_| selected.bytes <= 16 * 1024 * 1024),
                v.history.current_receipt.as_ref().filter(|r| r.sha256 == selected.sha),
            ) {
                let intent = |fix| verify::Intent::new(
                    &v.decision.controls, &self.editor.dock.visit_token, epoch, receipt, fix,
                );
                if let Some(hash) = v.unity.as_ref().filter(|c| c.epoch == epoch).and_then(|c| c.fix.clone()) {
                    let repair = intent(Some(hash));
                    status = status.child(
                        button("fix-sprite", "Set 2D sprite", WARN)
                            .on_click(cx.listener(move |s, _, _, cx| s.check_import(&repair, cx))),
                    );
                }
                let reimport = intent(None);
                status = status.child(
                    measure(
                        self,
                        "verify",
                        button("verify-unity", "Reimport & check", ACCENT),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.check_import(&reimport, cx))),
                );
            }
            panel = panel.child(status);
        }
        for (origin, receipt) in &v.history.receipts {
            panel = panel
                .child(
                    row()
                        .flex_wrap()
                        .child(chip(format!("Approved · {}", origin.recipe), OK))
                        .when(!set.detached, |r| {
                            r.child(self.approval_link((origin.clone(), receipt.clone()), cx))
                        })
                        .child(
                            label(format!(
                                "r{}   {}   {}   ·   {}",
                                receipt.revision,
                                receipt.branch,
                                short(&receipt.commit),
                                short(&receipt.sha256)
                            ))
                            .text_xs(),
                        ),
                )
                .child(label(receipt.destination.clone()).text_xs());
        }
        Some(panel)
    }
}

#[cfg(test)]
mod decision_tests {
    use super::*;

    #[test]
    fn repeated_first_click_cannot_confirm_or_repeat_an_import_or_discard() {
        for action in [Act::Approve, Act::Discard] {
            let mut decision = Decision::default();
            let opening = decision.controls.clone();
            assert!(!decision.submit(&opening, action));
            assert!(!decision.submit(&opening, action));
            assert_eq!(decision.pending, Some(action));

            let confirm = decision.controls.clone();
            assert!(decision.submit(&confirm, action));
            assert!(!decision.submit(&confirm, action));
            assert_eq!(decision.pending, None);
        }
    }

    #[test]
    fn cancelled_or_replaced_prompts_cannot_act_on_a_new_review() {
        let mut decision = Decision::default();
        let opening = decision.controls.clone();
        assert!(!decision.submit(&opening, Act::Approve));
        let old = decision.controls.clone();
        decision.cancel(&old);
        let again = decision.controls.clone();
        assert!(!decision.submit(&again, Act::Approve));
        let fresh = decision.controls.clone();
        decision.cancel(&old);
        assert!(!decision.submit(&old, Act::Approve));
        assert!(!decision.submit(&fresh, Act::Discard));
        assert_eq!(decision.pending, Some(Act::Approve));
        // A new variant selection replaces the controls even for identical bytes.
        decision = Decision::default();
        assert!(!decision.submit(&fresh, Act::Approve));
        assert!(decision.pending.is_none());
        let stage = decision.controls.clone();
        assert!(decision.submit(&stage, Act::Stage));
        assert!(!decision.submit(&stage, Act::Stage));
    }
}
