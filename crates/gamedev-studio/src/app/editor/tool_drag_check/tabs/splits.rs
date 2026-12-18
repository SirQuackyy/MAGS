//! The app paints each pane, then the driver moves the real split divider.
use super::*;

impl Session<'_> {
    pub(super) async fn split_layout(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let cold = self.phase == "tabs-split-cold";
        if !cold {
            self.gesture(cx, Tab::Lighting, "tabs", "initial", hold).await?;
            self.library(cx, Tab::Lighting, "split").await?;
        }

        let stages: &[&str] = if cold { &["cold"] } else { &["applied", "dragged", "saved"] };
        let mut pointer = None;
        for &stage in stages {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            cx.update_window(self.owner.window, |_, w, cx| -> Result<()> {
                let (row, seam) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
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
                if stage == "applied" {
                    ensure!(valid(seam, w), "divider is outside the viewport");
                    let target = gpui::point(seam.x - px(64.), seam.y);
                    ensure!(valid(target, w), "resize is outside the viewport");
                    deliver("down", seam, w, cx);
                    deliver("grip", target, w, cx);
                    pointer = Some(target);
                } else if stage == "dragged" {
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
}
