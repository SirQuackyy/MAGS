//! What gameplay code calls to drive the music (`music_hooks`, "Copy gameplay hooks").

use super::{MusicProject, INTENSITY};
use serde_json::{json, Value};

/// C# snippet with the project's real state / stinger / parameter names.
pub fn snippet(p: &MusicProject) -> String {
    let first = |v: &[String], d: &str| v.first().cloned().unwrap_or_else(|| d.to_owned());
    let states: Vec<String> = p.states.iter().map(|s| s.id.clone()).collect();
    let stingers: Vec<String> = p.stingers.iter().map(|s| s.id.clone()).collect();
    let combat = states.iter().find(|s| s.contains("combat") || s.contains("battle")).cloned().unwrap_or_else(|| first(&states, "combat"));
    let mut s = String::new();
    s.push_str("using Game.Starter.Music;\n\n");
    s.push_str(&format!(
        "// Music project “{}” (Design/music/{}.toml). Put one MusicDirector in your first scene\n// with the {} MusicSet asset (Build into Unity creates it under {}).\n\n",
        p.name,
        p.name,
        p.name,
        p.audio_dir()
    ));
    s.push_str(&format!("// switch state — the transition rules decide when (beat/bar/phrase) and how it blends\nMusicDirector.Instance.SetState(\"{combat}\");\n"));
    if !states.is_empty() {
        s.push_str(&format!("// states: {}\n", states.join(", ")));
    }
    s.push_str(&format!(
        "\n// 0..1 — how intense the current state sounds (layers fade in/out; smoothed over {} s)\nMusicDirector.Instance.SetIntensity(threat);\n",
        super::fmt_num(p.smoothing_s)
    ));
    for q in &p.parameters {
        s.push_str(&format!("MusicDirector.Instance.SetParameter(\"{}\", value01);\n", q.id));
    }
    if !stingers.is_empty() {
        s.push_str(&format!("\n// one-shot accent on the next beat/bar\nMusicDirector.Instance.TriggerStinger(\"{}\");\n// stingers: {}\n", stingers[0], stingers.join(", ")));
    }
    s.push_str("\n// sync gameplay to the music\nMusicDirector.Instance.OnBeat += beatInBar => { /* pulse UI, footsteps… */ };\nMusicDirector.Instance.OnBar += bar => { /* spawn waves on the downbeat */ };\nMusicDirector.Instance.OnStateChanged += (from, to) => { };\n");
    s.push_str("\n// no code needed for areas: add a MusicZone (trigger collider) and pick the state.\n");
    s
}

/// Structured version for agents (`music_hooks`).
pub fn hooks_json(p: &MusicProject) -> Value {
    json!({
        "namespace": super::RUNTIME_NAMESPACE,
        "entry": "MusicDirector.Instance",
        "states": p.states.iter().map(|s| json!({"id": s.id, "cue": s.cue, "intensityRange": [s.min, s.max]})).collect::<Vec<_>>(),
        "defaultState": p.default_state,
        "stingers": p.stingers.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        "parameters": std::iter::once(INTENSITY.to_owned()).chain(p.parameters.iter().map(|q| q.id.clone())).collect::<Vec<_>>(),
        "calls": {
            "SetState(string id)": "switch state; rules decide sync + crossfade (unknown id → warning in the console)",
            "SetIntensity(float value01)": "smoothed; clamped to the state's range",
            "SetIntensity(float value01, float smoothingSeconds)": "custom smoothing (0 = jump)",
            "SetParameter(string id, float value01)": "custom parameters",
            "TriggerStinger(string id)": "one-shot on its beat/bar grid",
            "OnBeat (Action<int beatInBar>)": "fires on every beat of the playing cue",
            "OnBar (Action<int bar>)": "fires on every downbeat",
            "OnStateChanged (Action<string from, string to>)": "when the music actually switches",
        },
        "components": {
            "MusicDirector": "one per game (DontDestroyOnLoad by default), holds the MusicSet asset",
            "MusicZone": "trigger collider → SetState on enter (optional: back to the previous state on exit)",
        },
        "snippet": snippet(p),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{template, Template};
    use super::*;

    #[test]
    fn snippet_uses_real_names() {
        let p = template(Template::Action, "Main");
        let s = snippet(&p);
        assert!(s.contains("SetState(\"combat\")") && s.contains("TriggerStinger(\"alert\")") && s.contains("explore, tension, combat, victory"), "{s}");
        let a = template(Template::Ambient, "Calm");
        assert!(snippet(&a).contains("SetParameter(\"danger\""));
        let j = hooks_json(&a);
        assert_eq!(j["parameters"], json!(["intensity", "danger"]));
        assert_eq!(j["defaultState"], "day");
    }
}
