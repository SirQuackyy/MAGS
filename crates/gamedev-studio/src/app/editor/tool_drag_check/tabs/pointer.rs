//! Real GPUI input for pointer reordering in the disconnected layout lab.
use super::*;

impl Session<'_> {
    pub(super) async fn resize_lower(&self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let mut baseline = None;
        for (step, width) in [("lower", 1310.), ("folded", 760.), ("reopened", 1310.)] {
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                self.app.update(cx, |s, cx| self.current(s, w, cx, Tab::Lighting))??;
                w.resize(gpui::size(px(width), px(860.)));
                w.refresh();
                Ok(())
            })??;
            cx.background_executor().timer(Duration::from_millis(630)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let row = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let mut gesture = Gesture { tool: Tab::Lighting, edge: "tabs", start: None, hover: None };
                    let (mut row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let e = &s.editor;
                    ensure!(e.layouts.tools[0].lower_tabs.iter().eq([Tab::Lighting]), "stored group changed");
                    ensure!(e.tool_row_visible(s.tab) == (step != "folded"), "wrong lower visibility at {step}");
                    let mut targets = e.lab_targets.borrow_mut();
                    let body = targets.remove("dock-routed-tool-body")
                        .ok_or_else(|| anyhow::anyhow!("missing routed tool body"))?;
                    let scene = row["scene"].as_array().ok_or_else(|| anyhow::anyhow!("missing scene"))?;
                    let scene_bottom = scene[3].as_f64().ok_or_else(|| anyhow::anyhow!("invalid scene"))?;
                    ensure!(f64::from(f32::from(body.center().y)) > scene_bottom, "tool covers the Scene");
                    if step == "folded" {
                        let tool: [f32; 4] = serde_json::from_value(row["panel"].clone())?;
                        let x = f32::from(body.center().x);
                        let y = f32::from(body.center().y);
                        ensure!(x >= tool[0] && x <= tool[2] && y >= tool[1] && y <= tool[3],
                            "folded tool did not move to the main tool dock");
                    } else {
                        let lower = targets.remove("dock-lower-panel")
                            .ok_or_else(|| anyhow::anyhow!("missing lower panel"))?;
                        ensure!(lower.contains(&body.center()), "tool did not return to the lower dock");
                    }
                    ensure!(row["saved"] == row["layout"], "resize changed saved placement");
                    let current = (row["saved"].clone(), row["modified"].clone());
                    ensure!(baseline.get_or_insert(current.clone()) == &current, "resize rewrote layout preferences");
                    row["step"] = json!(step);
                    row["page"] = json!("lighting");
                    Ok(row)
                })??;
                println!("MAGS_TOOL_DRAG {row}");
                Ok(())
            })??;
            if step == "folded" {
                cx.background_executor().timer(Duration::from_secs(hold)).await;
            }
        }
        Ok(())
    }

    pub(super) async fn pointer_tabs(&self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let lower = self.phase.starts_with("tabs-lower");
        let cross = lower || self.phase.starts_with("tabs-cross");
        let cold = self.phase.ends_with("-cold");
        if lower && !cold {
            cx.background_executor().timer(Duration::from_millis(1250)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let target = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    ensure!(!s.editor.tool_row_visible(s.tab), "fixture row already enabled");
                    s.editor.lab_targets.borrow_mut().remove("tool-assets-toggle")
                        .map(|bounds| bounds.center())
                        .ok_or_else(|| anyhow::anyhow!("missing lower dock control"))
                })??;
                ensure!(valid(target, w), "lower dock control outside viewport");
                deliver("down", target, w, cx);
                deliver("release", target, w, cx);
                Ok(())
            })??;
        }
        let mut destination = None;
        let mut baseline = None;
        let steps: &[&str] = if cold {
            &["cold"]
        } else {
            &[
                "down", "grip", "hover", "blur", "refocus", "late-release", "unchanged",
                "down", "grip", "hover", "commit", "reordered",
            ]
        };
        for &step in steps {
            cx.background_executor()
                .timer(Duration::from_millis(360))
                .await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let (row, focus, cross_hit) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let e = &s.editor;
                    let mut gesture = Gesture {
                        tool: Tab::Lighting,
                        edge: "tabs",
                        start: None,
                        hover: None,
                    };
                    let (row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let changed = matches!(step, "cold" | "reordered");
                    let placement = &e.layouts.tools[0];
                    let expected: &[Tab] = match (cross, changed) {
                        (true, true) => &[Tab::Materials],
                        (false, true) => &[Tab::Materials, Tab::Lighting],
                        (_, false) => &[Tab::Lighting, Tab::Materials],
                    };
                    ensure!(placement.tabs.iter().eq(expected.iter().copied()), "unexpected order at {step}");
                    ensure!(
                        placement.context_tabs.iter().eq(if cross && !lower && changed { Some(Tab::Lighting) } else { None }),
                        "unexpected context group at {step}"
                    );
                    ensure!(placement.lower_tabs.iter().eq(if lower && changed { Some(Tab::Lighting) } else { None }),
                        "unexpected lower group at {step}");
                    ensure!(!lower || e.tool_row_visible(s.tab), "lower dock closed at {step}");
                    let mut marks = e.lab_targets.borrow_mut();
                    let pane = marks.remove(if lower { "dock-lower-panel" } else { "dock-context-panel" })
                        .ok_or_else(|| anyhow::anyhow!("missing destination dock"))?;
                    let body = marks.remove("dock-routed-tool-body").ok_or_else(|| anyhow::anyhow!("missing routed tool body"))?;
                    if cross {
                        ensure!(pane.contains(&body.center()) == changed, "tool body in wrong pane at {step}");
                    }
                    let cross_hit = marks.remove(if lower { "dock-tabs-lower-drop" } else { "dock-tabs-context-drop" })
                        .map(|b| b.center());
                    ensure!(row["saved"] == row["layout"], "persisted layout differs");
                    let same_revision = baseline.get_or_insert_with(|| row["modified"].clone())
                        == &row["modified"];
                    ensure!(same_revision == (step != "reordered"), "unexpected preference write at {step}");
                    ensure!(
                        e.dock.moving_tab.is_some() == matches!(step, "hover" | "blur" | "commit"),
                        "unexpected tab drag ownership at {step}"
                    );
                    Ok((row, s.pane_focus(w), cross_hit))
                })??;
                let hit = |index: usize| -> Result<Point<Pixels>> {
                    let b: [f32; 4] = serde_json::from_value(row["tabs"][index].clone())?;
                    let p = gpui::point(px((b[0] + b[2]) / 2.), px((b[1] + b[3]) / 2.));
                    ensure!(valid(p, w), "tab outside viewport");
                    Ok(p)
                };
                let over = if cross {
                    if let Some(p) = cross_hit {
                        ensure!(valid(p, w), "context target outside viewport");
                        destination = Some(p);
                    }
                    destination
                } else {
                    Some(hit(2)?)
                };
                let target = || over.ok_or_else(|| anyhow::anyhow!("missing drop target at {step}"));
                match step {
                    "down" => deliver("down", hit(0)?, w, cx),
                    "grip" => {
                        let mut p = hit(0)?;
                        p.x += px(9.);
                        deliver("grip", p, w, cx);
                    }
                    "hover" => deliver("hover", target()?, w, cx),
                    "blur" => w.blur(cx),
                    "refocus" => w.focus(&focus, cx),
                    "late-release" | "commit" => deliver("release", target()?, w, cx),
                    _ => {}
                }
                println!("MAGS_TOOL_POINTER {}", json!({
                    "step": step, "tabs": row["layout"]["tools"][0]["tabs"],
                    "layout": row["layout"], "modified": row["modified"], "scene": row["scene"],
                }));
                println!("MAGS_TOOL_DRAG {row}");
                w.refresh();
                Ok(())
            })??;
            if self.phase == "tabs-cross-cold" {
                for (shown, click) in [(false, true), (true, true), (false, false)] {
                    cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                        let target = self.app.update(cx, |s, cx| -> Result<_> {
                            self.current(s, w, cx, Tab::Lighting)?;
                            let e = &s.editor;
                            ensure!((e.dock.context == tool_dock::ContextTab::Preview(Tab::Materials)) == shown);
                            let mut marks = e.lab_targets.borrow_mut();
                            let preview = marks.remove("secondary-preview-body");
                            ensure!(preview.is_some() == shown, "Unexpected paired preview visibility");
                            if let Some(view) = preview {
                                let body = marks.get("dock-routed-tool-body").ok_or_else(|| anyhow::anyhow!("Missing Lighting"))?;
                                ensure!(valid(view.center(), w) && !body.contains(&view.center()),
                                    "Preview displaced Lighting");
                            }
                            marks.remove("paired-preview-switch").map(|b| b.center())
                                .ok_or_else(|| anyhow::anyhow!("Missing preview switch"))
                        })??;
                        ensure!(valid(target, w));
                        if !shown && click {
                            println!("MAGS_PAIRED_PREVIEW opening");
                        }
                        if click {
                            deliver("down", target, w, cx);
                            deliver("release", target, w, cx);
                        }
                        w.refresh();
                        Ok(())
                    })??;
                    if !shown && click {
                        cx.background_executor().timer(Duration::from_secs(hold)).await;
                    } else {
                        cx.background_executor().timer(Duration::from_millis(420)).await;
                    }
                }
            }
            if matches!(step, "hover" | "cold") {
                cx.background_executor().timer(Duration::from_secs(hold)).await;
            }
        }
        Ok(())
    }
}
