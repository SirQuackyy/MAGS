//! Keep the variant, its limits and the Scene visible together.
use super::*;

pub(super) fn check(name: &'static str, value: String, warning: bool) -> Div {
    row()
        .flex_none()
        .text_xs()
        .child(label(name).text_xs())
        .child(div().flex_1())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(if warning { WARN } else { 0xd4deef }))
                .child(value),
        )
}

fn texture_limit(textures: &[(u32, u32)], limit: u32) -> (String, bool) {
    if textures.is_empty() {
        return ("None".into(), false);
    }
    if textures.iter().any(|(x, y)| *x == 0 || *y == 0) {
        return ("Size unknown".into(), true);
    }
    let longest = textures
        .iter()
        .map(|(x, y)| x.max(y))
        .max()
        .copied()
        .unwrap_or(0);
    (
        format!("{} · {} px max / {}", textures.len(), longest, limit),
        longest > limit,
    )
}

impl StudioApp {
    pub(in crate::app::editor) fn variant_report(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = &self.editor.variants;
        let set = v.set.as_ref()?;
        let take = set.takes.get(v.selected)?;
        if v.archive_only {
            return self.approval_card(cx);
        }
        if set.detached {
            return Some(
                label("Staged file only · Restore the unchanged source to approve.").text_xs(),
            );
        }
        let source = &set.takes[0];
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .bg(rgb(0x191e28))
            .rounded_md()
            .child(
                row()
                    .child(chip(take.title, ACCENT))
                    .child(div().flex_1())
                    .child(label(format!("Source · {}", short(&source.sha))).text_xs()),
            )
            .child(check(
                "Source → selection",
                format!(
                    "{} → {}",
                    byte_label(source.bytes as u64),
                    byte_label(take.bytes as u64)
                ),
                false,
            ));
        if let Some(r) = &take.report {
            let tier = v
                .audit
                .as_ref()
                .map_or_else(|| self.default_audit_tier(), |a| a.tier);
            let budget = studio_mesh::AuditBudget::for_tier(tier);
            let max = budget.max_tris.unwrap() as usize;
            let max_materials = budget.max_materials.unwrap() as usize;
            let (tex, warn) = texture_limit(&r.textures, budget.max_texture_px.unwrap());
            let grid = v
                .viewer
                .as_ref()
                .is_some_and(|view| view.read(cx).variant_grid());
            card = card
                .child(
                    row()
                        .child(div().text_xs().child(format!("{tier:?} reference")))
                        .child(div().flex_1())
                        .child(
                            measure(
                                self,
                                "grid",
                                button(
                                    "scale-grid",
                                    if grid { "Hide grid" } else { "1 m grid" },
                                    ACCENT,
                                ),
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(view) = &s.editor.variants.viewer {
                                    view.update(cx, |p, cx| p.toggle_variant_grid(cx));
                                    cx.notify();
                                }
                            })),
                        ),
                )
                .child(check(
                    "Triangles",
                    format!("{} / {}", r.triangles, max),
                    r.triangles > max,
                ))
                .child(check("Vertices", r.vertices.to_string(), false))
                .child(check(
                    "Meshes with UVs",
                    format!("{} / {}", r.uv_meshes, r.meshes),
                    r.uv_meshes != r.meshes,
                ))
                .child(check(
                    "Materials",
                    format!("{} / {}", r.materials.len(), max_materials),
                    r.materials.len() > max_materials,
                ))
                .child(check("Textures", tex, warn))
                .child(check(
                    "Base center (m)",
                    format!("{:.2}, {:.2}, {:.2}", r.base[0], r.base[1], r.base[2]),
                    r.base
                        .iter()
                        .any(|v| v.abs() > budget.pivot_limit_m(r.longest_side)),
                ))
                .child(label("Rest bounds relative to the model origin").text_xs());
            if !r.materials.is_empty() {
                let names = r
                    .materials
                    .iter()
                    .take(4)
                    .map(|s| s.chars().take(36).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                card = card.child(label(names).text_xs().truncate());
            }
            if !r.textures.is_empty() {
                card = card.child(
                    label(match r.maps {
                        (0, _) => "Solid colors only · Check texture support in Unity".into(),
                        (n, m) if n < m => {
                            format!("{n}/{m} base maps · Some materials use solid colors")
                        }
                        _ if r.blends > 0 => "Approximate transparency · Check overlaps in Unity".into(),
                        _ if r.cutouts > 0 => "Base color + cutouts · Check lighting in Unity".into(),
                        _ => "Base color only · Check lighting and other maps in Unity".into(),
                    })
                    .text_color(rgb(if r.maps.0 == 0 || r.maps.0 < r.maps.1 {
                        WARN
                    } else {
                        MUTED
                    }))
                    .text_xs(),
                );
            }
        } else {
            card = card
                .child(label(take.info.clone()).text_xs())
                .child(label(take.detail.clone()).text_xs());
        }
        let context = if v.archived() {
            self.approval_card(cx)
        } else {
            self.usage_panel(cx)
        };
        let pending = v.history.pending_unity.as_ref().filter(|_| !v.archived());
        Some(div().flex().flex_col().flex_none().gap_2()
            .when_some(pending, |d, evidence| d.child(
                div().p_2().rounded_md().bg(rgb(0x191e28))
                    .child(approved::pending_measurements(evidence)),
            ))
            .children(self.forge_scratch_control(cx))
            .children(context)
            .child(card))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_and_unknown_textures_are_distinguished_from_missing_textures() {
        assert!(!texture_limit(&[], 1024).1);
        assert!(texture_limit(&[(0, 512)], 1024).1);
        assert!(texture_limit(&[(128, 2048), (1024, 512)], 1024).1);
        assert!(!texture_limit(&[(1024, 1024)], 1024).1);
    }
}
