//! The app paints each pane, then the driver moves the real split divider.
use super::*;

impl Session<'_> {
    pub(super) async fn split_layout(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let cold = self.phase == "tabs-split-cold";
        if !cold {
            self.gesture(cx, Tab::Lighting, "tabs", "initial", hold).await?;
            self.library(cx, Tab::Lighting, "split").await?;
        }

        let stages: &[&str] = if cold { &["cold"] } else {
            &["applied", "blur", "refocus", "canceled", "retry", "commit", "saved"]
        };
        let mut pointer = None;
        for &stage in stages {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let (row, seam) = self.app.update(cx, |s, cx| -> Result<_> {
                    if stage == "refocus" {
                        self.owner.owns(s, w, Tab::Lighting)?;
                    } else {
                        self.current(s, w, cx, Tab::Lighting)?;
                    }
                    let mut gesture = Gesture {
                        tool: Tab::Lighting,
                        edge: "tabs",
                        start: None,
                        hover: None,
                    };
                    let (mut row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let e = &s.editor;
                    ensure!(e.layouts.tools[0].topology.is_some(), "dock split missing");
                    let mut marks = e.lab_targets.borrow_mut();
                    let divider = marks.remove("workspace-split-1")
                        .ok_or_else(|| anyhow::anyhow!("missing root split divider"))?;
                    let context = marks.remove("dock-context-panel")
                        .ok_or_else(|| anyhow::anyhow!("missing Context pane"))?;
                    let tool = marks.remove("dock-routed-tool-body")
                        .ok_or_else(|| anyhow::anyhow!("missing routed tool"))?;
                    let scene: [f32; 4] = serde_json::from_value(row["scene"].clone())?;
                    ensure!(
                        scene[2] <= f32::from(tool.left()) + 1.
                            && tool.bottom() <= context.top()
                            && (f32::from(tool.right() - context.right())).abs() < 2.,
                        "Tool is not above Context beside Scene"
                    );
                    row["step"] = json!(stage);
                    row["divider"] = json!(rect(divider));
                    row["context"] = json!(rect(context));
                    row["routedTool"] = json!(rect(tool));
                    Ok((row, divider.center()))
                })??;
                if matches!(stage, "applied" | "retry") {
                    ensure!(valid(seam, w), "divider is outside the viewport");
                    let target = gpui::point(seam.x - px(64.), seam.y);
                    ensure!(valid(target, w), "resize is outside the viewport");
                    deliver("down", seam, w, cx);
                    deliver("grip", target, w, cx);
                    pointer = Some(target);
                } else if stage == "blur" {
                    w.blur(cx);
                } else if stage == "refocus" {
                    let owner = self.app.update(cx, |s, _| s.pane_focus(w))?;
                    w.focus(&owner, cx);
                    deliver("release", pointer.take().ok_or_else(|| anyhow::anyhow!("missing canceled drag"))?, w, cx);
                } else if stage == "commit" {
                    deliver("release", pointer.take().ok_or_else(|| anyhow::anyhow!("missing drag"))?, w, cx);
                }
                println!("MAGS_TOOL_DRAG {row}");
                w.refresh();
                Ok(())
            })??;
        }
        cx.background_executor().timer(Duration::from_secs(hold)).await;
        Ok(())
    }

    pub(super) async fn group_layout(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        use crate::app::editor::tool_dock::tabs::TabGroup;

        let cold = self.phase == "tabs-group-cold";
        if !cold {
            self.gesture(cx, Tab::Lighting, "tabs", "initial", hold).await?;
            self.library(cx, Tab::Lighting, "split-tab").await?;
        }
        let stages: &[(&str, f32)] = if cold {
            &[("cold", 1310.)]
        } else {
            &[("split", 1310.), ("folded", 760.), ("restored", 1310.)]
        };
        let mut saved = None;
        for &(stage, width) in stages {
            cx.update_window(self.owner.window, |_, w, cx| {
                w.resize(gpui::size(px(width), px(860.)));
                self.app.update(cx, |s, _| s.editor.lab_targets.borrow_mut().clear())?;
                w.refresh();
                Ok::<_, anyhow::Error>(())
            })??;
            cx.background_executor().timer(Duration::from_millis(630)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let row = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let mut gesture = Gesture { tool: Tab::Lighting, edge: "tabs", start: None, hover: None };
                    let (mut row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let placement = s.editor.layouts.tools[0];
                    ensure!(placement.tab_group(Tab::Lighting) == TabGroup::Group1, "wrong saved tab owner");
                    ensure!(placement.tabs.iter().eq([Tab::Materials]), "wrong original dock tabs");
                    let mut marks = s.editor.lab_targets.borrow_mut();
                    let body = marks.remove("dock-routed-tool-body")
                        .ok_or_else(|| anyhow::anyhow!("missing routed page"))?;
                    let group = marks.remove("dock-extra-1");
                    let scene: [f32; 4] = serde_json::from_value(row["scene"].clone())?;
                    let tool: [f32; 4] = serde_json::from_value(row["panel"].clone())?;
                    let [x, y, _, _] = rect(body);
                    if stage == "folded" {
                        ensure!(group.is_none() && x >= tool[0] && x < tool[2] && y >= tool[1] && y < tool[3],
                            "folded tab did not stay in Tool");
                    } else {
                        ensure!(group.is_some_and(|g| g.contains(&body.center())) && tool[2] <= x + 1.,
                            "route did not render in the split dock");
                    }
                    ensure!(scene[2] <= x + 1. || scene[3] <= y + 1., "tool overlaps Scene");
                    ensure!(row["saved"] == row["layout"], "persisted layout differs");
                    let stamp = (row["saved"].clone(), row["modified"].clone());
                    ensure!(saved.get_or_insert(stamp.clone()) == &stamp, "resize wrote the layout");
                    row["step"] = json!(stage);
                    row["customDock"] = json!(group.map(rect));
                    row["routedTool"] = json!(rect(body));
                    Ok(row)
                })??;
                println!("MAGS_TOOL_DRAG {row}");
                Ok(())
            })??;
            if matches!(stage, "folded" | "cold") {
                cx.background_executor().timer(Duration::from_secs(hold)).await;
            }
        }
        Ok(())
    }

    pub(super) async fn drop_group_tab(&self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        use crate::app::editor::tool_dock::tabs::TabGroup;

        cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
            self.app.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            w.refresh();
            Ok(())
        })??;
        let mut target = None;
        for stage in ["start", "grip", "hover", "drop", "placed"] {
            cx.background_executor().timer(Duration::from_millis(550)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let (mut row, start, destination) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let e = &s.editor;
                    let mut gesture = Gesture { tool: Tab::Lighting, edge: "tabs", start: None, hover: None };
                    let (row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let mut marks = e.lab_targets.borrow_mut();
                    let placement = e.layouts.tools[0];
                    ensure!(placement.tab_group(Tab::Lighting) == TabGroup::Group1, "active tab moved");
                    let expected = if stage == "placed" { TabGroup::Group1 } else { TabGroup::Tool };
                    ensure!(placement.tab_group(Tab::Materials) == expected, "tab transfer changed at {stage}");
                    let source = if matches!(stage, "start" | "grip") {
                        let [left, top, right, bottom]: [f32; 4] =
                            serde_json::from_value(row["tabs"][2].clone())
                                .map_err(|_| anyhow::anyhow!("missing painted Materials tab at {stage}"))?;
                        Some(gpui::point(px((left + right) / 2.), px((top + bottom) / 2.)))
                    } else {
                        None
                    };
                    let destination = marks.remove("dock-tabs-group-1-drop").map(|b| b.center());
                    Ok((row, source, destination))
                })??;
                match stage {
                    "start" => {
                        let start = start.ok_or_else(|| anyhow::anyhow!("missing drag origin"))?;
                        ensure!(valid(start, w), "Materials tab outside viewport");
                        deliver("down", start, w, cx);
                    }
                    "grip" => {
                        let start = start.ok_or_else(|| anyhow::anyhow!("missing drag origin"))?;
                        deliver("grip", gpui::point(start.x + px(9.), start.y), w, cx);
                    }
                    "hover" => {
                        let hit = destination.ok_or_else(|| anyhow::anyhow!("new dock has no tab target"))?;
                        ensure!(valid(hit, w), "new dock drop target outside viewport");
                        target = Some(hit);
                        deliver("hover", hit, w, cx);
                    }
                    "drop" => {
                        let hit = destination.filter(|hit| Some(*hit) == target)
                            .ok_or_else(|| anyhow::anyhow!("new dock drop target moved"))?;
                        deliver("release", hit, w, cx);
                    }
                    _ => (),
                }
                row["step"] = json!(stage);
                println!("MAGS_TOOL_DRAG {row}");
                w.refresh();
                Ok(())
            })??;
        }
        cx.background_executor().timer(Duration::from_secs(hold)).await;
        Ok(())
    }

    pub(super) async fn drop_split(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let mut target = None;
        for stage in ["start", "grip", "hover", "drop", "placed"] {
            cx.background_executor().timer(Duration::from_millis(530)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let (row, anchor) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let mut gesture = Gesture { tool: Tab::Lighting, edge: "tabs", start: None, hover: None };
                    let measured = if matches!(stage, "hover" | "drop") { "split-hover" } else { "placed" };
                    let (mut row, _) = self.owner.sample(s, w, &mut gesture, measured)?;
                    let e = &s.editor;
                    let mut marks = e.lab_targets.borrow_mut();
                    let context = marks.remove("dock-context-panel").ok_or_else(|| anyhow::anyhow!("Context is missing"))?;
                    let body = marks.remove("dock-routed-tool-body").ok_or_else(|| anyhow::anyhow!("Tool is missing"))?;
                    let hit = marks.remove("split-left-of-context").map(|bounds| bounds.center());
                    if stage == "placed" {
                        ensure!(body.right() <= context.left() && body.top() >= context.top(), "Tool did not move left of Context");
                    } else {
                        ensure!(body.bottom() <= context.top(), "split changed before drop");
                    }
                    row["step"] = json!(stage);
                    row["context"] = json!(rect(context));
                    row["routedTool"] = json!(rect(body));
                    Ok((row, hit))
                })??;
                let title: [f32; 4] = serde_json::from_value(row["title"].clone())?;
                let grip = gpui::point(px((title[0] + title[2]) * 0.5), px((title[1] + title[3]) * 0.5));
                match stage {
                    "start" => deliver("down", grip, w, cx),
                    "grip" => deliver("grip", gpui::point(grip.x + px(9.), grip.y), w, cx),
                    "hover" => {
                        let hit = anchor.ok_or_else(|| anyhow::anyhow!("missing Context edge target"))?;
                        ensure!(valid(hit, w), "Context edge outside viewport");
                        target = Some(hit);
                        deliver("hover", hit, w, cx);
                    }
                    "drop" => {
                        let hit = anchor.filter(|hit| Some(*hit) == target)
                            .ok_or_else(|| anyhow::anyhow!("Context edge moved"))?;
                        deliver("release", hit, w, cx);
                    }
                    _ => (),
                }
                println!("MAGS_TOOL_DRAG {row}");
                w.refresh();
                Ok(())
            })??;
        }
        cx.background_executor().timer(Duration::from_secs(hold)).await;
        Ok(())
    }

}
