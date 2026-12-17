//! Inclusion is a separate review mode. Physical slot numbers stay fixed
//! while Unity renumbers the enabled build indices after a single toggle.
use super::*;

fn show(
    e: &Editor,
    id: &'static str,
    caption: &'static str,
    all: bool,
    page: usize,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let owner = e.profile_check.visit.clone();
    let scope = e.profile_check.scope.clone();
    measured(e, id, choice(id, caption, false)).on_click(cx.listener(move |s, _, w, cx| {
        let Some(scope) = &scope else { return };
        if !w.is_window_active()
            || cx.active_window() != Some(w.window_handle())
            || !s.owns_build_card(Some(&scope.root), false, w)
            || s.editor.busy
            || s.current_profile_scope().as_ref() != Some(scope)
        {
            return;
        }
        let p = &mut s.editor.profile_check;
        if p.visit != owner
            || p.detail != Detail::Scenes
            || p.scope.as_ref() != Some(scope)
            || p.request.is_some()
            || p.review.is_some()
        {
            return;
        }
        p.show_detail(Detail::Scenes, page);
        p.all_slots = all;
        cx.notify();
    }))
}

pub(in crate::app::editor::build_profile) fn list(
    e: &Editor,
    r: &Report,
    active: Option<&str>,
    writable: bool,
    cx: &mut Context<StudioApp>,
) -> Option<Div> {
    let data = r.inventory.as_ref()?;
    let p = &e.profile_check;
    let scope = p.scope.as_ref()?;
    if !p.all_slots {
        return None;
    }
    let mut header = row()
        .child(label(format!(
            "{} enabled  ·  {} disabled",
            r.scenes.len(),
            r.disabled
        )))
        .child(div().flex_1());
    if p.review.is_none() {
        header = header.child(show(
            e,
            "build-enabled-only",
            "Build order",
            false,
            locate::counterpart(e, r, true),
            cx,
        ));
    }
    let mut list = div().flex().flex_col().gap_1().child(header);
    if let Some(notice) = p.notice {
        list = list.child(label(notice));
    }
    let ready = writable
        && !e.busy
        && !e.capture
        && e.drag.is_none()
        && e.camera_drag.is_none()
        && !e.save_unconfirmed
        && e.state["dirty"] == false
        && p.request.is_none()
        && data.stamp.is_some();
    if let Some(plan) = p.review.as_ref().filter(|plan| ready && plan.current(p)) {
        return Some(list.child(review(e, plan, cx)));
    } else if let Some(reason) = data.reason {
        list = list.child(label(reason));
    } else if !ready {
        list = list.child(label(
            "Read only · Attach a clean, idle local Editor to change inclusion.",
        ));
    } else {
        list = list.child(label("Slots stay fixed. #0 is the entry scene."));
    }
    let last = data.slots.len().saturating_sub(1) / PAGE_SIZE;
    let page = p.page.min(last);
    let first = page * PAGE_SIZE;
    let mut build_index = data.slots[..first].iter().filter(|s| s.enabled).count();
    for slot in data.slots.iter().skip(first).take(PAGE_SIZE) {
        let status = if slot.enabled {
            let index = build_index;
            build_index += 1;
            format!("#{index}")
        } else {
            "Out".to_owned()
        };
        let path = if slot.path.is_empty() {
            "Unresolved scene"
        } else {
            &slot.path
        };
        let name = path.trim_start_matches("Assets/");
        let mut line = row()
            .id(("scene-slot", slot.slot))
            .h(px(28.))
            .flex_none()
            .tooltip(crate::app::perf::tip(path.to_owned()))
            .child(
                label(format!("Slot {}", slot.slot + 1))
                    .w(px(56.))
                    .flex_none(),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(34.))
                    .text_color(rgb(if slot.enabled { 0x9fbfff } else { 0xadb6c4 }))
                    .child(status),
            )
            .child(div().min_w_0().flex_1().truncate().child(name.to_owned()));
        if !slot.found || slot.dirty {
            line = line
                .child(label(if slot.dirty { "Unsaved" } else { "Missing" }).text_color(rgb(WARN)));
        } else if active == Some(path) {
            line = line.child(label("Active"));
        }
        if ready && p.review.is_none() {
            if let Some(plan) = Order::inclusion(scope, r, slot.slot, &p.visit) {
                let button = div()
                    .id(("scene-include", slot.slot))
                    .px_2()
                    .rounded_sm()
                    .flex_none()
                    .bg(rgb(0x303744))
                    .hover(|d| d.bg(rgb(0x3b5081)))
                    .cursor_pointer()
                    .child(if slot.enabled {
                        "Exclude…"
                    } else {
                        "Include…"
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if cx.active_window() == Some(w.window_handle())
                            && plan.accepts(s, w)
                            && s.editor.profile_check.review.is_none()
                        {
                            s.editor.profile_check.review = Some(plan.clone());
                            s.editor.profile_check.notice = None;
                            cx.notify();
                        }
                    }));
                let button = if slot.slot == 1 {
                    measured(e, "order-second-slot", button)
                } else if active == Some(path) {
                    measured(e, "order-active-slot", button)
                } else {
                    button
                };
                line = line.child(button);
            } else if slot.enabled && r.scenes.len() == 1 {
                line = line.child(label("Last enabled"));
            }
        }
        list = list.child(line);
    }
    if last > 0 {
        let mut nav = row().child(label(format!("Page {} / {}", page + 1, last + 1)));
        if page > 0 {
            nav = nav.child(show(e, "all-scenes-prev", "Previous", true, page - 1, cx));
        }
        if page < last {
            nav = nav.child(show(e, "all-scenes-next", "Next", true, page + 1, cx));
        }
        list = list.child(nav);
    }
    Some(list)
}

pub(in crate::app::editor::build_profile) fn toggle(
    e: &Editor,
    r: &Report,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    show(
        e,
        "build-all-scenes",
        "All slots",
        true,
        locate::counterpart(e, r, false),
        cx,
    )
}

pub(super) fn review(e: &Editor, plan: &Order, cx: &mut Context<StudioApp>) -> Div {
    let Change::Inclusion(edit) = &plan.change else {
        return div();
    };
    let slot = &edit.before[edit.slot];
    let (impact, entry) = edit.impact();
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
                .child("Review shared scene inclusion"),
        )
        .child(field("Scene", slot.path.clone(), 0xa6c3ff))
        .child(label(format!("Slot {}  ·  {impact}", slot.slot + 1)));
    if let Some(path) = entry {
        card = card.child(field("New entry", path.to_owned(), WARN));
    }
    actions(
        e,
        plan.clone(),
        card,
        if slot.enabled {
            "Exclude in Unity"
        } else {
            "Include in Unity"
        },
        cx,
    )
}
