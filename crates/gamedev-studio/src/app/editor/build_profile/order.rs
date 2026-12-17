//! One adjacent, reviewed swap. Unity owns the ordered scene list. Never
//! replace the list from a cached desktop array or edit a build settings file.
use super::*;
use anyhow::Context as _;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::editor) struct Order {
    scope: preflight::Scope,
    stamp: String,
    before: Vec<String>,
    disabled: usize,
    from: usize,
    to: usize,
}

impl Order {
    fn new(scope: &preflight::Scope, r: &Report, from: usize, to: usize) -> Option<Self> {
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
        Some(Self {
            scope: scope.clone(),
            stamp: r.stamp.clone()?,
            before,
            disabled: r.disabled,
            from,
            to,
        })
    }
    fn accepts(&self, app: &StudioApp, window: &Window) -> bool {
        let e = &app.editor;
        app.owns_build_card(Some(&self.scope.root), false, window)
            && window.is_window_active()
            && ((e.lab.is_none() && app.backend.studio().is_some()) || fixture(app))
            && !e.busy
            && e.drag.is_none()
            && e.state["dirty"] == false
            && !e.save_unconfirmed
            && app.current_profile_scope().as_ref() == Some(&self.scope)
            && e.profile_check.scope.as_ref() == Some(&self.scope)
            && e.profile_check.detail == Detail::Scenes
            && e.profile_check.request.is_none()
            && e.profile_check
                .report
                .as_ref()
                .and_then(|r| Self::new(&self.scope, r, self.from, self.to))
                .as_ref()
                == Some(self)
    }
    fn verify(&self, v: &Value) -> Option<Report> {
        let report = preflight::parse(v, &self.scope)?;
        let mut expected = self.before.clone();
        expected.swap(self.from, self.to);
        (report.stamp.as_ref()? != &self.stamp
            && self.disabled == report.disabled
            && report.scenes.iter().all(|s| s.found && !s.dirty)
            && report.scenes.iter().map(|s| &s.path).eq(expected.iter()))
        .then_some(report)
    }
    pub(in crate::app::editor) async fn apply(
        &self,
        session: &EditorSession,
        start: Instant,
    ) -> Result<Value> {
        ensure!(
            start.elapsed() < Duration::from_secs(2)
                && session.epoch.as_deref() == Some(&self.scope.epoch),
            "Scene order review expired. Recheck in Unity."
        );
        let receipt = session
            .request(
                "build_scene_order",
                json!({"target":self.scope.target.id(),
            "stamp":self.stamp,"from":self.from,"to":self.to}),
            )
            .await?;
        let first = self
            .verify(&receipt)
            .context("Scene list changed. Recheck in Unity.")?;
        let fresh = session
            .request("build_preflight", json!({"target":self.scope.target.id()}))
            .await?;
        ensure!(
            self.verify(&fresh).is_some_and(|r| r.stamp == first.stamp),
            "Scene order changed after applying. Check Unity."
        );
        Ok(fresh)
    }
}

impl Editor {
    pub(in crate::app::editor) fn finish_order(&mut self, order: &Order, result: Result<Value>) {
        let report = result.as_ref().ok().and_then(|v| order.verify(v));
        let p = &mut self.profile_check;
        if p.scope.as_ref() != Some(&order.scope)
            || p.report.as_ref().and_then(|r| r.stamp.as_ref()) != Some(&order.stamp)
        {
            self.message = "Build profile changed. Check the scene list in Unity.".into();
            return;
        }
        p.review = None;
        p.report = report;
        if p.report.is_some() {
            p.page = order.to / PAGE_SIZE;
            p.notice = Some("Shared scene order verified in Unity.");
            self.message = "Build scene order updated. No build started.".into();
        } else {
            p.issue = Some(preflight::Issue::Changed);
            self.message =
                "Scene order unconfirmed. Recheck in Unity before changing it again.".into();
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
        let Some(order) = to.and_then(|j| Order::new(scope, r, i, j)) else {
            continue;
        };
        let button = div()
            .id(("scene-move", i * 2 + usize::from(order.to > i)))
            .px_2()
            .rounded_sm()
            .bg(rgb(0x303744))
            .hover(|d| d.bg(rgb(0x3b5081)))
            .cursor_pointer()
            .tooltip(crate::app::perf::tip(tooltip))
            .child(caption)
            .on_click(cx.listener(move |app, _, w, cx| {
                if order.accepts(app, w) && app.editor.profile_check.review.is_none() {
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
    let a = plan.from.min(plan.to);
    let b = a + 1;
    let impact = match plan.disabled {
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
        let path = plan.before[old].clone();
        let role = if new == 0 { "Entry" } else { "Scene" };
        card = card.child(
            row()
                .id(("review-scene", new))
                .tooltip(crate::app::perf::tip(path.clone()))
                .child(label(format!("{role}  #{old} → #{new}")).w(px(112.)).flex_none())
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
    card.child(label("Affects every profile that uses the shared list."))
        .child(
            row()
                .child(
                    measured(e, "order-cancel", choice("order-cancel", "Cancel", false)).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.editor.profile_check.review = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    measured(
                        e,
                        "order-apply",
                        choice("order-apply", "Apply order in Unity", true),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if order.accepts(s, w)
                            && s.editor.profile_check.review.as_ref() == Some(&order)
                        {
                            s.editor.profile_check.review = None;
                            s.editor.send(Operation::BuildOrder(order.clone()));
                            cx.notify();
                        }
                    })),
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
        assert!(Order::new(&scope, &r, 0, 2).is_none());
        assert!(Order::new(&scope, &r, 2, 3).is_none());
        let plan = Order::new(&scope, &r, 1, 0).unwrap();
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
