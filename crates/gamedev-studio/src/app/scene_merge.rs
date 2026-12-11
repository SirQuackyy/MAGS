//! "Resolve scene conflicts": when a merge hits Unity scene/prefab changes that really
//! overlap, the studio aborts the merge (your project stays as it was) and parks the
//! conflicts here. Each conflict reads like a sentence — "Level/Player › Transform › Local
//! Position: yours (0, 1, 3) vs theirs (2, 1, 0)" — and you click the version to keep (or
//! type a value). Apply redoes the merge with your choices and commits it.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, InputEvent, TextInput};
use gpui::{div, prelude::*, px, rgb, rgba, Context, Entity, SharedString};
use std::collections::BTreeMap;
use studio_core::engine::scene_merge::{SceneChoices, SceneSessionSummary, SceneSessionView};
use studio_core::events::{Level, StudioEvent};
use studio_core::review_diff::YamlSummary;
use studio_core::yaml_merge::{ConflictKind, ConflictView, Resolution};

#[derive(Default)]
pub struct SceneMergeUi {
    pub sessions: Vec<SceneSessionSummary>,
    loaded_ms: i64,
    pub open: Option<OpenSession>,
}

pub struct OpenSession {
    id: String,
    view: Option<SceneSessionView>,
    error: Option<String>,
    file: usize,
    choices: SceneChoices,
    editing: Option<(String, usize, Entity<TextInput>)>,
    raw: Option<(String, usize)>,
    preview: Option<Vec<(String, YamlSummary)>>,
    busy: bool,
    confirm_discard: bool,
}

/// Events after which the session list may have changed.
pub fn is_merge_event(e: &StudioEvent) -> bool {
    matches!(e, StudioEvent::MainMerge { .. } | StudioEvent::MergeQueue { .. })
}

fn kind_color(k: ConflictKind) -> u32 {
    match k {
        ConflictKind::BothChanged | ConflictKind::BothAdded => WARN,
        ConflictKind::DeletedByUs | ConflictKind::DeletedByThem => ERR,
        ConflictKind::Reordered => ACCENT,
    }
}

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

impl OpenSession {
    fn total(&self) -> usize {
        self.view.as_ref().map(|v| v.files.iter().map(|f| f.conflicts.len()).sum()).unwrap_or(0)
    }

    fn decided(&self) -> usize {
        self.choices.values().map(BTreeMap::len).sum()
    }

    fn choice(&self, path: &str, id: usize) -> Option<&Resolution> {
        self.choices.get(path).and_then(|m| m.get(&id))
    }

    fn set(&mut self, path: &str, id: usize, r: Resolution) {
        self.choices.entry(path.to_owned()).or_default().insert(id, r);
        self.preview = None;
    }
}

impl StudioApp {
    /// Reload the session list (cheap: a few small JSON files in the git dir).
    pub(super) fn refresh_scene_sessions(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.scene_merge.loaded_ms < 5_000 {
            return;
        }
        self.scene_merge.loaded_ms = now;
        self.scene_merge.sessions = self.backend.studio().map(|s| s.scene_merge_sessions()).unwrap_or_default();
    }

    pub(super) fn open_scene_session(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let (view, error) = match s.scene_merge_session(&id) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        self.scene_merge.open = Some(OpenSession { id, view, error, file: 0, choices: BTreeMap::new(), editing: None, raw: None, preview: None, busy: false, confirm_discard: false });
        cx.notify();
    }

    fn scene_pick_all(&mut self, r: Resolution, group: Option<String>) {
        let Some(o) = self.scene_merge.open.as_mut() else { return };
        let Some(v) = o.view.clone() else { return };
        let Some(f) = v.files.get(o.file) else { return };
        for c in f.conflicts.iter().filter(|c| group.as_ref().is_none_or(|g| &c.group == g)) {
            o.set(&f.path, c.id, r.clone());
        }
    }

    fn scene_preview(&mut self) {
        let (Some(s), Some(o)) = (self.backend.studio(), self.scene_merge.open.as_mut()) else { return };
        match s.scene_merge_preview(&o.id, &o.choices) {
            Ok(p) => o.preview = Some(p),
            Err(e) => o.error = Some(format!("{e:#}")),
        }
    }

