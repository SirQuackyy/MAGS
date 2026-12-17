//! One take in memory. Never asks a provider for audio, materializes a WAV,
//! runs mastering or allocates a complete batch on behalf of a preview.
use serde_json::Value;
use studio_media::{audio::PcmBuffer, player::audition::Clip, sfx};

pub(super) struct Take {
    pub clip: Clip,
    pub wave: sfx::Wave,
}

#[derive(Clone)]
pub(super) struct Plan {
    pub options: sfx::GenerateOptions,
    pub pinned: bool,
    pub master: bool,
}

impl Plan {
    pub fn parse(data: &str) -> Result<Self, &'static str> {
        if data.len() > super::contracts::MAX_BYTES {
            return Err("Shorten the input draft.");
        }
        let args: Value = serde_json::from_str(data).map_err(|_| "Check the input JSON.")?;
        let preset = args["preset"]
            .as_str()
            .and_then(sfx::Preset::parse)
            .ok_or("Choose an effect preset.")?;
        let name = args["name"].as_str().unwrap_or(preset.name()).to_owned();
        let explicit = args
            .get("seed")
            .map(|v| v.as_u64().ok_or("Use a nonnegative whole seed."))
            .transpose()?;
        let seed = explicit.unwrap_or_else(|| sfx::default_seed(&name, None));
        let count = args
            .get("variations")
            .map(|v| {
                v.as_u64()
                    .filter(|v| (1..=32).contains(v))
                    .ok_or("Choose 1 to 32 takes.")
            })
            .transpose()?
            .unwrap_or(4);
        let scale = args
            .get("durationScale")
            .map(|v| {
                v.as_f64()
                    .filter(|v| (0.25..=4.).contains(v))
                    .ok_or("Duration scale must be between 0.25 and 4.")
            })
            .transpose()?
            .unwrap_or(1.);
        if let Some(params) = args.get("params") {
            for (key, v) in params.as_object().ok_or("Use a parameter object.")? {
                if key == "wave" {
                    if !matches!(v.as_str(), Some("sine" | "saw" | "noise" | "square")) {
                        return Err("Choose sine, saw, noise or square.");
                    }
                } else if !v.as_f64().is_some_and(|x| (-1.0..=1.0).contains(&x)) {
                    return Err("Use normalized sound parameters between −1 and 1.");
                }
            }
        }
        Ok(Self {
            options: sfx::GenerateOptions {
                preset,
                name,
                seed,
                variations: count as u32,
                duration_scale: scale as f32,
                overrides: args.get("params").cloned(),
            },
            pinned: explicit.is_some(),
            master: args["master"].as_bool().unwrap_or(true),
        })
    }

    pub fn render(&self, index: u32) -> Result<Take, &'static str> {
        if index >= self.options.variations {
            return Err("Choose a take from this batch.");
        }
        let (samples, params, _) =
            sfx::render(&self.options, index).map_err(|_| "Check parameter names and values.")?;
        if !(441..=6 * sfx::SAMPLE_RATE as usize).contains(&samples.len()) {
            return Err("This take is too short. Try another seed.");
        }
        let clip = Clip::from_pcm(PcmBuffer {
            sample_rate: sfx::SAMPLE_RATE,
            channels: 1,
            samples,
        })
        .map_err(|_| "This take could not be measured.")?;
        Ok(Take {
            clip,
            wave: params.wave,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn raw_preview_and_procedural_generator_share_the_entire_signal() {
        let plan=Plan::parse(r#"{"preset":"coin","seed":91,"variations":3,"durationScale":1.5,"params":{"wave":"sine"}}"#).unwrap();
        assert!(plan.pinned && plan.master);
        let mut peaks = vec![];
        for index in [0, 2] {
            let take = plan.render(index).unwrap();
            assert_eq!(take.wave, sfx::Wave::Sine);
            let expected = sfx::render(&plan.options, index).unwrap().0;
            let (_, stream) = take.clip.stream(None, false);
            assert_eq!(stream.collect::<Vec<_>>(), expected);
            assert_eq!(take.clip.stats.duration_s, expected.len() as f64 / 44100.);
            peaks.push(take.clip.envelope);
        }
        assert_ne!(peaks[0], peaks[1]);
        assert!(plan.render(3).is_err());
    }

    #[test]
    fn workflow_identity_requires_a_pinned_seed_for_reproduction() {
        let a = Plan::parse(r#"{"preset":"blip","name":"pier","master":false}"#).unwrap();
        assert!(!a.pinned && !a.master);
        assert_eq!(a.options.variations, 4);
        assert_eq!(a.options.seed, sfx::default_seed("pier", None));
        assert_ne!(a.options.seed, sfx::default_seed("pier", Some("level")));
        let b = Plan::parse(
            &json!({"preset":"blip","name":"different","seed":a.options.seed}).to_string(),
        )
        .unwrap();
        assert!(b.pinned);
        assert_eq!(
            a.render(0).unwrap().clip.envelope,
            b.render(0).unwrap().clip.envelope
        );
    }

    #[test]
    fn invalid_take_counts_and_parameters_are_never_previewed_as_defaults() {
        for input in [
            json!({"seed":-1}),
            json!({"durationScale":0}),
            json!({"variations":33}),
            json!({"variations":0}),
            json!({"params":{"wave":0}}),
            json!({"params":{"lpfFreq":2.0}}),
            json!({"params":[]}),
        ] {
            let mut payload = input;
            payload["preset"] = json!("coin");
            assert!(Plan::parse(&payload.to_string()).is_err());
        }
        let p = Plan::parse(r#"{"preset":"click","params":{"unknown":0.2}}"#).unwrap();
        assert!(p.render(0).is_err());
    }
}
