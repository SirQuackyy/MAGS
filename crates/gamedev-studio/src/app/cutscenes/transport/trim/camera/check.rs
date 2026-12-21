//! Reuse the disconnected trim input driver. Additionally require a dedicated
//! marker on every step, including the one explicit script-only save.
use super::*;

pub(in crate::app::cutscenes::transport::trim) const STEPS: &[(&str, &str, usize)] = &[
    ("open", "", 8),
    ("seek", "", 0),
    ("insert", "", 9),
    ("x-plus", "", 14),
    ("y-minus", "", 15),
    ("z-plus", "", 18),
    ("retime", "right", 0),
    ("undo", "ctrl-z", 0),
    ("redo", "ctrl-shift-z", 0),
    ("last", "down", 0),
    ("middle", "up", 0),
    ("remove", "", 12),
    ("undo-remove", "ctrl-z", 0),
    ("preview", "-", 0),
    ("save", "", 19),
    ("reopen", "", 8),
    ("reset", "", 11),
    ("discard", "escape", 0),
    ("finish", "-", 0),
];

pub(in crate::app::cutscenes::transport::trim) fn observe(
    app: &StudioApp,
    scene: bool,
    step: &str,
    key: &str,
    slot: usize,
) -> Option<gpui::Point<Pixels>> {
    let t = &app.cutscene_ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    if !root.join(".mags-camera-test").is_file()
        || rel != "Design/cutscenes/pier-lights.toml"
        || t.shot() != 0
        || plan.shots.first()?.id != "approach"
    {
        return None;
    }
    let d = t.draft.as_ref();
    let c = d.and_then(Draft::camera);
    let position = if !key.is_empty() {
        point(px(0.), px(0.))
    } else if step == "seek" {
        let b = c?.ruler.get()?;
        point(b.center().x, b.origin.y + px(8.))
    } else {
        t.targets[slot].get()?.center()
    };
    println!(
        "MAGS_CAMERA {}",
        serde_json::json!({
            "before":step, "scene":scene, "busy":app.cutscene_ui.busy.is_some(),
            "active":d.is_some(), "stale":d.map(|d|d.stale), "dirty":c.map(|c|c.modified(&c.frame)),
            "custom":c.map(|c|c.frame.custom), "selected":c.map(|c|c.frame.selected),
            "cursor":c.map(|c|c.frame.cursor), "duration":c.map(|c|c.duration),
            "keys":c.map(|c|&c.frame.keys), "undo":c.map(|c|c.undo.len()), "redo":c.map(|c|c.redo.len()),
            "curve":c.map(|c|c.frame.interpolation.name()),
            "planCurve":plan.shots[0].camera_interpolation.name(),
            "sample":c.map(|c|c.frame.sample(0.5*c.frame.keys.last().unwrap().t)),
            "notice":t.notice, "palette":app.palette_open, "planKeys":plan.shots[0].camera.keys
        })
    );
    Some(position)
}

pub(in crate::app::cutscenes::transport::trim) fn lane_editor(
    c: &Session,
) -> Option<serde_json::Value> {
    let f = &c.frame;
    let key = f.keys.get(f.selected)?;
    Some(serde_json::json!({
        "shot":c.index,"index":f.selected,"cursor":f.cursor,"offset":key.offset,
        "undo":c.undo.len(),"redo":c.redo.len(),"dirty":c.modified(f),"custom":f.custom,
        "review":c.review.is_some() || f.imported.is_some() || c.read_watch.is_some(),
        "exact":c.exact.is_some(),"drag":c.drag.is_some()
    }))
}
