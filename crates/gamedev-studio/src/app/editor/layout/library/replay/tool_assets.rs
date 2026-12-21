//! Real GPUI input on the existing disconnected layout lab. Two processes,
//! two distinct tool pages and no real project, Editor or provider.
use super::*;
use guard::Target;
use moves::Move;

pub(super) const COLUMN_SAVE: &[&str] = &[
    "ctrl-shift-alt-j",
    "tool-assets-toggle",
    "ctrl-shift-alt-j",
    "ctrl-shift-c",
    "ctrl-f",
    "ctrl-shift-alt-j",
    "asset-query",
    "escape",
    "ctrl-5",
    "column-narrow",
    "column-wide",
    "tool-column-toggle",
    "ctrl-shift-alt-j",
    "ctrl-k",
    "layouts",
    "enter",
    "draft",
    "enter",
    "finish",
];
pub(super) const COLUMN_REOPEN: &[&str] = &[
    "ctrl-5",
    "ctrl-shift-c",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "up",
    "up-to-keep-tab",
    "up",
    "up",
    "escape",
    "escape",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "down",
    "down",
    "down",
    "down",
    "down",
    "enter",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "enter",
    "tool-column-toggle",
    "ctrl-k",
    "layouts",
    "enter",
    "enter",
    "finish",
];

pub(super) const SAVE: &[&str] = &[
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "up",
    "up-to-keep-tab",
    "up",
    "escape",
    "escape",
    "tool-assets-toggle",
    "ctrl-shift-c",
    "ctrl-f",
    "asset-query",
    "escape",
    "ctrl-5",
    "ctrl-k",
    "layouts",
    "enter",
    "draft",
    "enter",
    "finish",
];
pub(super) const REOPEN: &[&str] = &[
    "ctrl-5",
    "ctrl-shift-c",
    "tool-assets-toggle",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "up",
    "up",
    "up-to-keep-tab",
    "up",
    "enter",
    "ctrl-k",
    "layouts",
    "enter",
    "tab",
    "end",
    "enter",
    "ctrl-k",
    "layouts",
    "enter",
    "enter",
    "finish",
];

