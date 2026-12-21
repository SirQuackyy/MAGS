//! Extra phases after the normal four-edge drag and cold reopen. Fresh
//! window-local hits only, in the same disposable preset and named shelf.
use super::*;
mod cycle;
mod keys;
mod pointer;
mod splits;
use crate::app::{nav, palette::Cmd};
use gpui::{AsyncApp, EntityInputHandler, Keystroke, WeakEntity};

pub(super) const MARKS: [&str; 4] = [
    "layout-open-lighting",
    "layout-forget-lighting",
    "layout-open-materials",
    "layout-forget-materials",
];
const NAME: &str = "Art desk";
const DRAG: &[&str] = &["down", "grip", "activate", "hover", "release", "placed"];

#[derive(Default)]
struct Visit {
    seen: Option<(Tab, Arc<()>)>,
    number: u8,
    moving: Option<Arc<()>>,
}

impl Visit {
    fn check(&mut self, app: &StudioApp, tool: Tab, changed: bool, restored: bool, dragging: bool) -> Result<()> {
        let e = &app.editor;
        ensure!(
            app.tab == tool
                && e.dock.history.first() == Some(&tool)
                && e.panel == Panel::Scene
                && !e.dock.scene_focus
                && e.game.is_none()
                && e.layouts.active == Mode::Studio
                && e.windows.panes.iter().all(Option::is_none)
                && e.layouts.tools[0].below
                && !e.layouts.tools[0].leading,
            "changed panel context"
        );
        let token = &e.dock.visit_token;
        if let Some((tab, prior)) = &self.seen {
            ensure!(
                // Undo can rebuild the same tool. Require stale drag and click
                // handles to expire even though this is not a navigation.
                (*tab != tool) == changed && !Arc::ptr_eq(prior, token) == (changed || restored),
                "wrong tool visit"
            );
        } else {
            ensure!(!changed, "missing initial visit")
        }
        if changed || self.seen.is_none() {
            self.number += 1;
        }
        if changed || restored || self.seen.is_none() {
            self.seen = Some((tool, token.clone()));
        }
        match (&self.moving, &e.dock.moving, dragging) {
            (Some(owned), Some(current), true) => {
                ensure!(Arc::ptr_eq(owned, current), "replaced drag")
            }
            (None, Some(token), true) => self.moving = Some(token.clone()),
            (_, None, false) => self.moving = None,
            _ => anyhow::bail!("unexpected drag state"),
        }
        Ok(())
    }
}

struct Session<'a> {
    owner: &'a Owner,
    app: &'a WeakEntity<StudioApp>,
    phase: &'a str,
    visit: Visit,
}

