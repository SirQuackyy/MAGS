//! Real GPUI input for pointer reordering in the disconnected layout lab.
use super::*;

impl Session<'_> {
    pub(super) async fn pointer_tabs(&self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let cold = self.phase == "tabs-pointer-cold";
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
                let (row, focus) = self.app.update(cx, |s, cx| -> Result<_> {
                    self.current(s, w, cx, Tab::Lighting)?;
                    let e = &s.editor;
                    let mut gesture = Gesture {
                        tool: Tab::Lighting,
                        edge: "tabs",
                        start: None,
                        hover: None,
                    };
                    let (row, _) = self.owner.sample(s, w, &mut gesture, "placed")?;
                    let expected = if matches!(step, "cold" | "reordered") {
                        [Tab::Materials, Tab::Lighting]
                    } else {
                        [Tab::Lighting, Tab::Materials]
                    };
                    ensure!(e.layouts.tools[0].tabs.iter().eq(expected), "unexpected order at {step}");
                    ensure!(row["saved"] == row["layout"], "persisted layout differs");
                    let same_revision = baseline.get_or_insert_with(|| row["modified"].clone())
                        == &row["modified"];
                    ensure!(same_revision == (step != "reordered"), "unexpected preference write at {step}");
                    ensure!(
                        e.dock.moving_tab.is_some() == matches!(step, "hover" | "blur" | "commit"),
                        "unexpected tab drag ownership at {step}"
                    );
                    Ok((row, s.pane_focus(w)))
                })??;
                let hit = |index: usize| -> Result<Point<Pixels>> {
                    let b: [f32; 4] = serde_json::from_value(row["tabs"][index].clone())?;
                    let p = gpui::point(px((b[0] + b[2]) / 2.), px((b[1] + b[3]) / 2.));
                    ensure!(valid(p, w), "tab outside viewport");
                    Ok(p)
                };
                match step {
                    "down" => deliver("down", hit(0)?, w, cx),
                    "grip" => {
                        let mut p = hit(0)?;
                        p.x += px(9.);
                        deliver("grip", p, w, cx);
                    }
                    "hover" => deliver("hover", hit(2)?, w, cx),
                    "blur" => w.blur(cx),
                    "refocus" => w.focus(&focus, cx),
                    "late-release" | "commit" => deliver("release", hit(2)?, w, cx),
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
            if matches!(step, "hover" | "cold") {
                cx.background_executor().timer(Duration::from_secs(hold)).await;
            }
        }
        Ok(())
    }
}