pub(super) fn expected(phase: &str, i: usize) -> Option<Target> {
    use Group::{GamePreview, Hierarchy, ScenePreview};
    use Target::*;
    Some(match (phase, i) {
        ("tools-save", 0 | 10..=12 | 15 | 16 | 21) | ("tools-reopen", 0..=3 | 13 | 19 | 23) => Main,
        ("tools-column-save", 0..=4 | 8..=13 | 18)
        | ("tools-column-reopen", 0..=2 | 13 | 23 | 29 | 30 | 34) => Main,
        ("tools-column-save", 5..=7) => Filter,
        ("tools-column-save", 14 | 15)
        | ("tools-column-reopen", 3 | 4 | 14 | 15 | 24 | 25 | 31 | 32) => Palette,
        ("tools-column-save", 16 | 17) | ("tools-column-reopen", 5 | 12 | 16 | 26 | 33) => Name,
        ("tools-column-reopen", 6 | 17 | 27) => Menu(Move::Window(Hierarchy, true)),
        ("tools-column-reopen", 7) => Menu(Move::Window(GamePreview, true)),
        ("tools-column-reopen", 8) => Menu(Move::Window(ScenePreview, true)),
        ("tools-column-reopen", 9) => Menu(Move::KeepTab(Tab::Materials, true)),
        ("tools-column-reopen", 10) => Menu(Move::ToolAssets(false)),
        ("tools-column-reopen", 11) => Menu(Move::ToolColumn(false)),
        ("tools-column-reopen", 18) => Menu(Move::Window(Group::Inspector, true)),
        ("tools-column-reopen", 19) => Menu(Move::Window(Group::Assets, true)),
        ("tools-column-reopen", 20) => Menu(Move::Tool(true)),
        ("tools-column-reopen", 21) => Menu(Move::Stack(true)),
        ("tools-column-reopen", 22) => Menu(Move::LeadingTool(false)),
        ("tools-column-reopen", 28) => Menu(Move::Undo),
        ("tools-save", 13 | 14) => Filter,
        ("tools-save", 1 | 2 | 17 | 18) | ("tools-reopen", 4 | 5 | 14 | 15 | 20 | 21) => Palette,
        ("tools-save", 3 | 9 | 19 | 20) | ("tools-reopen", 6 | 16 | 22) => Name,
        ("tools-save", 4) | ("tools-reopen", 7 | 17) => Menu(Move::Window(Hierarchy, true)),
        ("tools-save", 5) | ("tools-reopen", 9) => Menu(Move::Window(GamePreview, true)),
        ("tools-save", 6) | ("tools-reopen", 10) => Menu(Move::Window(ScenePreview, true)),
        ("tools-save", 7) => Menu(Move::KeepTab(Tab::Lighting, true)),
        ("tools-reopen", 11) => Menu(Move::KeepTab(Tab::Materials, true)),
        ("tools-save", 8) | ("tools-reopen", 12) => Menu(Move::ToolAssets(true)),
        ("tools-reopen", 8 | 18) => Menu(Move::Undo),
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn state(
    s: &StudioApp,
    cx: &Context<StudioApp>,
    phase: &str,
    i: usize,
    step: &str,
    console: bool,
    saved: Option<Value>,
    modified: Option<String>,
) -> Check<Value> {
    let e = &s.editor;
    let target = expected(phase, i).ok_or("unknown-tool-step")?;
    let active = match phase {
        "tools-save" => i >= 11,
        "tools-reopen" => matches!(i,0..=2|13..=18|23),
        "tools-column-save" => i >= 2,
        "tools-column-reopen" => true,
        _ => return Err("wrong-tool-phase"),
    };
    let column = match phase {
        "tools-column-save" => i >= 3 && i != 12,
        "tools-column-reopen" => !(30..=33).contains(&i),
        _ => false,
    };
    let leading = phase == "tools-column-reopen" && (23..=28).contains(&i);
    let compact = phase == "tools-column-save" && i == 10;
    if e.layouts.project_under_tool != column
        || e.dock.asset_column != (column && !compact)
        || e.layouts.tools[0].leading != leading
        || e.layouts.tools[0].below
    {
        return Err("wrong-tool-column");
    }
    if e.layouts.tool_assets != active {
        return Err("wrong-tool-row-preference");
    }
    if e.tool_row_visible(s.tab) != active {
        return Err("wrong-tool-row-visibility");
    }
    if e.dock.history.first() != Some(&s.tab)
        || e.dock.moving.is_some()
        || e.dock.scene_focus
        || e.layouts.wide_assets
        || !e.layouts.tools[0].tabs.is_empty()
    {
        return Err("wrong-tool-visit");
    }
    let filter = e.search.field.as_ref().map(|f| f.read(cx).text.clone());
    let focus = e.tool_row_focused(s.tab);
    if match (phase, i) {
        ("tools-column-save", 5 | 6) | ("tools-save", 13) => filter.as_deref() != Some(""),
        ("tools-column-save", 7) => filter.as_deref() != Some("Pier"),
        ("tools-save", 14) => filter.as_deref() != Some("Pier"),
        _ => filter.is_some(),
    } || matches!(
        (phase, i),
        ("tools-save", 12..=16)
            | ("tools-reopen", 1 | 2)
            | ("tools-column-save", 4..=13)
            | ("tools-column-reopen", 1 | 2)
    ) && !focus
    {
        return Err("wrong-tool-filter-or-focus");
    }
    let map = e.lab_targets.borrow();
    let bounds = |key: &str| {
        map.get(key)
            .map(|r| [r.left(), r.top(), r.right(), r.bottom()].map(f32::from))
    };
    let scene = bounds("tool-row-camera");
    let page = bounds("tool-row-page");
    let button = bounds("tool-assets-toggle");
    let lower = bounds("tool-row-lower");
    let control = bounds("tool-column-toggle");
    let context = bounds("tool-row-context");
    if phase.starts_with("tools-column-")
        && matches!(target, Target::Main | Target::Filter)
        && (context.is_none() || control.is_some() != active)
    {
        return Err("wrong-column-paint");
    }
    if matches!(target, Target::Main | Target::Filter) {
        if scene.is_none() || page.is_none() || button.is_none() {
            return Err("missing-tool-scene-paint");
        }
        if lower.is_some() != active {
            return Err(if active {
                "missing-lower-paint"
            } else {
                "unexpected-lower-paint"
            });
        }
    }
    Ok(json!({
        "step":step,"tool":nav::meta(s.tab).id,"open":active,"console":console,
        "column":e.dock.asset_column,"preference":column,"leading":leading,"control":control,"context":context,
        "filter":filter,"ownsRow":focus,"scene":scene,"page":page,"button":button,"lower":lower,
        "still":e.cached.as_ref().ok_or("missing-saved-scene")?.label(false),"bottom":e.bottom,"saved":saved,"modified":modified,
    }))
}