impl Session<'_> {
    fn current(&self, s: &StudioApp, w: &Window, cx: &gpui::App, tool: Tab) -> Result<()> {
        self.owner.owns(s, w, tool)?;
        self.owner
            .input_state(w, cx)
            .idle()
            .map_err(anyhow::Error::msg)?;
        ensure!(
            self.owner
                .root
                .join(".mags-tool-tabs")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0),
            "missing tab replay marker"
        );
        Ok(())
    }

    async fn gesture(
        &mut self,
        cx: &mut AsyncApp,
        tool: Tab,
        edge: &'static str,
        action: &'static str,
        hold: u64,
    ) -> Result<()> {
        let steps = if edge == "tabs" {
            std::slice::from_ref(&action)
        } else {
            DRAG
        };
        let mut gesture = Gesture {
            edge,
            tool,
            start: None,
            hover: None,
        };
        for &step in steps {
            let wait = if action == "initial" {
                1250
            } else if edge == "center" && step == "release" {
                hold * 1000
            } else {
                430
            };
            cx.background_executor()
                .timer(Duration::from_millis(wait))
                .await;
            let window = self.owner.window;
            let result = cx.update_window(window, |_, w, cx| -> Result<()> {
                let (mut row, mut pos) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, tool)?;
                    let drag = matches!(step, "activate" | "hover" | "release");
                    let restored_tool = step == "restored"
                        && self.visit.seen.as_ref().is_some_and(|(prior, _)| *prior != tool);
                    self.visit.check(
                        s,
                        tool,
                        restored_tool || matches!(step, "visited" | "returned")
                            || step.starts_with("cycle-"),
                        matches!(step, "undone" | "restored"),
                        drag,
                    )?;
                    let measured = if edge == "tabs" { "start" } else { step };
                    let (mut row, pos) = self.owner.sample(s, w, &mut gesture, measured)?;
                    let e = &s.editor;
                    row["frontTabs"] = json!(e
                        .dock
                        .remembered_pages(e.mode, e.layouts.tools[e.mode as usize])
                        .map(|tab| tab.map(|tab| nav::meta(tab).id)).as_slice());
                    if cycle::enabled(self.phase) {
                        let mut map = s.editor.lab_targets.borrow_mut();
                        row["vfx"] = json!(["layout-open-vfx", "layout-forget-vfx"]
                            .map(|k| map.remove(k).map(rect)));
                    }
                    Ok((row, pos))
                })??;
                let hit = match step {
                    "switch-lighting" => Some(0),
                    "switch-materials" => Some(2),
                    "remove-materials" => Some(3),
                    _ => None,
                };
                if let Some(i) = hit {
                    let raw: [f32; 4] = serde_json::from_value(row["tabs"][i].clone())
                        .map_err(|_| anyhow::anyhow!("missing named tab hit"))?;
                    let p = gpui::point(px((raw[0] + raw[2]) * 0.5), px((raw[1] + raw[3]) * 0.5));
                    ensure!(valid(p, w), "tab outside viewport");
                    pos = Some(p);
                    row["position"] = json!([f32::from(p.x), f32::from(p.y)]);
                    row["id"] = json!(MARKS[i]);
                }
                let shelf = self
                    .owner
                    .root
                    .join("Library/Preferences/gamedev-studio/editor-named-layouts.json");
                row["named"] = if shelf.exists() {
                    serde_json::from_slice(&fs::read(&shelf)?)?
                } else {
                    Value::Null
                };
                row["step"] = json!(step);
                row["phase"] = json!(self.phase);
                row["visit"] = json!(self.visit.number);
                row["page"] = json!(nav::meta(tool).id);
                if let Some(at) = pos {
                    if hit.is_some() {
                        deliver("down", at, w, cx);
                        deliver("release", at, w, cx);
                    } else {
                        deliver(step, at, w, cx);
                    }
                }
                w.refresh();
                println!("MAGS_TOOL_DRAG {row}");
                Ok(())
            })?;
            if let Err(e) = result {
                anyhow::bail!("{action} {step}: {e}")
            }
        }
        Ok(())
    }

    async fn library(&mut self, cx: &mut AsyncApp, tool: Tab, action: &str) -> Result<()> {
        let steps: &[&'static str] = match action {
            "restore" => &["ctrl-k", "query", "open", "restore"],
            "split" | "split-tab" => &["ctrl-k", "query", "open", "tab", "find-split", "apply-split"],
            "cancel-transfer" => &["ctrl-k", "query", "open", "tab", "find-transfer", "cancel-transfer", "dismiss"],
            "apply-transfer" => &["ctrl-k", "query", "open", "tab", "find-transfer", "apply-transfer"],
            "save" => &["ctrl-k", "query", "open", "name", "save"],
            "cancelled" => &[
                "ctrl-k",
                "query",
                "open",
                "tab",
                "right",
                "cancel-tab",
                "dismiss",
            ],
            "moved" => &["ctrl-k", "query", "open", "tab", "left", "move-tab"],
            "undone" => &["ctrl-k", "query", "open", "tab", "end", "undo-tab"],
            "reordered" => &["ctrl-k", "query", "open", "tab", "right", "move-tab"],
            _ => anyhow::bail!("unknown layout action"),
        };
        for &step in steps {
            cx.background_executor()
                .timer(Duration::from_millis(370))
                .await;
            if matches!(step, "find-transfer" | "find-split") {
                let mut found = false;
                for _ in 0..32 {
                    found = cx.update_window(self.owner.window, |_, w, cx| -> Result<bool> {
                        let (selected, _) = self.app.update(cx, |s, cx| -> Result<_> {
                            self.current(s, w, cx, tool)?;
                            let choice = if step == "find-split" { s.split_lab_preview(action == "split-tab", w) } else { s.tab_lab_cross_preview(w) };
                            choice.ok_or_else(|| anyhow::anyhow!("missing panel choice"))
                        })??;
                        if !selected {
                            w.dispatch_keystroke(Keystroke::parse("down").unwrap(), cx);
                        }
                        Ok(selected)
                    })??;
                    if found {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(35)).await;
                }
                ensure!(found, "transfer choice not selected");
                if step == "find-transfer" {
                    println!("MAGS_TOOL_TRANSFER_SELECTED");
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
                continue;
            }
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let text = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, tool)?;
                    self.visit.check(s, tool, false, false, false)?;
                    match step {
                        "ctrl-k" => ensure!(
                            s.editor_unobstructed() && s.focus.is_focused(w),
                            "main focus"
                        ),
                        "query" | "open" => {
                            let field = s.palette_input.read(cx);
                            ensure!(
                                s.palette_open
                                    && !field.composition_pending()
                                    && field.focus_handle().is_focused(w),
                                "palette focus"
                            );
                            if step == "query" {
                                return Ok(Some((s.palette_input.clone(), "Manage layouts")));
                            }
                            ensure!(
                                field.text == "Manage layouts"
                                    && s.palette_sel.is_some_and(|index| s.palette_matches(cx).get(index).is_some_and(
                                        |h| matches!(
                                            h.item.cmd,
                                            Cmd::Editor(Command::ManageLayouts)
                                        )
                                    )),
                                "wrong palette command"
                            );
                        }
                        "apply-split" => {
                            let (selected, preview) = s.split_lab_preview(action == "split-tab", w)
                                .ok_or_else(|| anyhow::anyhow!("missing split preview"))?;
                            ensure!(selected && s.editor.layouts.tools[0].topology.is_none(), "split preview wrote before apply");
                            println!("MAGS_SPLIT_PREVIEW {preview}");
                        }
                        "cancel-transfer" | "apply-transfer" => {
                            let (selected, preview) = s.tab_lab_cross_preview(w)
                                .ok_or_else(|| anyhow::anyhow!("missing transfer preview"))?;
                            ensure!(selected, "wrong transfer selection");
                            let path = self.owner.root.join("Library/Preferences/gamedev-studio/editor-layouts.json");
                            let saved: Value = serde_json::from_slice(&fs::read(path)?)?;
                            ensure!(saved["tools"][0] == preview["before"], "premature transfer write");
                            println!("MAGS_TOOL_TRANSFER_PREVIEW {}", json!({"step":step,"change":preview}));
                        }
                        "left" | "right" | "end" | "cancel-tab" | "move-tab" | "undo-tab" => {
                            let mut preview = s.tab_lab_destination(step, w).ok_or_else(|| {
                                anyhow::anyhow!("wrong Move panel focus, selection or preview")
                            })?;
                            let prefs = self
                                .owner
                                .root
                                .join("Library/Preferences/gamedev-studio/editor-layouts.json");
                            let modified = prefs
                                .metadata()?
                                .modified()?
                                .duration_since(UNIX_EPOCH)?
                                .as_nanos();
                            let saved: Value = serde_json::from_slice(&fs::read(&prefs)?)?;
                            ensure!(
                                saved["tools"][0]["tabs"] == preview["before"],
                                "premature tab write"
                            );
                            preview["modified"] = json!(modified.to_string());
                            println!("MAGS_TOOL_ORDER_PREVIEW {preview}");
                        }
                        _ => {
                            let input = s
                                .tab_lab_name(NAME, action != "save", w, cx)
                                .ok_or_else(|| anyhow::anyhow!("wrong named snapshot or field"))?;
                            ensure!(
                                input.read(cx).text == if step == "save" { NAME } else { "" },
                                "layout name"
                            );
                            if step == "name" {
                                return Ok(Some((input, NAME)));
                            }
                        }
                    }
                    Ok(None)
                })??;
                if let Some((input, value)) = text {
                    input.update(cx, |v, cx| v.replace_text_in_range(None, value, w, cx));
                } else {
                    let key = match step {
                        "ctrl-k" | "tab" | "left" | "right" | "end" => step,
                        "cancel-tab" | "cancel-transfer" | "dismiss" => "escape",
                        _ => "enter",
                    };
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
                println!("MAGS_TOOL_TAB_KEY {step}");
                Ok(())
            })??;
        }
        // The layout modal may have painted different tab positions. Consume
        // those marks without ever acting on them.
        self.app.update(cx, |s, cx| {
            s.editor.lab_targets.borrow_mut().clear();
            cx.notify()
        })?;
        Ok(())
    }
}

