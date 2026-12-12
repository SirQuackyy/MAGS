//! Intensity → layer gain. A layer is fully audible from `min` to `max` of its parameter and
//! fades over `fade` below `min` / above `max` with its [`Curve`]. Layers whose range starts at
//! 0 have no fade-in (always on at the bottom) and those ending at 1 no fade-out.
//! `MusicTiming.LayerGain` in the C# runtime is the same function.

use super::{Cue, Curve, Layer, MusicProject, INTENSITY};
use std::collections::BTreeMap;

pub fn shape(t: f32, c: Curve) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match c {
        Curve::Linear => t,
        Curve::Smooth => t * t * (3.0 - 2.0 * t),
        Curve::EqualPower => (t * std::f32::consts::FRAC_PI_2).sin(),
    }
}

/// 0..1 envelope of `layer` at parameter value `x` (no volume applied).
pub fn envelope(l: &Layer, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let fade = l.fade.max(0.0);
    let rise = if l.min <= 0.0 {
        1.0
    } else if fade <= 0.0 {
        if x >= l.min {
            1.0
        } else {
            0.0
        }
    } else {
        shape((x - (l.min - fade)) / fade, l.curve)
    };
    let fall = if l.max >= 1.0 {
        1.0
    } else if fade <= 0.0 {
        if x <= l.max {
            1.0
        } else {
            0.0
        }
    } else {
        shape(((l.max + fade) - x) / fade, l.curve)
    };
    (rise * fall).clamp(0.0, 1.0)
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -80.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

pub fn gain_to_db(g: f32) -> f32 {
    if g <= 1e-4 {
        -80.0
    } else {
        20.0 * g.log10()
    }
}

/// Linear gain of a layer: envelope × its volume.
pub fn layer_gain(l: &Layer, x: f32) -> f32 {
    envelope(l, x) * db_to_gain(l.volume_db)
}

/// Studio-only lane controls (not saved): mute / solo.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneState {
    pub mute: bool,
    pub solo: bool,
}

/// Which lanes are heard: any solo → only soloed lanes; muted lanes never.
pub fn audible(lanes: &[LaneState]) -> Vec<bool> {
    let any_solo = lanes.iter().any(|l| l.solo);
    lanes.iter().map(|l| !l.mute && (!any_solo || l.solo)).collect()
}

/// Parameter values for a preview: `intensity` + custom parameters (defaults unless given).
pub fn param_values(p: &MusicProject, intensity: f32, overrides: &BTreeMap<String, f32>) -> BTreeMap<String, f32> {
    let mut m: BTreeMap<String, f32> = p.parameters.iter().map(|q| (q.id.clone(), q.default)).collect();
    m.insert(INTENSITY.into(), intensity);
    for (k, v) in overrides {
        m.insert(k.clone(), *v);
    }
    m
}

/// Per-layer gains the studio preview player uses (mute/solo applied).
pub fn preview_gains(cue: &Cue, params: &BTreeMap<String, f32>, lanes: &[LaneState], master: f32) -> Vec<f32> {
    let hear = audible(&pad(lanes, cue.layers.len()));
    cue.layers
        .iter()
        .zip(hear)
        .map(|(l, on)| if on { layer_gain(l, params.get(&l.param).copied().unwrap_or(0.0)) * master.max(0.0) } else { 0.0 })
        .collect()
}

fn pad(lanes: &[LaneState], n: usize) -> Vec<LaneState> {
    let mut v = lanes.to_vec();
    v.resize(n, LaneState::default());
    v
}

/// Layers heard at `x` (envelope above 5 %) — "At 0.65: drums, bass, lead".
pub fn audible_layers(cue: &Cue, params: &BTreeMap<String, f32>) -> Vec<String> {
    cue.layers.iter().filter(|l| envelope(l, params.get(&l.param).copied().unwrap_or(0.0)) > 0.05).map(|l| l.id.clone()).collect()
}

