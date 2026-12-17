//! Native Gradient.Evaluate samples only. Do not interpolate locally or
//! infer an opaque ramp when Unity cannot supply every key and sample.
use super::*;

const SAMPLES: usize = 17;

pub(super) struct Preview<'a> {
    mode: &'a str,
    space: &'a str,
    colors: Vec<[f32; 4]>,
    alphas: Vec<[f32; 2]>,
    samples: [[f32; 4]; SAMPLES],
}

fn tuple<const N: usize>(data: &Value) -> Option<[f32; N]> {
    let values = data.as_array()?;
    if values.len() != N {
        return None;
    }
    let mut result = [0.; N];
    for (out, v) in result.iter_mut().zip(values) {
        *out = v.as_f64()? as f32;
        if !out.is_finite() {
            return None;
        }
    }
    Some(result)
}

fn keys<const N: usize>(data: &Value) -> Option<Vec<[f32; N]>> {
    let rows = data.as_array()?;
    if !(2..=8).contains(&rows.len()) {
        return None;
    }
    let mut prior = 0.;
    rows.iter()
        .map(|row| {
            let entry = tuple::<N>(row)?;
            if !(prior..=1.).contains(&entry[0]) {
                return None;
            }
            prior = entry[0];
            Some(entry)
        })
        .collect()
}

pub(super) fn read(p: &Value) -> Option<Preview<'_>> {
    let data = &p["gradientPreview"];
    let mode = data["mode"].as_str()?;
    let space = data["space"].as_str()?;
    if p["kind"] != "summary"
        || p["value"] != "Gradient"
        || p["editable"] != false
        || !p["coordinateEdit"].is_null()
        || !p["numberEdit"].is_null()
        || data["version"].as_u64() != Some(1)
        || !matches!(mode, "Blend" | "Fixed" | "PerceptualBlend")
        || !matches!(space, "Linear" | "Gamma" | "Uninitialized")
    {
        return None;
    }
    let mut samples = [[0.; 4]; SAMPLES];
    let values = data["samples"].as_array()?;
    if values.len() != SAMPLES {
        return None;
    }
    for (sample, rgba) in samples.iter_mut().zip(values) {
        *sample = tuple(rgba)?;
    }
    Some(Preview {
        mode,
        space,
        colors: keys(&data["colorKeys"])?,
        alphas: keys(&data["alphaKeys"])?,
        samples,
    })
}

// Screen approximation only. Keep unclipped linear/HDR values in hover
// readbacks and key copies. Composite on two backgrounds to show transparency.
fn swatch(rgba: [f32; 4], linear: bool, board: u8) -> u32 {
    let alpha = rgba[3].clamp(0., 1.);
    rgba[..3].iter().fold(0, |rgb, component| {
        let value = component.clamp(0., 1.);
        let channel = if !linear {
            value
        } else if value <= 0.0031308 {
            12.92 * value
        } else {
            1.055 * value.powf(1. / 2.4) - 0.055
        };
        let blended = 255. * channel * alpha + f32::from(board) * (1. - alpha);
        (rgb << 8) | blended.round() as u32
    })
}

