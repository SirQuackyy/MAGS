//! A mix describes the player gains and linked sources, not audible output.
use std::collections::BTreeMap;
use studio_core::music::{mix, Cue};

pub(super) struct Mix {
    pub levels: Vec<Option<f32>>,
    pub summary: String,
}

pub(super) fn describe(
    cue: &Cue,
    params: &BTreeMap<String, f32>,
    lanes: &BTreeMap<String, mix::LaneState>,
    ready: impl Fn(&str) -> bool,
) -> Mix {
    let switches: Vec<_> = cue
        .layers
        .iter()
        .map(|l| lanes.get(&l.id).copied().unwrap_or_default())
        .collect();
    let gains = mix::preview_gains(cue, params, &switches, 1.0);
    let mut active = Vec::new();
    let mut unlinked = 0;
    let mut unavailable = 0;
    let levels = cue
        .layers
        .iter()
        .zip(gains)
        .map(|(layer, gain)| {
            if layer.file.is_empty() {
                unlinked += 1;
                return None;
            }
            if !ready(&layer.file) {
                unavailable += 1;
                return None;
            }
            if gain > 0.0 {
                active.push(layer.id.as_str());
            }
            Some(gain)
        })
        .collect();
    let mut summary = if active.is_empty() {
        "No active stems".to_string()
    } else {
        format!("In mix   {}", active.join(", "))
    };
    if unlinked > 0 {
        summary.push_str(&format!("   ·   {unlinked} unlinked"));
    }
    if unavailable > 0 {
        summary.push_str(&format!("   ·   {unavailable} loading or unavailable"));
    }
    Mix { levels, summary }
}

#[test]
fn status_respects_unlinked_and_unavailable_stems_mute_solo_and_gain() {
    use studio_core::music::{template, Template};
    let mut project = template(Template::Action, "Example");
    let params = mix::param_values(&project, 0.8, &BTreeMap::new());
    let cue = &mut project.cues[0];
    let mut lanes = BTreeMap::new();
    assert_eq!(
        describe(cue, &params, &lanes, |_| true).summary,
        "No active stems   ·   3 unlinked"
    );
    for l in &mut cue.layers {
        l.file = format!("{}.wav", l.id);
    }
    cue.layers[0].volume_db = -6.;
    let ready = |path: &str| path != "percussion.wav";
    let all = describe(cue, &params, &lanes, ready);
    assert!(all.summary.contains("pads, melody"));
    assert!(all.summary.contains("1 loading or unavailable"));
    assert!((all.levels[0].unwrap() - 0.501).abs() < 0.002);
    lanes.insert(
        "pads".into(),
        mix::LaneState {
            mute: true,
            solo: true,
        },
    );
    let silent = describe(cue, &params, &lanes, ready);
    assert_eq!(silent.levels, vec![Some(0.), Some(0.), None]);
    assert!(silent.summary.starts_with("No active stems"));
    lanes.get_mut("pads").unwrap().mute = false;
    assert_eq!(
        describe(cue, &params, &lanes, |_| true).summary,
        "In mix   pads"
    );
}