/// Exponential smoothing toward `target` (time constant `tau_s`; 0 = jump).
pub fn smooth(current: f32, target: f32, dt_s: f32, tau_s: f32) -> f32 {
    if tau_s <= 0.0 || dt_s <= 0.0 {
        return if tau_s <= 0.0 { target } else { current };
    }
    current + (target - current) * (1.0 - (-dt_s / tau_s).exp())
}

#[cfg(test)]
mod tests {
    use super::super::{template, Layer, Template};
    use super::*;

    #[test]
    fn curves() {
        for c in Curve::ALL {
            assert_eq!(shape(0.0, c), 0.0);
            assert!((shape(1.0, c) - 1.0).abs() < 1e-6);
            assert!(shape(0.5, c) > 0.0 && shape(0.5, c) < 1.0);
        }
        assert!((shape(0.5, Curve::EqualPower) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!((shape(0.25, Curve::Smooth) - 0.15625).abs() < 1e-6);
    }

    #[test]
    fn envelopes_follow_the_range() {
        let mut l = Layer::new("drums", "drums", 0.4, 0.8);
        l.fade = 0.2;
        l.curve = Curve::Linear;
        assert_eq!(envelope(&l, 0.1), 0.0);
        assert!((envelope(&l, 0.3) - 0.5).abs() < 1e-6, "half way up the fade-in");
        assert_eq!(envelope(&l, 0.5), 1.0);
        assert!((envelope(&l, 0.9) - 0.5).abs() < 1e-6, "half way down the fade-out");
        assert_eq!(envelope(&l, 1.0), 0.0);
        let base = Layer::new("pads", "pads", 0.0, 1.0);
        assert_eq!(envelope(&base, 0.0), 1.0, "a 0–1 layer is always on");
        l.fade = 0.0;
        assert_eq!(envelope(&l, 0.39), 0.0);
        assert_eq!(envelope(&l, 0.4), 1.0, "no fade = hard switch");
    }

    #[test]
    fn gains_mute_solo_and_volume() {
        let mut p = template(Template::Action, "M");
        p.cues[1].layers[0].volume_db = -6.0;
        let cue = &p.cues[1]; // bass 0–1, drums 0.3–1, lead 0.6–1
        let params = param_values(&p, 0.55, &BTreeMap::new());
        let g = preview_gains(cue, &params, &[], 1.0);
        assert!((g[0] - db_to_gain(-6.0)).abs() < 1e-6);
        assert_eq!(g[1], 1.0);
        assert!(g[2] > 0.0 && g[2] < 1.0, "lead fading in at 0.55 (min 0.6, fade 0.1)");
        let solo = [LaneState { solo: true, ..Default::default() }, LaneState::default(), LaneState::default()];
        assert_eq!(preview_gains(cue, &params, &solo, 1.0)[1..], [0.0, 0.0]);
        let mute = [LaneState::default(), LaneState { mute: true, solo: false }];
        assert_eq!(preview_gains(cue, &params, &mute, 1.0)[1], 0.0);
        assert_eq!(audible_layers(cue, &param_values(&p, 0.1, &BTreeMap::new())), vec!["bass"]);
        assert!((db_to_gain(gain_to_db(0.5)) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn custom_parameters_drive_their_layers() {
        let p = template(Template::Ambient, "A");
        let cue = &p.cues[0];
        let mut o = BTreeMap::new();
        let calm = preview_gains(cue, &param_values(&p, 1.0, &o), &[], 1.0);
        assert_eq!(calm[2], 0.0, "danger defaults to 0");
        o.insert("danger".to_owned(), 1.0);
        let scary = preview_gains(cue, &param_values(&p, 1.0, &o), &[], 1.0);
        assert_eq!(scary[2], 1.0);
    }

    #[test]
    fn smoothing() {
        assert_eq!(smooth(0.0, 1.0, 0.1, 0.0), 1.0);
        let a = smooth(0.0, 1.0, 1.0, 1.0);
        assert!((a - (1.0 - (-1.0f32).exp())).abs() < 1e-6);
        let mut v = 0.0;
        for _ in 0..600 {
            v = smooth(v, 1.0, 1.0 / 60.0, 1.5);
        }
        assert!(v > 0.99);
    }
}
