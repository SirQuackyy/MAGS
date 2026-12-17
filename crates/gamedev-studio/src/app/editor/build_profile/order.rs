//! One reviewed swap or inclusion change. Unity owns the scene list. Never
//! replace the list from a cached desktop array or edit a build settings file.
use super::*;
use anyhow::Context as _;
pub(super) mod inventory;
mod slots;
pub(super) use slots::{list as slots_list, toggle as slots_toggle};
#[cfg(debug_assertions)]
mod replay;
pub(super) fn fixture(_app: &StudioApp) -> bool {
    #[cfg(debug_assertions)]
    if let Some(p) = &_app.editor.lab {
        return _app.backend.studio().is_none()
            && p.join(".mags-order-peer").is_file()
            && p.join(".mags-disposable").is_file()
            && !p.join("ProjectSettings").exists()
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("build-order");
    }
    false
}

#[derive(Default, Debug, Clone)]
pub(super) struct Visit(Arc<()>);
impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Visit {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Swap {
        before: Vec<String>,
        disabled: usize,
        from: usize,
        to: usize,
        expected_slots: Option<Vec<inventory::Slot>>,
    },
    Inclusion(inventory::Inclusion),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::editor) struct Order {
    scope: preflight::Scope,
    stamp: String,
    visit: Visit,
    change: Change,
}

impl Order {
    fn new(
        scope: &preflight::Scope,
        r: &Report,
        from: usize,
        to: usize,
        visit: &Visit,
    ) -> Option<Self> {
        if from.abs_diff(to) != 1
            || from.max(to) >= r.scenes.len()
            || r.scenes
                .iter()
                .any(|s| !s.found || s.dirty || !s.path.starts_with("Assets/"))
        {
            return None;
        }
        let before: Vec<_> = r.scenes.iter().map(|s| s.path.clone()).collect();
        if before
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != before.len()
        {
            return None;
        }
        let expected_slots = if let Some(inventory) = &r.inventory {
            inventory.stamp.as_ref()?;
            let mut expected = inventory.slots.clone();
            let index = |i| {
                inventory
                    .slots
                    .iter()
                    .filter(|s| s.enabled)
                    .nth(i)
                    .map(|s| s.slot)
            };
            let a = index(from)?;
            let b = index(to)?;
            expected.swap(a, b);
            expected[a].slot = a;
            expected[b].slot = b;
            Some(expected)
        } else {
            None
        };
        Some(Self {
            scope: scope.clone(),
            stamp: r.stamp.clone()?,
            visit: visit.clone(),
            change: Change::Swap {
                before,
                disabled: r.disabled,
                from,
                to,
                expected_slots,
            },
        })
    }

    fn inclusion(scope: &preflight::Scope, r: &Report, slot: usize, visit: &Visit) -> Option<Self> {
        Some(Self {
            scope: scope.clone(),
            stamp: r.inventory.as_ref()?.stamp.clone()?,
            visit: visit.clone(),
            change: Change::Inclusion(inventory::Inclusion::new(r, slot)?),
        })
    }

    fn view(&self) -> (bool, usize, usize) {
        match &self.change {
            Change::Swap { from, to, .. } => (false, *from / PAGE_SIZE, *to / PAGE_SIZE),
            Change::Inclusion(plan) => (true, plan.slot / PAGE_SIZE, plan.slot / PAGE_SIZE),
        }
    }

    fn current(&self, p: &Profile) -> bool {
        let (all, page, _) = self.view();
        if p.scope.as_ref() != Some(&self.scope)
            || p.visit != self.visit
            || p.all_slots != all
            || p.page != page
            || p.detail != Detail::Scenes
            || p.request.is_some()
        {
            return false;
        }
        let Some(r) = p.report.as_ref() else {
            return false;
        };
        let fresh = match &self.change {
            Change::Swap { from, to, .. } => Self::new(&self.scope, r, *from, *to, &p.visit),
            Change::Inclusion(plan) => Self::inclusion(&self.scope, r, plan.slot, &p.visit),
        };
        fresh.as_ref() == Some(self)
    }

    fn accepts(&self, app: &StudioApp, window: &Window) -> bool {
        let e = &app.editor;
        app.owns_build_card(Some(&self.scope.root), false, window)
            && window.is_window_active()
            && ((e.lab.is_none() && app.backend.studio().is_some()) || fixture(app))
            && !e.busy
            && e.drag.is_none()
            && e.camera_drag.is_none()
            && !e.capture
            && e.state["dirty"] == false
            && !e.save_unconfirmed
            && app.current_profile_scope().as_ref() == Some(&self.scope)
            && self.current(&e.profile_check)
    }