impl Preview<'_> {
    pub(super) fn copy_text(&self) -> String {
        use std::fmt::Write;
        let mut text = format!("Gradient · {} · {}", self.mode, self.space);
        for &[t, r, g, b] in &self.colors {
            let _ = write!(text, "\nRGB @ {t}   {r}   {g}   {b}");
        }
        for &[t, a] in &self.alphas {
            let _ = write!(text, "\nAlpha @ {t}   {a}");
        }
        text
    }

    pub(super) fn paint(&self, row_index: usize, _editor: &Editor) -> Div {
        let mut strip = row()
            .gap_0()
            .h(px(18.))
            .w_full()
            .rounded_sm()
            .overflow_hidden();
        for (n, &[r, g, b, a]) in self.samples.iter().enumerate() {
            let color = |light| {
                let backing = if light { 182 } else { 69 };
                div().w_full().h(px(9.)).bg(rgb(swatch(
                    [r, g, b, a],
                    self.space == "Linear",
                    backing,
                )))
            };
            let t = n as f32 / 16.;
            let help = format!(
                "t {t}   ·   R {r}   G {g}   B {b}   A {a}\n{} · {}. Approximate display clipped to 0–1. Copy for all keys.",
                self.mode, self.space
            );
            let tile = div()
                .id(("gradient-sample", row_index * SAMPLES + n))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .tooltip(tip(help))
                .child(color(n % 2 == 0))
                .child(color(n % 2 != 0));
            #[cfg(debug_assertions)]
            let tile = if _editor.lab.is_some()
                && _editor.state["gradientFixture"] == true
                && std::env::var("MAGS_GRADIENT_VIEW").as_deref() == Ok("1")
            {
                // Capture real paint and values, including a sentinel for any
                // swatch accidentally painted on the malformed second row.
                let marker = match (row_index, n, [r, g, b, a]) {
                    (0, 0, [1.5, 0., 0., 0.25]) => Some("gradient-left"),
                    (0, 8, [0.75, 0., 0.5, 0.625]) => Some("gradient-middle"),
                    (0, 16, [0., 0., 1., 1.]) => Some("gradient-right"),
                    (0, 1..=7 | 9..=15, _) => None,
                    _ => Some("gradient-unexpected"),
                };
                let targets = _editor.lab_targets.clone();
                let hovered = targets.clone();
                tile.on_mouse_move(move |ev, _, _| {
                    // GPUI routes this callback only to hovered hitboxes.
                    let mut hits = hovered.borrow_mut();
                    if let Some(bounds) = marker
                        .and_then(|tag| hits.get(tag).copied())
                        .filter(|bounds| bounds.center() == ev.position)
                    {
                        hits.insert("gradient-hover", bounds);
                    }
                })
                .relative()
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, w, _| {
                            if let Some(tag) = marker {
                                if w.content_mask().bounds.contains(&bounds.center()) {
                                    targets.borrow_mut().insert(tag, bounds);
                                }
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            } else {
                tile
            };
            strip = strip.child(tile);
        }
        let mode = match self.mode {
            "PerceptualBlend" => "Perceptual",
            mode => mode,
        };
        let title = format!(
            "{mode}  ·  {} RGB  ·  {} alpha",
            self.colors.len(),
            self.alphas.len()
        );
        stack().w_full().gap_0().child(strip).child(
            div()
                .id(("gradient-keys", row_index))
                .min_w_0()
                .text_xs()
                .truncate()
                .text_color(rgb(MUTED))
                .tooltip(tip(self.copy_text()))
                .child(title),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Value {
        json!({"kind":"summary","value":"Gradient","editable":false,"path":"fog",
            "gradientPreview":{"version":1,"mode":"PerceptualBlend","space":"Linear",
                "colorKeys":[[0,2.5,0,-0.25],[1,0,0.5,1]],"alphaKeys":[[0,0],[0.75,1]],
                "samples":vec![[2.5_f32,0.,-0.25,0.5];SAMPLES]}})
    }

    #[test]
    fn gradient_copy_preserves_unclipped_keys_and_native_mode() {
        let p = gradient();
        let ramp = read(&p).unwrap();
        assert_eq!(
            ramp.copy_text(),
            "Gradient · PerceptualBlend · Linear\nRGB @ 0   2.5   0   -0.25\nRGB @ 1   0   0.5   1\nAlpha @ 0   0\nAlpha @ 0.75   1"
        );
        assert_eq!(ramp.samples[8], [2.5, 0., -0.25, 0.5]);
        assert_eq!(summary_edit(&p), None);
    }

    #[test]
    fn gradient_alpha_and_color_space_are_visible_without_clipping_the_source() {
        assert_eq!(swatch([2., 0., -1., 1.], false, 20), 0xff0000);
        assert_eq!(swatch([2., 0., -1., 0.], false, 69), 0x454545);
        assert_eq!(swatch([0.5, 0.5, 0.5, 1.], true, 0), 0xbcbcbc);
        assert_eq!(swatch([0.5, 0.5, 0.5, 1.], false, 0), 0x808080);
        assert_eq!(swatch([1., 0., 0., 0.5], false, 0), 0x800000);
    }

    #[test]
    fn gradient_never_invents_missing_samples_or_interprets_unknown_modes() {
        for (ptr, value) in [
            ("/editable", json!(true)),
            ("/gradientPreview", Value::Null),
            ("/gradientPreview/version", json!(2)),
            ("/gradientPreview/mode", json!("Spline")),
            ("/gradientPreview/space", json!("guess")),
            (
                "/gradientPreview/colorKeys",
                json!([[1, 0, 1, 2], [0, 1, 0, 3]]),
            ),
            ("/gradientPreview/alphaKeys", json!(vec![[0, 1]; 9])),
            ("/gradientPreview/alphaKeys/0/0", json!(-0.1)),
            ("/gradientPreview/samples", json!(vec![[0, 1, 2, 3]; 16])),
            ("/gradientPreview/samples/0", json!([0, 1, 2])),
            ("/gradientPreview/samples/2/0", json!(1e60)),
            ("/gradientPreview/samples/4/1", json!(false)),
        ] {
            let mut p = gradient();
            *p.pointer_mut(ptr).unwrap() = value;
            assert!(read(&p).is_none(), "{ptr}");
        }
    }
}
