//! Beat / bar / phrase math for transitions and stingers. Times are seconds on one clock (the
//! Unity runtime uses `AudioSettings.dspTime`); a cue's *anchor* is the time of its first downbeat.
//! `MusicTiming.cs` in the `adaptive-music` starter kit implements the same formulas.

use super::{Cue, MusicProject, Sync, Transition};

/// Scheduling needs a little lead time (the runtime schedules ~0.1 s ahead).
pub const MIN_LEAD_S: f64 = 0.05;
/// Used when no rule matches a state change (same as the runtime).
pub const DEFAULT_SYNC: Sync = Sync::NextBar;
pub const DEFAULT_CROSSFADE_S: f64 = 1.0;

pub fn beat_len(bpm: f64) -> f64 {
    if bpm <= 0.0 {
        0.5
    } else {
        60.0 / bpm
    }
}

pub fn bar_len(bpm: f64, beats_per_bar: u32) -> f64 {
    beat_len(bpm) * beats_per_bar.max(1) as f64
}

/// Grid size of a sync mode (0 = immediate).
pub fn grid_len(sync: Sync, bpm: f64, beats_per_bar: u32, phrase_bars: u32) -> f64 {
    match sync {
        Sync::Immediate => 0.0,
        Sync::NextBeat => beat_len(bpm),
        Sync::NextBar => bar_len(bpm, beats_per_bar),
        Sync::EndOfPhrase => bar_len(bpm, beats_per_bar) * phrase_bars.max(1) as f64,
    }
}

/// First grid line at or after `now + lead`, counted from `anchor`. Before the anchor the
/// anchor itself is the next line.
pub fn next_boundary(now: f64, anchor: f64, grid: f64, lead: f64) -> f64 {
    let t = now + lead;
    if grid <= 0.0 {
        return t;
    }
    if t <= anchor {
        return anchor;
    }
    let k = ((t - anchor) / grid - 1e-9).ceil();
    anchor + k * grid
}

/// Position of `t` in a cue started at `anchor`: (bar, beat-in-bar, fraction of the beat), all
/// 0-based; looping cues wrap every `bars` bars.
pub fn position(t: f64, anchor: f64, cue: &Cue) -> (u32, u32, f64) {
    let beat = beat_len(cue.bpm as f64);
    let mut e = (t - anchor).max(0.0);
    if cue.looped {
        let len = cue.length_s();
        if len > 0.0 {
            e %= len;
        }
    }
    let beats = e / beat;
    let whole = beats.floor();
    let bpb = cue.beats_per_bar.max(1) as f64;
    ((whole / bpb).floor() as u32, (whole % bpb) as u32, beats - whole)
}

/// What happens when the music changes state.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionPlan {
    /// The switch point (a beat/bar/phrase line of the current cue, or now + lead).
    pub switch_at: f64,
    /// Old music fades from full to silent over `[switch_at, fade_out_end]`.
    pub fade_out_end: f64,
    /// New cue's first downbeat (later than `switch_at` when a segment plays first).
    pub new_cue_at: f64,
    /// New music fades in over `[new_cue_at, fade_in_end]` (equal to `new_cue_at` = no fade).
    pub fade_in_end: f64,
    pub stinger_at: Option<f64>,
    pub segment_at: Option<f64>,
    pub rule: Transition,
}

/// Plan the change to `to_state` at `now`. `current` is the playing cue and its anchor (None =
/// nothing plays yet: start right away). `segment_len` is the via-segment's length when used.
pub fn plan_transition(p: &MusicProject, from_state: &str, to_state: &str, current: Option<(&Cue, f64)>, now: f64) -> TransitionPlan {
    let rule = p.rule_for(from_state, to_state).cloned().unwrap_or_else(|| Transition::new(from_state, to_state, DEFAULT_SYNC, DEFAULT_CROSSFADE_S as f32));
    let switch_at = match current {
        None => now + MIN_LEAD_S,
        Some((cue, anchor)) => {
            let grid = grid_len(rule.sync, cue.bpm as f64, cue.beats_per_bar, rule.phrase_bars);
            next_boundary(now, anchor, grid, MIN_LEAD_S)
        }
    };
    let fade = (rule.crossfade_s.max(0.0)) as f64;
    let segment = rule.via_segment.as_deref().and_then(|s| p.cue(s));
    let (segment_at, new_cue_at) = match segment {
        Some(seg) => (Some(switch_at), switch_at + seg.length_s()),
        None => (None, switch_at),
    };
    let stinger_at = rule.via_stinger.as_ref().filter(|s| p.stinger(s).is_some()).map(|_| switch_at);
    // With a segment the old music ends under the segment; the new cue starts at full volume.
    let fade_in_end = if segment.is_some() || current.is_none() { new_cue_at } else { new_cue_at + fade };
    TransitionPlan { switch_at, fade_out_end: switch_at + fade, new_cue_at, fade_in_end, stinger_at, segment_at, rule }
}

/// When a stinger fired at `now` plays: on the stinger's grid of the playing cue.
pub fn stinger_time(sync: Sync, current: Option<(&Cue, f64)>, now: f64) -> f64 {
    match current {
        None => now + MIN_LEAD_S,
        Some((cue, anchor)) => next_boundary(now, anchor, grid_len(sync, cue.bpm as f64, cue.beats_per_bar, 1), MIN_LEAD_S),
    }
}

