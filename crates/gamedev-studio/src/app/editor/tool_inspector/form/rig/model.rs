//! Read-only camera plans. No Unity, accounts, write path or project handles.
use serde_json::Value;
use studio_core::camera_rig::{self as rig, BlendStyle, CameraSet, RigPlan};

pub(in crate::app::editor::tool_inspector::form) struct Report {
    pub plan: RigPlan,
    pub preset: Option<usize>,
    pub from: usize,
    pub to: usize,
    pub aspect: usize,
    pub quarter: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Preset(usize),
    Target(usize),
    Aspect(usize),
    Quarter(usize),
    Reverse,
}

impl Report {
    pub fn read(payload: &str) -> Result<Self, &'static str> {
        let args: Value = serde_json::from_str(payload).map_err(|_| "Check the input JSON.")?;
        let set = match args["action"].as_str() {
            Some("presets") => return Self::example(0),
            Some("from_preset") => {
                let id = args["preset"].as_str().ok_or("Choose a built-in preset.")?;
                rig::preset_set(id, args["name"].as_str().unwrap_or(""))
                    .map_err(|_| "Unknown preset. Choose presets to explore the built-in rigs.")?
            }
            Some("validate" | "save") => match (args["toml"].as_str(), args.get("set")) {
                (Some(t), None) => rig::parse(t).map_err(|_| "Check the camera TOML.")?,
                (None, Some(obj)) => serde_json::from_value(obj.clone())
                    .map_err(|_| "Check the camera set fields.")?,
                _ => return Err("Choose one camera source, either TOML or a set object."),
            },
            _ => return Err("Choose presets for an example or validate to inspect a camera set."),
        };
        Self::new(set, None)
    }

    fn example(index: usize) -> Result<Self, &'static str> {
        let p = rig::PRESETS.get(index).ok_or("Unknown preset.")?;
        Self::new(
            rig::parse(p.toml).map_err(|_| "Unable to load this preset.")?,
            Some(index),
        )
    }

    fn new(set: CameraSet, preset: Option<usize>) -> Result<Self, &'static str> {
        if set.rigs.len() > 32 || set.transitions.len() > 128 {
            return Err("Framing previews support up to 32 rigs and 128 transitions.");
        }
        let plan =
            rig::plan(&set).map_err(|_| "Check rig IDs, targets, lens values and transitions.")?;
        let from = plan
            .rigs
            .iter()
            .position(|r| r.id == plan.default_state)
            .ok_or("Choose a starting rig.")?;
        let to = (from + 1) % plan.rigs.len();
        if !(0.05..=20.).contains(&plan.aspect)
            || plan.rigs.iter().any(|r| {
                let s = &r.settings;
                rig::view_size(s, plan.aspect.max(16. / 9.))
                    .iter()
                    .any(|d| !d.is_finite() || *d <= 0.)
                    || s.screen_position
                        .iter()
                        .chain(&s.dead_zone)
                        .chain(&s.soft_zone)
                        .any(|n| !n.is_finite())
            })
        {
            return Err("Check the aspect and camera dimensions.");
        }
        Ok(Self {
            plan,
            preset,
            from,
            to,
            aspect: 0,
            quarter: 4,
        })
    }

    pub(super) fn apply(&mut self, change: Change) -> bool {
        match change {
            Change::Preset(index) if self.preset.is_some() => {
                let Ok(mut next) = Self::example(index) else {
                    return false;
                };
                next.aspect = self.aspect;
                *self = next;
            }
            Change::Target(index) if index < self.plan.rigs.len() => {
                self.to = index;
                self.quarter = 4;
            }
            Change::Aspect(index) if index <= 3 => self.aspect = index,
            Change::Quarter(index) if index <= 4 && self.from != self.to => self.quarter = index,
            Change::Reverse if self.from != self.to => {
                std::mem::swap(&mut self.from, &mut self.to);
                self.quarter = 4;
            }
            _ => return false,
        }
        true
    }

    pub fn ratio(&self) -> f32 {
        [self.plan.aspect, 16. / 9., 1., 9. / 16.][self.aspect]
    }

    pub fn blend(&self) -> (BlendStyle, f32, f32) {
        if self.from == self.to {
            return (BlendStyle::Cut, 0., 1.);
        }
        let (style, seconds) = rig::blend_between(
            &self.plan,
            &self.plan.rigs[self.from].id,
            &self.plan.rigs[self.to].id,
        );
        let weight = if seconds <= 0. {
            1.
        } else {
            style.weight(self.quarter as f32 / 4.)
        };
        (style, seconds, weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preset_aspects_and_transition_weights_follow_the_camera_director() {
        let mut r = Report::read(r#"{"action":"presets"}"#).unwrap();
        assert_eq!(r.plan.rigs[r.from].id, "explore");
        let aim = r.plan.rigs.iter().position(|x| x.id == "aim").unwrap();
        assert!(r.apply(Change::Target(aim)) && r.apply(Change::Quarter(2)));
        assert_eq!(r.blend(), (BlendStyle::EaseOut, 0.15, 0.75));
        assert!(r.apply(Change::Reverse));
        assert_eq!(r.blend().1, 0.25);
        for i in 0..rig::PRESETS.len() {
            assert!(r.apply(Change::Preset(i)));
            for j in 0..=3 {
                assert!(r.apply(Change::Aspect(j)));
                let [x, y] = rig::view_size(&r.plan.rigs[r.to].settings, r.ratio());
                assert!((x / y - r.ratio()).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn one_rig_never_invents_a_transition_and_draft_sources_stay_separate() {
        let mut r =
            Report::read(r#"{"action":"from_preset","preset":"tight-platformer"}"#).unwrap();
        assert!(!r.apply(Change::Preset(0)));
        assert!(r.apply(Change::Target(r.from)));
        assert!(!r.apply(Change::Reverse) && !r.apply(Change::Quarter(2)));
        assert!(!r.apply(Change::Target(usize::MAX)) && !r.apply(Change::Aspect(4)));
        let toml = rig::PRESETS[0].toml;
        let set: Value = serde_json::to_value(rig::parse(toml).unwrap()).unwrap();
        for args in [
            json!({"action":"validate","toml":toml}),
            json!({"action":"save","set":set}),
        ] {
            let draft = Report::read(&args.to_string()).unwrap();
            assert_eq!(draft.plan, Report::example(0).unwrap().plan);
            assert_eq!(draft.preset, None);
        }
        for bad in [
            json!({"action":"save","set":set,"toml":toml}),
            json!({"action":"validate","set":{"rig":[]}}),
            json!({"action":"from_preset","preset":"unknown"}),
            json!({"action":"get","name":"player"}),
        ] {
            assert!(Report::read(&bad.to_string()).is_err());
        }
    }
}