    fn receipt_stamp<'a>(&self, r: &'a Report) -> Option<&'a str> {
        match &self.change {
            Change::Swap { .. } => r.stamp.as_deref(),
            Change::Inclusion(_) => r.inventory.as_ref()?.stamp.as_deref(),
        }
    }

    fn verify(&self, v: &Value) -> Option<Report> {
        let report = preflight::parse(v, &self.scope)?;
        if self.receipt_stamp(&report)? == self.stamp {
            return None;
        }
        let exact = match &self.change {
            Change::Swap {
                before,
                disabled,
                from,
                to,
                expected_slots,
            } => {
                let mut expected = before.clone();
                expected.swap(*from, *to);
                *disabled == report.disabled
                    && report.scenes.iter().all(|s| s.found && !s.dirty)
                    && report.scenes.iter().map(|s| &s.path).eq(expected.iter())
                    && expected_slots.as_ref().is_none_or(|expected| {
                        report
                            .inventory
                            .as_ref()
                            .is_some_and(|i| i.stamp.is_some() && &i.slots == expected)
                    })
            }
            Change::Inclusion(plan) => plan.matches(&report),
        };
        exact.then_some(report)
    }

    fn args(&self) -> Value {
        let target = self.scope.target.id();
        match &self.change {
            Change::Swap { from, to, .. } => {
                json!({"target":target,"stamp":self.stamp,"from":from,"to":to})
            }
            Change::Inclusion(plan) => plan.args(target, &self.stamp),
        }
    }

    pub(in crate::app::editor) async fn apply(
        &self,
        session: &EditorSession,
        start: Instant,
    ) -> Result<Value> {
        ensure!(
            start.elapsed() < Duration::from_secs(2)
                && session.epoch.as_deref() == Some(&self.scope.epoch)
                && session.supports("build_preflight")
                && session.supports("build_scene_order"),
            "Scene review expired. Recheck in Unity."
        );
        let receipt = session.request("build_scene_order", self.args()).await?;
        let first = self
            .verify(&receipt)
            .context("Scene list changed. Recheck in Unity.")?;
        let fresh = session
            .request("build_preflight", json!({"target":self.scope.target.id()}))
            .await?;
        session.validate()?;
        ensure!(
            self.verify(&fresh)
                .is_some_and(|r| self.receipt_stamp(&r) == self.receipt_stamp(&first)),
            "The scene list changed after applying. Check Unity."
        );
        Ok(fresh)
    }
}

impl Editor {
    pub(in crate::app::editor) fn finish_order(&mut self, order: &Order, result: Result<Value>) {
        let p = &mut self.profile_check;
        if p.scope.as_ref() != Some(&order.scope)
            || p.report.as_ref().and_then(|r| order.receipt_stamp(r)) != Some(order.stamp.as_str())
        {
            self.message = "Build profile changed. Check the scene list in Unity.".into();
            return;
        }
        let current = order.current(p);
        p.review = None;
        p.visit = Visit::default();
        p.report = result.as_ref().ok().and_then(|v| order.verify(v));
        if p.report.is_some() {
            if current {
                p.page = order.view().2;
            }
            p.notice = Some(if order.view().0 {
                "Scene inclusion verified in Unity."
            } else {
                "Shared scene order verified in Unity."
            });
            self.message = "Build scene list updated. No build started.".into();
        } else {
            p.notice = None;
            p.issue = Some(preflight::Issue::Unconfirmed);
            self.message =
                "Scene list unconfirmed. Recheck in Unity before changing it again.".into();
            if result.is_err_and(|e| e.to_string().contains("timed out")) {
                self.connected = false;
            }
        }
    }
}

pub(super) fn controls(e: &Editor, r: &Report, i: usize, cx: &mut Context<StudioApp>) -> Div {
    let Some(scope) = &e.profile_check.scope else {
        return div();
    };
    let mut buttons = row();
    for (to, caption, tooltip) in [
        (i.checked_sub(1), "↑", "Move earlier"),
        (Some(i + 1), "↓", "Move later"),
    ] {
        let Some(order) = to.and_then(|j| Order::new(scope, r, i, j, &e.profile_check.visit))
        else {
            continue;
        };
        let button = div()
            .id(("scene-move", i * 2 + usize::from(to.is_some_and(|j| j > i))))
            .px_2()
            .rounded_sm()
            .bg(rgb(0x303744))
            .hover(|d| d.bg(rgb(0x3b5081)))
            .cursor_pointer()
            .tooltip(crate::app::perf::tip(tooltip))
            .child(caption)
            .on_click(cx.listener(move |app, _, w, cx| {
                if cx.active_window() == Some(w.window_handle())
                    && order.accepts(app, w)
                    && app.editor.profile_check.review.is_none()
                {
                    app.editor.profile_check.review = Some(order.clone());
                    app.editor.profile_check.notice = None;
                    cx.notify();
                }
            }));
        let button = if i == 0 {
            measured(e, "order-first", button)
        } else {
            button
        };
        buttons = buttons.child(button);
    }
    buttons
}