    fn scene_apply(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(o)) = (self.backend.studio(), self.scene_merge.open.as_mut()) else { return };
        if o.busy {
            return;
        }
        o.busy = true;
        let (id, choices) = (o.id.clone(), o.choices.clone());
        let h = self.backend.rt.spawn_blocking(move || s.scene_merge_apply(&id, &choices));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                match r {
                    Ok(commit) => {
                        app.backend.log(Level::Info, "scene-merge", format!("merge finished with your choices ({})", &commit[..8.min(commit.len())]));
                        app.scene_merge.open = None;
                    }
                    Err(e) => {
                        if let Some(o) = app.scene_merge.open.as_mut() {
                            o.busy = false;
                            o.error = Some(format!("{e:#}"));
                        }
                    }
                }
                app.refresh_scene_sessions(true);
                cx.notify();
            });
        })
        .detach();
    }

    /// Yellow strip under the top bar while merges wait for scene decisions.
    pub(super) fn scene_merge_banner(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.refresh_scene_sessions(false);
        let live: Vec<&SceneSessionSummary> = self.scene_merge.sessions.iter().collect();
        let first = live.first()?.id.clone();
        let conflicts: usize = live.iter().map(|s| s.conflicts).sum();
        let text = if live.len() == 1 {
            let s = live[0];
            format!("⚠ Merging {} into {} stopped on {} scene/prefab conflict(s){}. Your project is unchanged.", s.branch, s.target, s.conflicts, if s.stale { " (out of date)" } else { "" })
        } else {
            format!("⚠ {} merges stopped on {conflicts} scene/prefab conflict(s). Your project is unchanged.", live.len())
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(rgb(0x3a3320))
                .border_b_1()
                .border_color(rgb(WARN))
                .child(div().flex_1().text_xs().text_color(rgb(WARN)).child(text))
                .child(primary("scene-open", "Resolve scene conflicts…", WARN).on_click(cx.listener(move |this, _, _, cx| this.open_scene_session(first.clone(), cx)))),
        )
    }

    /// One clickable version of a conflict ("Keep yours" / "Keep theirs").
    #[allow(clippy::too_many_arguments)]
    fn side_card(label: &'static str, value: &str, pick: Resolution, color: u32, path: &str, id: usize, chosen: Option<&Resolution>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = chosen == Some(&pick);
        let tag = if pick == Resolution::Ours { "o" } else { "t" };
        let p = path.to_owned();
        div()
            .id(SharedString::from(format!("sm-{tag}-{path}-{id}")))
            .flex_1()
            .min_w_0()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if on { color } else { BORDER }))
            .bg(rgb(if on { PANEL2 } else { PANEL }))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(color)))
            .child(div().text_xs().text_color(rgb(color)).font_weight(gpui::FontWeight::SEMIBOLD).child(if on { format!("✔ {label}") } else { label.to_owned() }))
            .child(div().pt_1().text_sm().text_color(rgb(TEXT)).child(value.to_owned()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(o) = this.scene_merge.open.as_mut() {
                    o.set(&p, id, pick.clone());
                    o.editing = None;
                }
                cx.notify();
            }))
    }

    fn conflict_card(&self, path: &str, c: &ConflictView, o: &OpenSession, cx: &mut Context<Self>) -> gpui::Div {
        let chosen = o.choice(path, c.id).cloned();
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if chosen.is_some() { BORDER } else { WARN }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(c.property.clone()))
                    .child(chip(c.kind_label.clone(), kind_color(c.kind)))
                    .child(div().flex_1())
                    .when_some(c.base.clone(), |d, b| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("before: {b}")))),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(Self::side_card("Keep yours", &c.ours, Resolution::Ours, ACCENT, path, c.id, chosen.as_ref(), cx))
                    .child(Self::side_card("Keep theirs (the feature)", &c.theirs, Resolution::Theirs, OK, path, c.id, chosen.as_ref(), cx)),
            );
        let mut tools = div().flex().flex_wrap().gap_1();
        if let Some(Resolution::Edit(v)) = &chosen {
            tools = tools.child(chip(format!("✔ your value: {v}"), WARN));
        }
        if c.edit_value.is_some() {
            let (p, id, start) = (path.to_owned(), c.id, c.edit_value.clone().unwrap_or_default());
            tools = tools.child(button(SharedString::from(format!("sm-e-{path}-{}", c.id)), "✎ Type a value", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                let input = cx.new(|cx| {
                    let mut t = TextInput::new(cx, "value, e.g. {x: 0, y: 1, z: 0}", false);
                    t.text = start.clone();
                    t
                });
                let (p2, id2) = (p.clone(), id);
                cx.subscribe(&input, move |this: &mut Self, _, ev: &InputEvent, cx| {
                    if let InputEvent::Submit(t) = ev {
                        if let Some(o) = this.scene_merge.open.as_mut() {
                            o.set(&p2, id2, Resolution::Edit(t.trim().to_owned()));
                            o.editing = None;
                        }
                        cx.notify();
                    }
                })
                .detach();
                if let Some(o) = this.scene_merge.open.as_mut() {
                    o.editing = Some((p.clone(), id, input));
                }
                cx.notify();
            })));
        }
        let showing_raw = o.raw.as_ref().is_some_and(|(p, i)| p == path && *i == c.id);
        let (p, id) = (path.to_owned(), c.id);
        tools = tools.child(button(SharedString::from(format!("sm-r-{path}-{}", c.id)), if showing_raw { "Hide YAML" } else { "Show YAML" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(o) = this.scene_merge.open.as_mut() {
                o.raw = if o.raw.as_ref().is_some_and(|(a, b)| a == &p && *b == id) { None } else { Some((p.clone(), id)) };
            }
            cx.notify();
        })));
        card = card.child(tools);
        if let Some((p, id, input)) = &o.editing {
            if p == path && *id == c.id {
                let (p, id, inp) = (p.clone(), *id, input.clone());
                card = card.child(
                    div().flex().gap_1().items_center().child(div().flex_1().child(input.clone())).child(button(SharedString::from(format!("sm-u-{path}-{id}")), "Use this value", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        let t = inp.read(cx).text.trim().to_owned();
                        if let Some(o) = this.scene_merge.open.as_mut() {
                            if !t.is_empty() {
                                o.set(&p, id, Resolution::Edit(t));
                            }
                            o.editing = None;
                        }
                        cx.notify();
                    }))),
                );
            }
        }
        if showing_raw {
            let raw = |title: &str, lines: &[String]| {
                div()
                    .flex_1()
                    .min_w_0()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(BG))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(title.to_owned()))
                    .child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).children(if lines.is_empty() { vec!["(deleted)".to_owned()] } else { lines.to_vec() }))
            };
            card = card.child(div().flex().gap_2().child(raw("yours", &c.ours_raw)).child(raw("theirs", &c.theirs_raw)));
        }
        card
    }

    pub(super) fn scene_merge_overlay(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(o) = self.scene_merge.open.as_ref() else { return div() };
        let (total, decided) = (o.total(), o.decided());
        let stale = o.view.as_ref().is_some_and(|v| v.summary.stale);
        let summary = o.view.as_ref().map(|v| v.summary.clone());
        let all_done = total > 0 && decided >= total && !stale && !o.busy;
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_lg().text_color(rgb(TEXT)).child("Resolve scene conflicts"))
            .when_some(summary.clone(), |d, s| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} → {}", s.branch, s.target))))
            .child(chip(format!("{decided}/{total} decided"), if decided >= total && total > 0 { OK } else { WARN }))
            .when_some(summary.as_ref().filter(|s| !s.auto_resolved.is_empty()), |d, s| d.child(chip(format!("{} file(s) merged automatically", s.auto_resolved.len()), OK)))
            .child(div().flex_1())
            .child(button("sm-all-o", "Keep all yours", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.scene_pick_all(Resolution::Ours, None);
                cx.notify();
            })))
            .child(button("sm-all-t", "Keep all theirs", OK).on_click(cx.listener(|this, _, _, cx| {
                this.scene_pick_all(Resolution::Theirs, None);
                cx.notify();
            })))
            .child(button("sm-prev", "Preview result", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.scene_preview();
                cx.notify();
            })))
            .child(primary("sm-apply", if o.busy { "Applying…" } else { "✔ Apply & finish merge" }, if all_done { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if all_done {
                    this.scene_apply(cx);
                }
                cx.notify();
            })))
            .child(button("sm-discard", if o.confirm_discard { "Really discard?" } else { "Discard" }, ERR).on_click(cx.listener(|this, _, _, cx| {
                let Some(o) = this.scene_merge.open.as_mut() else { return };
                if !o.confirm_discard {
                    o.confirm_discard = true;
                } else if let Some(s) = this.backend.studio() {
                    let id = o.id.clone();
                    if let Err(e) = s.scene_merge_discard(&id) {
                        this.backend.log(Level::Error, "scene-merge", format!("{e:#}"));
                    }
                    this.scene_merge.open = None;
                    this.refresh_scene_sessions(true);
                }
                cx.notify();
            })))
            .child(button("sm-close", "✕ Close", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.scene_merge.open = None;
                cx.notify();
            })));
        let intro = div().text_xs().text_color(rgb(MUTED)).child(
            "Nothing has changed in your project yet. Everything that did not overlap was merged automatically; below are only the places where both sides changed the same thing. Click the version to keep (yours = your project, theirs = the feature), or type a value. Apply redoes the merge with your choices and commits it — Undo merge still works afterwards.",
        );
        let mut body = div().id("sm-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2();
        if let Some(e) = &o.error {
            body = body.child(div().p_2().rounded_md().border_1().border_color(rgb(ERR)).text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        if stale {
            body = body.child(div().p_2().rounded_md().border_1().border_color(rgb(WARN)).text_xs().text_color(rgb(WARN)).child("Your project or the feature changed since these conflicts were found. Discard this and merge again to get fresh choices."));
        }
        let mut files_col = div().w(px(230.)).flex_none().flex().flex_col().gap_1();
        let mut detail = div().flex_1().min_w_0().flex().flex_col().gap_2();
        if let Some(v) = o.view.clone() {
            for (ix, f) in v.files.iter().enumerate() {
                let done = o.choices.get(&f.path).map(BTreeMap::len).unwrap_or(0);
                let sel = ix == o.file;
                files_col = files_col.child(
                    div()
                        .id(("sm-file", ix as u64))
                        .p_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(if sel { PANEL2 } else { PANEL }))
                        .hover(|s| s.bg(rgb(PANEL2)))
                        .child(div().text_sm().text_color(rgb(TEXT)).child(file_name(&f.path).to_owned()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(f.path.clone()))
                        .child(chip(format!("{done}/{} decided", f.conflicts.len()), if done >= f.conflicts.len() { OK } else { WARN }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(o) = this.scene_merge.open.as_mut() {
                                o.file = ix;
                            }
                            cx.notify();
                        })),
                );
            }
            if let Some(f) = v.files.get(o.file) {
                if let Some(e) = &f.error {
                    detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("This file could not be merged structurally: {e}")));
                }
                // group by GameObject
                let mut groups: Vec<(String, Vec<&ConflictView>)> = vec![];
                for c in &f.conflicts {
                    match groups.iter_mut().find(|(g, _)| g == &c.group) {
                        Some((_, v)) => v.push(c),
                        None => groups.push((c.group.clone(), vec![c])),
                    }
                }
                for (gi, (g, cs)) in groups.into_iter().enumerate() {
                    let (g1, g2) = (g.clone(), g.clone());
                    let mut box_ = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_sm().text_color(rgb(ACCENT)).child(format!("● {g}")))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} conflict(s)", cs.len())))
                                .child(div().flex_1())
                                .child(button(("sm-go", gi as u64), "Keep yours for this object", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    this.scene_pick_all(Resolution::Ours, Some(g1.clone()));
                                    cx.notify();
                                })))
                                .child(button(("sm-gt", gi as u64), "Keep theirs for this object", OK).on_click(cx.listener(move |this, _, _, cx| {
                                    this.scene_pick_all(Resolution::Theirs, Some(g2.clone()));
                                    cx.notify();
                                }))),
                        );
                    for c in cs {
                        box_ = box_.child(self.conflict_card(&f.path, c, o, cx));
                    }
                    detail = detail.child(box_);
                }
            }
        }
        if let Some(p) = &o.preview {
            let mut pv = div().flex().flex_col().gap_1().child(section("PREVIEW — what changes in your version"));
            if p.is_empty() {
                pv = pv.child(div().text_xs().text_color(rgb(MUTED)).child("Decide every conflict of a file to preview it."));
            }
            for (path, s) in p {
                pv = pv.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — {}", file_name(path), s.headline())));
                for ch in s.changed.iter().take(40) {
                    pv = pv.child(div().pl_2().text_xs().text_color(rgb(MUTED)).child(format!("{} › {}: {} → {}", ch.object, ch.property, ch.old.clone().unwrap_or_else(|| "—".into()), ch.new.clone().unwrap_or_else(|| "—".into()))));
                }
                for a in s.added.iter().take(10) {
                    pv = pv.child(div().pl_2().text_xs().text_color(rgb(OK)).child(format!("+ {a}")));
                }
                for r in s.removed.iter().take(10) {
                    pv = pv.child(div().pl_2().text_xs().text_color(rgb(ERR)).child(format!("− {r}")));
                }
            }
            detail = detail.child(pv);
        }
        body = body.child(div().flex().gap_3().child(files_col).child(detail));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(rgba(0x000000b0))
            .occlude()
            .p_4()
            .flex()
            .child(
                div()
                    .id("scene-merge")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .occlude()
                    .child(header)
                    .child(intro)
                    .child(body),
            )
    }
}
