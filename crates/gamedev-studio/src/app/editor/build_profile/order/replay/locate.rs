//! Independent acceptance expectations for the off-page physical slot fixture.
use super::*;

pub(super) const STEPS: &[&str] = &[
    "check-player",
    "build-show-active",
    "order-active-slot",
    "order-cancel",
    "order-active-slot",
    "order-apply",
    "build-summary",
    "build-show-active",
    "build-all-scenes",
    "order-active-slot",
    "order-apply",
    "build-summary",
    "finish",
];

const PATHS: [&str; 7] = [
    "Assets/Start.unity",
    "Assets/Off.unity",
    "Assets/Other/North Pier.unity",
    "Assets/Storage.unity",
    "Assets/Other.unity",
    "Assets/North Pier.unity",
    "Assets/Harbour.unity",
];

pub(super) fn snapshot(p: &Profile, index: usize) -> bool {
    let all = matches!(index, 2..=6 | 9..=11);
    let summary = matches!(index, 0 | 1 | 7 | 12);
    if index >= STEPS.len()
        || p.all_slots != all
        || p.page != usize::from(all)
        || p.detail
            != if summary {
                Detail::Summary
            } else {
                Detail::Scenes
            }
        || p.review.is_some() != matches!(index, 3 | 5 | 10)
        || p.issue.is_some()
    {
        return false;
    }
    if index == 0 {
        return p.report.is_none();
    }
    let included = matches!(index, 6..=10);
    let Some(r) = &p.report else { return false };
    let Some(data) = &r.inventory else {
        return false;
    };
    r.disabled == if included { 3 } else { 4 }
        && data.slots.len() == PATHS.len()
        && data.stamp == Some((if included { "d" } else { "c" }).repeat(64))
        && data.slots.iter().enumerate().all(|(i, slot)| {
            slot.slot == i
                && slot.path == PATHS[i]
                && slot.found
                && !slot.dirty
                && slot.enabled == (matches!(i, 0 | 2 | 6) || (i == 5 && included))
                && slot.guid == format!("{:032x}", i + 1)
        })
        && r.scenes.iter().position(|s| s.path == PATHS[5]) == included.then_some(2)
        && (!matches!(index, 6 | 11 | 12) || p.notice == Some("Scene inclusion verified in Unity."))
        && p.review.as_ref().is_none_or(|order| {
            order.current(p) && matches!(&order.change, Change::Inclusion(edit) if edit.slot==5)
        })
}

pub(super) fn trace(p: &Profile, index: usize) {
    if !matches!(index, 2 | 8 | 9 | 12) {
        return;
    }
    // The caller just proved the complete inventory and the original window ownership.
    let Some(r) = &p.report else { return };
    let Some(data) = &r.inventory else { return };
    println!(
        "MAGS_ORDER_LOCATION {}",
        json!({
            "step":index,"allSlots":p.all_slots,"page":p.page,
            "slot":data.slots.iter().position(|s|s.path==PATHS[5]),
            "index":r.scenes.iter().position(|s|s.path==PATHS[5]),
            "summary":p.detail==Detail::Summary,
        })
    );
}