/// Human description of a rule, for the state graph ("next bar · 0.5 s crossfade · via alert").
pub fn describe(rule: &Transition) -> String {
    let mut parts = vec![match rule.sync {
        Sync::EndOfPhrase => format!("end of {}-bar phrase", rule.phrase_bars),
        s => s.label().to_lowercase(),
    }];
    if rule.crossfade_s > 0.0 {
        parts.push(format!("{} s crossfade", super::fmt_num(rule.crossfade_s)));
    } else {
        parts.push("hard cut".into());
    }
    if let Some(s) = &rule.via_stinger {
        parts.push(format!("stinger {s}"));
    }
    if let Some(s) = &rule.via_segment {
        parts.push(format!("then {s}"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::super::{template, Template};
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn boundaries() {
        // 120 BPM: beat 0.5 s, bar 2 s
        assert!(close(next_boundary(10.0, 10.0, 0.5, 0.05), 10.5));
        assert!(close(next_boundary(10.3, 10.0, 0.5, 0.05), 10.5));
        assert!(close(next_boundary(10.46, 10.0, 0.5, 0.05), 11.0), "too close to schedule → the line after");
        assert!(close(next_boundary(11.0 - 0.05, 10.0, 0.5, 0.05), 11.0), "exactly on the line counts");
        assert!(close(next_boundary(3.0, 10.0, 2.0, 0.05), 10.0), "before the anchor → the anchor");
        assert!(close(next_boundary(10.0, 10.0, 0.0, 0.05), 10.05), "immediate");
        assert!(close(grid_len(Sync::EndOfPhrase, 120.0, 4, 4), 8.0));
        assert!(close(grid_len(Sync::NextBar, 90.0, 3, 4), 2.0));
    }

    #[test]
    fn positions_wrap_in_looping_cues() {
        let p = template(Template::Action, "M");
        let combat = p.cue("combat").unwrap(); // 140 BPM, 8 bars
        let beat = 60.0 / 140.0;
        assert_eq!(position(5.0, 5.0, combat), (0, 0, 0.0));
        let (bar, b, f) = position(5.0 + beat * 5.5, 5.0, combat);
        assert_eq!((bar, b), (1, 1));
        assert!((f - 0.5).abs() < 1e-6);
        let (bar, _, _) = position(5.0 + combat.length_s() + beat * 4.5, 5.0, combat);
        assert_eq!(bar, 1, "wrapped after 8 bars");
    }

    #[test]
    fn transition_plans() {
        let p = template(Template::Action, "M");
        let explore = p.cue("explore").unwrap(); // 100 BPM, bar = 2.4 s
        // * → combat: next bar, 0.5 s crossfade, via the alert stinger
        let t = plan_transition(&p, "explore", "combat", Some((explore, 0.0)), 3.0);
        assert!(close(t.switch_at, 4.8));
        assert!(close(t.fade_out_end, 5.3));
        assert!(close(t.new_cue_at, 4.8) && close(t.fade_in_end, 5.3));
        assert_eq!(t.stinger_at, Some(t.switch_at));
        // combat → explore: end of a 4-bar phrase (140 BPM → 4 bars = 6.857 s), 2 s crossfade
        let combat = p.cue("combat").unwrap();
        let t = plan_transition(&p, "combat", "explore", Some((combat, 1.0)), 2.0);
        assert!(close(t.switch_at, 1.0 + 4.0 * 4.0 * 60.0 / 140.0));
        // nothing playing → start now (+lead), no fade-in
        let t = plan_transition(&p, "", "explore", None, 7.0);
        assert!(close(t.switch_at, 7.05) && close(t.fade_in_end, t.new_cue_at));
        // no rule → default next bar + 1 s
        let t = plan_transition(&p, "victory", "explore", Some((p.cue("victory").unwrap(), 0.0)), 0.2);
        assert_eq!(t.rule.sync, DEFAULT_SYNC);
        assert!(close(t.switch_at, 60.0 / 140.0 * 4.0));
    }

    #[test]
    fn segments_delay_the_new_cue() {
        let mut p = template(Template::Action, "M");
        p.transitions[0].via_segment = Some("victory".into()); // 2 bars at 140 BPM
        let explore = p.cue("explore").unwrap().clone();
        let t = plan_transition(&p, "explore", "combat", Some((&explore, 0.0)), 0.0);
        assert_eq!(t.segment_at, Some(t.switch_at));
        assert!(close(t.new_cue_at - t.switch_at, 2.0 * 4.0 * 60.0 / 140.0));
        assert!(close(t.fade_in_end, t.new_cue_at), "after a segment the cue starts at full volume");
        assert_eq!(describe(&t.rule), "next bar · 0.5 s crossfade · stinger alert · then victory");
    }

    #[test]
    fn stingers_land_on_their_grid() {
        let p = template(Template::Action, "M");
        let explore = p.cue("explore").unwrap(); // beat 0.6 s
        assert!(close(stinger_time(Sync::NextBeat, Some((explore, 0.0)), 1.0), 1.2));
        assert!(close(stinger_time(Sync::NextBar, Some((explore, 0.0)), 1.0), 2.4));
        assert!(close(stinger_time(Sync::Immediate, None, 1.0), 1.05));
    }
}
