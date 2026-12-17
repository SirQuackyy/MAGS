//! Navigate a verified profile without selecting a scene in Unity or editing its inclusion.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Location {
    Enabled { index: usize, slot: Option<usize> },
    Excluded(usize),
    Missing,
    Ambiguous,
    Outside,
    Unchecked,
}

impl Location {
    fn find(report: Option<&Report>, active: Option<&str>) -> Self {
        let (Some(report), Some(path)) = (report, active.filter(|p| preflight::project_scene(p)))
        else {
            return Self::Unchecked;
        };
        let key = path.to_lowercase();
        if let Some(data) = &report.inventory {
            let mut matching = data
                .slots
                .iter()
                .filter(|row| row.path.to_lowercase() == key);
            let Some(row) = matching.next() else {
                return Self::Outside;
            };
            if row.path != path || matching.next().is_some() {
                return Self::Ambiguous;
            }
            if !row.found {
                return Self::Missing;
            }
            if row.guid.is_empty()
                || row.guid.bytes().all(|b| b == b'0')
                || data
                    .slots
                    .iter()
                    .any(|r| r.guid == row.guid && r.slot != row.slot)
            {
                return Self::Ambiguous;
            }
            if !row.enabled {
                return Self::Excluded(row.slot);
            }
            // Inventory::read aligned every enabled row with the independent player order.
            let index = data.slots[..row.slot].iter().filter(|r| r.enabled).count();
            return Self::Enabled {
                index,
                slot: Some(row.slot),
            };
        }
        // Older bridges know enabled rows only. Never infer a physical slot.
        let mut matches = report
            .scenes
            .iter()
            .enumerate()
            .filter(|(_, r)| r.path.to_lowercase() == key);
        match matches.next() {
            None => Self::Outside,
            Some((_, r)) if r.path != path || matches.next().is_some() => Self::Ambiguous,
            Some((_, r)) if !r.found => Self::Missing,
            Some((index, _)) => Self::Enabled { index, slot: None },
        }
    }

    fn caption(self, count: usize) -> String {
        match self {
            Self::Enabled { index, .. } => format!("Index #{index} · {count} enabled"),
            Self::Excluded(slot) => format!("Excluded · Slot {}", slot + 1),
            Self::Outside => "Outside the enabled list".into(),
            Self::Ambiguous => "Ambiguous · Check in Unity".into(),
            Self::Missing => "Missing · Check in Unity".into(),
            Self::Unchecked => "Unverified".into(),
        }
    }

    fn destination(self, picker: bool) -> Option<(bool, usize)> {
        match self {
            Self::Enabled { index, .. } => Some((false, index / PAGE_SIZE)),
            Self::Excluded(slot) if !picker => Some((true, slot / PAGE_SIZE)),
            _ => None,
        }
    }

    fn jump(
        self,
        profile: &mut Profile,
        scope: &preflight::Scope,
        visit: &order::Visit,
        active: Option<&str>,
        picker: bool,
    ) -> bool {
        let Some((all, page)) = self.destination(picker) else {
            return false;
        };
        if profile.detail != Detail::Summary
            || profile.chooser.is_some() != picker
            || profile.request.is_some()
            || profile.issue.is_some()
            || profile.review.is_some()
            || profile.scope.as_ref() != Some(scope)
            || &profile.visit != visit
            || Self::find(profile.report.as_ref(), active) != self
        {
            return false;
        }
        profile.show_detail(Detail::Scenes, page);
        profile.all_slots = all;
        true
    }
}

// When switching lists, keep the active scene in view if it was visible.
// Browsing an unrelated page deliberately does not jump to a remote active scene.
pub(super) fn counterpart(e: &Editor, report: &Report, from_all: bool) -> usize {
    let current = e.profile_check.page;
    let location = Location::find(Some(report), e.state["activeScene"].as_str());
    corresponding_page(location, current, from_all)
}

fn corresponding_page(location: Location, current: usize, from_all: bool) -> usize {
    if let Location::Enabled {
        index,
        slot: Some(slot),
    } = location
    {
        let (from, to) = if from_all {
            (slot, index)
        } else {
            (index, slot)
        };
        if current == from / PAGE_SIZE {
            return to / PAGE_SIZE;
        }
    }
    0
}

pub(super) fn summary(
    e: &Editor,
    report: Option<&Report>,
    active: Option<&str>,
    picker: bool,
    cx: &mut Context<StudioApp>,
) -> Div {
    let location = Location::find(report, active);
    let field = field(
        "Scene inclusion",
        location.caption(report.map_or(0, |r| r.scenes.len())),
        0xd5dce8,
    );
    let p = &e.profile_check;
    let Some(expected) = p.scope.clone().filter(|_| {
        location.destination(picker).is_some()
            && p.request.is_none()
            && p.issue.is_none()
            && p.review.is_none()
    }) else {
        return field;
    };
    let visit = p.visit.clone();
    let button = measured(
        e,
        "build-show-active",
        choice("build-show-active", "Show in list", false),
    )
    .on_click(cx.listener(move |s, _, w, cx| {
        if !w.is_window_active()
            || cx.active_window() != Some(w.window_handle())
            || !s.owns_build_card(Some(&expected.root), picker, w)
            || s.editor.busy
            || s.editor.capture
            || s.editor.drag.is_some()
            || s.editor.camera_drag.is_some()
            || s.current_profile_scope().as_ref() != Some(&expected)
        {
            return;
        }
        let e = &mut s.editor;
        if location.jump(
            &mut e.profile_check,
            &expected,
            &visit,
            e.state["activeScene"].as_str(),
            picker,
        ) {
            cx.notify();
        }
    }));
    row()
        .flex_wrap()
        .child(field.flex_1().min_w(px(210.)))
        .child(button)
}

#[cfg(test)]
mod tests;