pub(super) fn review(e: &Editor, plan: &Order, cx: &mut Context<StudioApp>) -> Div {
    let order = plan.clone();
    let Change::Swap {
        from,
        to,
        before,
        disabled,
        ..
    } = &plan.change
    else {
        return slots::review(e, plan, cx);
    };
    let a = (*from).min(*to);
    let b = a + 1;
    let impact = match *disabled {
        0 => "No disabled scenes".to_owned(),
        1 => "1 disabled scene stays in place".to_owned(),
        n => format!("{n} disabled scenes stay in place"),
    };
    let mut card = div()
        .p_2()
        .rounded_md()
        .bg(rgb(0x161c26))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Review shared Unity scene order"),
        )
        .child(label(impact));
    for (new, old) in [(a, b), (b, a)] {
        let path = before[old].clone();
        let role = if new == 0 { "Entry" } else { "Scene" };
        card = card.child(
            row()
                .id(("review-scene", new))
                .tooltip(crate::app::perf::tip(path.clone()))
                .child(
                    label(format!("{role}  #{old} → #{new}"))
                        .w(px(112.))
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(0xa6c3ff))
                        .child(path.trim_start_matches("Assets/").to_owned()),
                ),
        );
    }
    actions(e, order, card, "Apply order in Unity", cx)
}

fn actions(
    e: &Editor,
    order: Order,
    card: Div,
    apply: &'static str,
    cx: &mut Context<StudioApp>,
) -> Div {
    let cancel = order.clone();
    card.child(label("Affects every profile that uses the shared list."))
        .child(
            row()
                .child(
                    measured(e, "order-cancel", choice("order-cancel", "Cancel", false)).on_click(
                        cx.listener(move |s, _, w, cx| {
                            if w.is_window_active()
                                && cx.active_window() == Some(w.window_handle())
                                && s.editor.profile_check.review.as_ref() == Some(&cancel)
                            {
                                let p = &mut s.editor.profile_check;
                                p.review = None;
                                p.visit = Visit::default();
                                cx.notify();
                            }
                        }),
                    ),
                )
                .child(
                    measured(e, "order-apply", choice("order-apply", apply, true)).on_click(
                        cx.listener(move |s, _, w, cx| {
                            if cx.active_window() == Some(w.window_handle())
                                && order.accepts(s, w)
                                && s.editor.profile_check.review.as_ref() == Some(&order)
                            {
                                s.editor.profile_check.review = None;
                                s.editor.send(Operation::BuildOrder(order.clone()));
                                cx.notify();
                            }
                        }),
                    ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_order_verifies_every_slot_and_preserves_disabled_count() {
        let scope = preflight::test_scope();
        let mut data = json!({"schema":1,"epoch":"first","target":"webgl","module":true,"host":true,
            "orderStamp":"a".repeat(64),"disabled":2,"scenes":[
            {"index":0,"path":"Assets/A.unity","found":true,"dirty":false},
            {"index":1,"path":"Assets/B.unity","found":true,"dirty":false},
            {"index":2,"path":"Assets/C.unity","found":true,"dirty":false}]});
        let r = preflight::parse(&data, &scope).unwrap();
        let visit = Visit::default();
        assert!(Order::new(&scope, &r, 0, 2, &visit).is_none());
        assert!(Order::new(&scope, &r, 2, 3, &visit).is_none());
        let plan = Order::new(&scope, &r, 1, 0, &visit).unwrap();
        assert!(plan.verify(&data).is_none());
        data["scenes"][0]["path"] = json!("Assets/B.unity");
        data["scenes"][1]["path"] = json!("Assets/A.unity");
        assert!(plan.verify(&data).is_none());
        data["orderStamp"] = json!("b".repeat(64));
        assert!(plan.verify(&data).is_some());
        for (field, value) in [
            ("target", json!("android")),
            ("disabled", json!(3)),
            ("orderStamp", Value::Null),
        ] {
            let mut bad = data.clone();
            bad[field] = value;
            assert!(plan.verify(&bad).is_none());
        }
        data["scenes"][2]["dirty"] = json!(true);
        assert!(plan.verify(&data).is_none());
        data["scenes"][2]["dirty"] = json!(false);
        data["scenes"][2]["path"] = json!("Assets/Z.unity");
        assert!(plan.verify(&data).is_none());
    }
}