pub(super) async fn run(
    owner: &Owner,
    app: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    phase: &str,
    hold: u64,
) -> Result<()> {
    use Tab::{Lighting, Materials};
    let mut s = Session {
        owner,
        app,
        phase,
        visit: Visit::default(),
    };
    let tool = if phase == "tabs-pair" {
        Materials
    } else {
        Lighting
    };
    if matches!(phase, "tabs-group-drop" | "tabs-tab-edge") {
        return s.drop_group_tab(cx, hold).await;
    }
    if matches!(phase, "tabs-group-edit" | "tabs-group-cold" | "tabs-tab-edge-cold") {
        return s.group_layout(cx, hold).await;
    }
    if phase == "tabs-split-drop" {
        return s.drop_split(cx, hold).await;
    }
    if matches!(phase, "tabs-split-edit" | "tabs-split-cold") {
        return s.split_layout(cx, hold).await;
    }
    if phase == "tabs-lower-resize" {
        return s.resize_lower(cx, hold).await;
    }
    if matches!(phase, "tabs-pointer" | "tabs-pointer-cold" | "tabs-cross" | "tabs-cross-cold" | "tabs-lower" | "tabs-lower-cold") {
        return s.pointer_tabs(cx, hold).await;
    }
    s.gesture(cx, tool, "tabs", "initial", hold).await?;
    if phase == "tabs-cross-keys" {
        s.library(cx, Lighting, "cancel-transfer").await?;
        s.gesture(cx, Lighting, "tabs", "transfer-canceled", hold).await?;
        s.library(cx, Lighting, "apply-transfer").await?;
        s.gesture(cx, Lighting, "tabs", "transferred", hold).await?;
    } else if matches!(phase, "tabs-cross-restored" | "tabs-lower-restored") {
        s.library(cx, Lighting, "restore").await?;
        s.gesture(cx, Materials, "tabs", "restored", hold).await?;
    } else if cycle::enabled(phase) {
        s.cycle_tabs(cx, hold).await?;
    } else if matches!(phase, "tabs-keys" | "tabs-keys-cold") {
        s.direct_keys(cx, hold).await?;
    } else if phase == "tabs-order" {
        for step in ["cancelled", "moved", "undone", "reordered"] {
            s.library(cx, Lighting, step).await?;
            s.gesture(cx, Lighting, "tabs", step, hold).await?;
        }
    } else if phase == "tabs-order-cold" {
        s.gesture(cx, Lighting, "tabs", "switch-materials", hold)
            .await?;
        s.gesture(cx, Materials, "tabs", "visited", hold).await?;
        s.library(cx, Materials, "restore").await?;
        s.gesture(cx, Materials, "tabs", "restored", hold).await?;
        s.gesture(cx, Materials, "tabs", "switch-lighting", hold)
            .await?;
        s.gesture(cx, Lighting, "tabs", "returned", hold).await?;
    } else if phase == "tabs-cold" {
        s.gesture(cx, Lighting, "tabs", "remove-materials", hold)
            .await?;
        s.gesture(cx, Lighting, "tabs", "removed", hold).await?;
        s.library(cx, Lighting, "restore").await?;
        s.gesture(cx, Materials, "tabs", "restored", hold).await?;
        cx.background_executor().timer(Duration::from_secs(hold)).await;
        s.gesture(cx, Materials, "tabs", "switch-lighting", hold)
            .await?;
        s.gesture(cx, Lighting, "tabs", "visited", hold).await?;
    } else {
        s.gesture(cx, tool, "center", "add", hold).await?;
        if phase == "tabs" {
            s.gesture(cx, tool, "duplicate", "duplicate", hold).await?;
        } else {
            s.gesture(cx, Materials, "tabs", "switch-lighting", hold)
                .await?;
            s.gesture(cx, Lighting, "tabs", "visited", hold).await?;
            s.gesture(cx, Lighting, "tabs", "switch-materials", hold)
                .await?;
            s.gesture(cx, Materials, "tabs", "returned", hold).await?;
            s.library(cx, Materials, "save").await?;
            s.gesture(cx, Materials, "tabs", "saved", hold).await?;
        }
    }
    cx.background_executor()
        .timer(Duration::from_secs(hold))
        .await;
    Ok(())
}
