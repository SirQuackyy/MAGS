//! Unity offers only exact built-in pairs. The order of the requested card and
//! its companion is defined by the pairing, never by an unchecked client slot.
//! No ordinary Add authorizes two slots.
use super::ui_child::{clean, hash};
use super::*;

pub(super) const URP: &str = "addUrp";
pub(super) const AUDIO: &str = "addAudioFilter";
pub(super) const PARTICLES: &str = "addParticles";

fn class(v: &Value) -> Option<(&str, &str)> {
    let mut parts = clean(v, 1024)?.split(", ");
    Some((parts.next()?, parts.next()?))
}

fn urp_type(offer: &Value) -> Option<&'static str> {
    match (class(&offer["primary"])?, class(&offer["extra"])?) {
        (
            ("UnityEngine.Camera", "UnityEngine.CoreModule"),
            (
                "UnityEngine.Rendering.Universal.UniversalAdditionalCameraData",
                "Unity.RenderPipelines.Universal.Runtime",
            ),
        ) => Some("Camera"),
        (
            ("UnityEngine.Light", "UnityEngine.CoreModule"),
            (
                "UnityEngine.Rendering.Universal.UniversalAdditionalLightData",
                "Unity.RenderPipelines.Universal.Runtime",
            ),
        ) => Some("Light"),
        _ => None,
    }
}

pub(super) fn audio_base(ty: &Value) -> bool {
    class(ty) == Some(("UnityEngine.AudioBehaviour", "UnityEngine.AudioModule"))
}

pub(super) fn audio_filter(ty: &Value) -> Option<&'static str> {
    let (name, "UnityEngine.AudioModule") = class(ty)? else {
        return None;
    };
    Some(match name {
        "UnityEngine.AudioChorusFilter" => "Audio Chorus Filter",
        "UnityEngine.AudioDistortionFilter" => "Audio Distortion Filter",
        "UnityEngine.AudioEchoFilter" => "Audio Echo Filter",
        "UnityEngine.AudioHighPassFilter" => "Audio High Pass Filter",
        "UnityEngine.AudioLowPassFilter" => "Audio Low Pass Filter",
        "UnityEngine.AudioReverbFilter" => "Audio Reverb Filter",
        _ => return None,
    })
}

pub(super) fn particle_name(ty: &Value) -> Option<&'static str> {
    let (name, "UnityEngine.ParticleSystemModule") = class(ty)? else {
        return None;
    };
    match name {
        "UnityEngine.ParticleSystem" => Some("Particle System"),
        "UnityEngine.ParticleSystemRenderer" => Some("Particle System Renderer"),
        _ => None,
    }
}

pub(super) fn ordinary(item: &Value) -> bool {
    item["reason"] == ""
        && !audio_base(&item["type"])
        && particle_name(&item["type"]).is_none()
        && item.get("particlePair").is_none()
        && item.get("audioPair").is_none()
        && item.get("urpPair").is_none()
        && item.get("uiChild").is_none()
}

fn label(pair: &Value, op: &str) -> Option<&'static str> {
    if op == PARTICLES {
        let primary = particle_name(&pair["primary"])?;
        if primary == particle_name(&pair["extra"])?
            || pair["playOnAwake"] != false
            || pair["loop"] != false
        {
            return None;
        }
        Some(primary)
    } else if op == AUDIO {
        if class(&pair["extra"]) != Some(("UnityEngine.AudioSource", "UnityEngine.AudioModule"))
            || pair["playOnAwake"] != false
            || pair["clipAssigned"] != false
        {
            return None;
        }
        audio_filter(&pair["primary"])
    } else if op == URP {
        if clean(&pair["pipelineName"], 128).is_none() || !hash(&pair["pipeline"], 32) {
            return None;
        }
        urp_type(pair)
    } else {
        None
    }
}

fn pair_kind(item: &Value) -> Option<(&'static str, &'static str)> {
    match (
        item.get("audioPair"),
        item.get("urpPair"),
        item.get("particlePair"),
    ) {
        (Some(_), None, None) => Some(("audioPair", AUDIO)),
        (None, Some(_), None) => Some(("urpPair", URP)),
        (None, None, Some(_)) => Some(("particlePair", PARTICLES)),
        _ => None,
    }
}

pub(super) fn grant(q: &Value) -> Option<&Value> {
    let (key, op) = pair_kind(q)?;
    (q["op"] == op).then_some(&q[key])
}

pub(super) fn request(catalog: &Value, item: &Value) -> Option<Value> {
    let (key, op) = pair_kind(item)?;
    let pair = &item[key];
    let label = label(pair, op)?;
    let scene = clean(&pair["scene"], 768)?;
    let query = catalog["query"].as_str()?;
    let rows = catalog["items"].as_array()?;
    if pair.as_object()?.len() != 9
        || pair["version"] != 1
        || item["type"] != pair["primary"]
        || item["name"] != label
        || clean(&item["reason"], 512).is_none()
        || item.get("uiChild").is_some()
        || item.get("prerequisite").is_some()
        || clean(&pair["owner"], 256).is_none()
        || clean(&pair["ownerName"], 256).is_none()
        || !scene.starts_with("Assets/")
        || !scene.ends_with(".unity")
        || !(1..=i32::MAX as u64 - 2).contains(&pair["count"].as_u64()?)
        || !hash(&catalog["sceneSet"], 32)
        || !hash(&catalog["signature"], 64)
        || catalog["treeRevision"].as_u64()? == 0
        || query.encode_utf16().count() > 96
        || query.chars().any(char::is_control)
        || catalog["page"].as_u64()? >= catalog["pages"].as_u64()?
        || rows.len() > 8
        || !rows.contains(item)
        || rows.iter().filter(|r| r["type"] == item["type"]).count() != 1
    {
        return None;
    }
    Some(json!({"op":op,"label":label,"type":item["type"],(key):pair,
        "query":query,"page":catalog["page"],"signature":catalog["signature"],
        "treeRevision":catalog["treeRevision"],"sceneSet":catalog["sceneSet"]}))
}

pub(super) fn reviewed(catalog: &Value, q: &Value) -> bool {
    catalog["items"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|item| item["type"] == q["type"] && request(catalog, item).as_ref() == Some(q))
    })
}

fn same_object(state: &Value, pair: &Value) -> bool {
    let target = &state["selection"];
    state["playing"] == false
        && state["selectionGroup"].is_null()
        && target["prefab"] == false
        && target["hierarchyIssue"].is_null()
        && target["id"] == pair["owner"]
        && target["name"] == pair["ownerName"]
        && target["scene"] == pair["scene"]
        && state["activeScene"] == pair["scene"]
}

pub(super) fn owner(state: &Value, q: &Value) -> bool {
    grant(q).is_some_and(|pair| same_object(state, pair))
        && state["sceneSet"] == q["sceneSet"]
        && state["treeRevision"] == q["treeRevision"]
}

pub(super) fn matches(before: &Value, args: &Value, state: &Value) -> bool {
    let Some(pair) = grant(args) else {
        return false;
    };
    let audio = args["op"] == AUDIO;
    let particles = args["op"] == PARTICLES;
    let second =
        audio || particles && particle_name(&pair["primary"]) == Some("Particle System Renderer");
    let page = &state["inspector"];
    let primary = &page["added"];
    let extra = &primary["companion"];
    let (Some(count), Some(epoch), Some(extra_key), Some((extra_type, _))) = (
        before["count"].as_u64(),
        state["epoch"].as_str(),
        clean(&extra["key"], 1024),
        class(&extra["type"]),
    ) else {
        return false;
    };
    if count == 0
        || count > i32::MAX as u64 - 2
        || pair["count"] != count
        || label(pair, args["op"].as_str().unwrap_or_default()).is_none()
        || args["type"] != pair["primary"]
        || args["id"] != pair["owner"]
        || !same_object(state, pair)
        || state["dirty"] != true
        || state["selection"]["dirty"] != true
        || !state["inspectorError"].is_null()
        || !hash(&page["signature"], 64)
        || primary["slot"] != count + if second { 2 } else { 1 }
        || extra["slot"] != count + if second { 1 } else { 2 }
        || (audio && (extra["playOnAwake"] != false || extra["clipAssigned"] != false))
        || (particles && primary["particleDefaults"] != json!({"loop":false,"playOnAwake":false}))
        || extra["type"] != pair["extra"]
        || extra_key == primary["key"]
        || !extra_key
            .strip_prefix(epoch)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|key| !key.is_empty())
        || before["components"]
            .as_array()
            .is_none_or(|v| v.iter().any(|r| r["key"] == extra_key))
        || !added::matches_delta(before, args, state, 2)
    {
        return false;
    }
    let Some(rows) = page["components"].as_array() else {
        return false;
    };
    let companion_slot = count + if second { 1 } else { 2 };
    let mut seen = 0;
    for (i, row) in rows.iter().enumerate() {
        if row["key"] == extra_key
            || row["type"] == extra_type
            || ui::slot_number(page, i) == Some(companion_slot)
        {
            if row["key"] != extra_key
                || row["type"] != extra_type
                || row["missing"] != false
                || ui::slot_number(page, i) != Some(companion_slot)
            {
                return false;
            }
            seen += 1;
        }
    }
    // After slot eight the second component is first on the next page.
    // Its key and ordinal still have to be present in the Editor receipt.
    seen == usize::from((count + 1) % 8 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCENE: &str = "Assets/Scene.unity";

    fn page(kind: &str, count: u64) -> Value {
        let primary = format!("UnityEngine.{kind}, UnityEngine.CoreModule, Version=0.0.0.0");
        let extra=format!("UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data, Unity.RenderPipelines.Universal.Runtime, Version=0.0.0.0");
        json!({"query":kind, "page":0, "pages":1, "sceneSet":"c".repeat(32), "treeRevision":7, "signature":"a".repeat(64),
            "items":[{"type":primary,"name":kind,"reason":"Requires URP.",
            "urpPair":{"version":1,"primary":primary,"extra":extra,"owner":"board","ownerName":"Board","scene":SCENE,
            "pipeline":"e".repeat(32),"pipelineName":"Pier Pipeline","count":count}}]})
    }

    fn source() -> Value {
        json!({"selection":{"id":"board","scene":SCENE,"name":"Board","prefab":false,"dirty":true},
            "activeScene":SCENE,"treeRevision":7,"epoch":"u","sceneSet":"c".repeat(32),
            "playing":false,"dirty":true,"revision":12})
    }

    const SYSTEM: &str = "UnityEngine.ParticleSystem, UnityEngine.ParticleSystemModule";
    const RENDERER: &str = "UnityEngine.ParticleSystemRenderer, UnityEngine.ParticleSystemModule";

    fn particles(renderer: bool, count: u64) -> Value {
        let (primary, extra) = if renderer {
            (RENDERER, SYSTEM)
        } else {
            (SYSTEM, RENDERER)
        };
        json!({"query":"Particle","page":0,"pages":1,"sceneSet":"c".repeat(32),
            "treeRevision":7,"signature":"a".repeat(64),"items":[{
                "reason":"Paired in Unity.","type":primary,"name":particle_name(&json!(primary)).unwrap(),
                "particlePair":{"version":1,"primary":primary,"extra":extra,"owner":"board",
                "ownerName":"Board","scene":SCENE,"count":count,"playOnAwake":false,"loop":false}}]})
    }

    #[test]
    fn only_native_emitter_and_renderer_form_a_particle_review() {
        for renderer in [false, true] {
            let page = particles(renderer, 2);
            let item = &page["items"][0];
            let q = request(&page, item).unwrap();
            assert_eq!(q["op"], PARTICLES);
            assert!(reviewed(&page, &q) && owner(&source(), &q));
            assert!(!ordinary(item));
            assert!(!ordinary(&json!({"type":item["type"],"reason":""})));
            for (path, bad) in [
                (
                    "/items/0/particlePair/primary",
                    json!("UnityEngine.ParticleSystem, Script"),
                ),
                ("/items/0/particlePair/extra", item["type"].clone()),
                (
                    "/items/0/particlePair/extra",
                    json!("UnityEngine.MeshRenderer, UnityEngine.CoreModule"),
                ),
                ("/items/0/particlePair/playOnAwake", json!(true)),
                ("/items/0/particlePair/loop", json!(0)),
                ("/items/0/particlePair/count", json!(0)),
                ("/items/0/type", item["particlePair"]["extra"].clone()),
                ("/items/0/name", json!("Particle System Force Field")),
                ("/items/0/reason", json!("")),
            ] {
                let mut invalid = page.clone();
                *invalid.pointer_mut(path).unwrap() = bad;
                assert!(request(&invalid, &invalid["items"][0]).is_none(), "{path}");
                assert!(!reviewed(&invalid, &q) && !ordinary(&invalid["items"][0]));
            }
            for added in ["uiChild", "audioPair", "urpPair", "prerequisite"] {
                let mut mixed = page.clone();
                mixed["items"][0][added] = json!({});
                assert!(request(&mixed, &mixed["items"][0]).is_none());
            }
            for path in [
                "/selection/name",
                "/selection/id",
                "/selection/scene",
                "/sceneSet",
                "/treeRevision",
            ] {
                let mut stale = source();
                *stale.pointer_mut(path).unwrap() = json!("other");
                assert!(!owner(&stale, &q));
            }
        }
        assert!(ordinary(
            &json!({"type":"UnityEngine.ParticleSystemForceField, UnityEngine.ParticleSystemModule","reason":""})
        ));
    }

    #[test]
    fn particle_receipt_follows_the_chosen_member_across_page_boundaries() {
        for count in [2u64, 6, 7, 8, 15] {
            for renderer in [false, true] {
                let catalog = particles(renderer, count);
                let mut q = request(&catalog, &catalog["items"][0]).unwrap();
                q["id"] = json!("board");
                q["revision"] = json!(11);
                let before = json!({"count":count,"components":[{"key":"u.old"}]});
                let slot = count + 1 + u64::from(renderer);
                let companion = count + 2 - u64::from(renderer);
                let primary = if renderer { "u.renderer" } else { "u.system" };
                let secondary = if renderer { "u.system" } else { "u.renderer" };
                let mut rows: Vec<Value> = (0..count)
                    .map(|j| json!({"type":"UnityEngine.BoxCollider","key":format!("u.{j}")}))
                    .collect();
                rows.push(json!({"key":"u.system","type":"UnityEngine.ParticleSystem","missing":false,"hidden":false}));
                rows.push(json!({"key":"u.renderer","type":"UnityEngine.ParticleSystemRenderer","missing":false,"hidden":false}));
                let page = (slot - 1) / 8;
                let entries: Vec<_> = rows.into_iter().skip(page as usize * 8).take(8).collect();
                let mut state = source();
                state["componentEdited"] = json!(true);
                state["inspectorStamp"] = json!("verified");
                state["inspector"] = json!({"count":count+2,"page":page,"pages":(count+2).div_ceil(8),
                    "focusSlot":slot,"signature":"b".repeat(64),"components":entries,
                    "detail":{"key":primary,"page":0,"pages":1,"properties":[]},
                    "added":{"slot":slot,"type":q["type"],"key":primary,
                        "particleDefaults":{"playOnAwake":false,"loop":false},
                        "companion":{"slot":companion,"key":secondary,"type":q["particlePair"]["extra"]}}});
                assert!(matches(&before, &q, &state), "{renderer} {count}");
                for (path, bad) in [
                    ("/inspector/added/slot", json!(companion)),
                    ("/inspector/added/companion/key", json!(primary)),
                    ("/inspector/added/companion/key", json!("other.renderer")),
                    ("/inspector/added/companion/slot", json!(slot)),
                    ("/inspector/added/companion/type", q["type"].clone()),
                    ("/inspector/added/particleDefaults/loop", json!(true)),
                    ("/inspector/added/particleDefaults/playOnAwake", Value::Null),
                    ("/inspector/detail/key", json!(secondary)),
                    ("/inspector/count", json!(count + 1)),
                ] {
                    let mut stale = state.clone();
                    *stale.pointer_mut(path).unwrap() = bad;
                    assert!(!matches(&before, &q, &stale), "{renderer} {count} {path}");
                }
            }
        }
    }

    const AUDIO_SOURCE: &str = "UnityEngine.AudioSource, UnityEngine.AudioModule, Version=0.0.0.0";

    fn audio(name: &str, count: u64) -> Value {
        let ty = format!(
            "UnityEngine.{}, UnityEngine.AudioModule, Version=0.0.0.0",
            name.replace(' ', "")
        );
        json!({"query":"Audio","page":0,"pages":1,"sceneSet":"c".repeat(32),
            "treeRevision":7,"signature":"a".repeat(64),"items":[{
                "reason":"Audio required","type":ty,"name":name,
                "audioPair":{"version":1,"primary":ty,"extra":AUDIO_SOURCE,"owner":"board",
                "ownerName":"Board","scene":SCENE,"count":count,"playOnAwake":false,"clipAssigned":false}}]})
    }

    #[test]
    fn audio_offer_accepts_only_six_builtins_and_one_silent_source() {
        for kind in [
            "Chorus",
            "Distortion",
            "Echo",
            "High Pass",
            "Low Pass",
            "Reverb",
        ] {
            let catalog = audio(&format!("Audio {kind} Filter"), 2);
            let request = request(&catalog, &catalog["items"][0]).unwrap();
            assert_eq!(request["op"], AUDIO);
            assert!(reviewed(&catalog, &request));
            assert!(owner(&source(), &request));
            assert!(!ordinary(&catalog["items"][0]));
            for (field, bad) in [
                (
                    "/items/0/audioPair/extra",
                    json!("UnityEngine.AudioListener, UnityEngine.AudioModule"),
                ),
                (
                    "/items/0/audioPair/primary",
                    json!("UnityEngine.AudioEchoFilter, Another.Assembly"),
                ),
                ("/items/0/audioPair/playOnAwake", json!(true)),
                ("/items/0/audioPair/clipAssigned", json!(0)),
                ("/items/0/audioPair/count", json!(0)),
                ("/items/0/audioPair/version", json!(true)),
                ("/items/0/name", json!("Audio Listener")),
                ("/items/0/reason", json!("")),
            ] {
                let mut stale = catalog.clone();
                *stale.pointer_mut(field).unwrap() = bad;
                assert!(!reviewed(&stale, &request), "{field}");
                assert!(!ordinary(&stale["items"][0]));
                assert!(
                    super::request(&stale, &stale["items"][0]).is_none(),
                    "{field}"
                );
            }
            let mut ambiguous = catalog.clone();
            ambiguous["items"][0]["urpPair"] = page("Light", 2)["items"][0]["urpPair"].clone();
            assert!(super::request(&ambiguous, &ambiguous["items"][0]).is_none());
            assert!(!ordinary(&ambiguous["items"][0]));
        }
        let unknown = audio("Audio Custom Filter", 2);
        assert!(request(&unknown, &unknown["items"][0]).is_none());
        assert!(!ordinary(
            &json!({"type":"UnityEngine.AudioBehaviour, UnityEngine.AudioModule","reason":""})
        ));
        assert!(ordinary(&json!({"type":AUDIO_SOURCE,"reason":""})));
    }

    #[test]
    fn audio_confirmation_cannot_follow_a_different_object_or_renamed_scene() {
        let catalog = audio("Audio Echo Filter", 7);
        let q = request(&catalog, &catalog["items"][0]).unwrap();
        for (field, value) in [
            ("/sceneSet", json!("d".repeat(32))),
            ("/treeRevision", json!(8)),
            ("/selection/name", json!("Other")),
            ("/selection/id", json!("other")),
            ("/selection/prefab", json!(true)),
            ("/activeScene", json!("Assets/Other.unity")),
        ] {
            let mut changed = source();
            *changed.pointer_mut(field).unwrap() = value;
            assert!(!owner(&changed, &q), "{field}");
        }
        let mut stale = q.clone();
        stale["op"] = json!(URP);
        assert!(!owner(&source(), &stale));
        assert!(!reviewed(&catalog, &stale));
    }

    #[test]
    fn an_audio_filter_reveals_the_second_slot_even_if_its_source_is_on_the_previous_page() {
        for count in [2u64, 6, 7, 8, 15] {
            let catalog = audio("Audio Echo Filter", count);
            let mut q = request(&catalog, &catalog["items"][0]).unwrap();
            q["id"] = json!("board");
            q["revision"] = json!(11);
            let before = json!({"count":count,"components":[{"key":"u.other"}]});
            let mut rows: Vec<_> = (0..count % 8)
                .map(|i| json!({"key":format!("u.{i}"),"type":"UnityEngine.BoxCollider"}))
                .collect();
            rows.push(json!({"key":"u.src","type":"UnityEngine.AudioSource","missing":false,"hidden":false}));
            if rows.len() == 8 {
                rows.clear();
            }
            rows.push(json!({"key":"u.echo","type":"UnityEngine.AudioEchoFilter","missing":false,"hidden":false}));
            let mut state = source();
            state["componentEdited"] = json!(true);
            state["inspectorStamp"] = json!("verified");
            state["inspector"] = json!({"count":count+2,"page":(count+1)/8,"pages":(count+2).div_ceil(8),
                "signature":"b".repeat(64),"focusSlot":count+2,"components":rows,
                "detail":{"key":"u.echo","page":0,"pages":1,"properties":[]},
                "added":{"slot":count+2,"type":q["type"],"key":"u.echo",
                "companion":{"slot":count+1,"type":AUDIO_SOURCE,"key":"u.src","playOnAwake":false,"clipAssigned":false}}});
            assert!(matches(&before, &q, &state), "{count}");
            assert!(!added::matches(&before, &q, &state));
            for (field, value) in [
                ("/inspector/added/companion/slot", json!(count + 2)),
                ("/inspector/added/companion/key", json!("u.other")),
                ("/inspector/added/companion/playOnAwake", json!(true)),
                ("/inspector/added/companion/clipAssigned", Value::Null),
                (
                    "/inspector/added/companion/type",
                    json!("UnityEngine.AudioListener, UnityEngine.AudioModule"),
                ),
                ("/inspector/added/slot", json!(count + 1)),
                ("/inspector/detail/key", json!("u.src")),
            ] {
                let mut invalid = state.clone();
                *invalid.pointer_mut(field).unwrap() = value;
                assert!(!matches(&before, &q, &invalid), "{field} {count}");
            }
        }
    }

    fn receipt(kind: &str, count: u64) -> (Value, Value, Value) {
        let catalog = page(kind, count);
        let mut q = request(&catalog, &catalog["items"][0]).unwrap();
        q["id"] = json!("board");
        q["revision"] = json!(11);
        let pair = &q["urpPair"];
        let before = json!({"count":count,"components":[{"key":"u.original"}]});
        let mut state = source();
        state["componentEdited"] = json!(true);
        state["inspectorStamp"] = json!("fresh");
        let mut rows: Vec<_> = (0..count % 8)
            .map(|i| json!({"key":format!("u.older{i}"),"type":"UnityEngine.BoxCollider"}))
            .collect();
        rows.push(json!({"type":class(&pair["primary"]).unwrap().0,"key":"u.primary","missing":false,"hidden":false}));
        if rows.len() < 8 {
            rows.push(json!({"type":class(&pair["extra"]).unwrap().0,"key":"u.data","missing":false,"hidden":true}));
        }
        state["inspector"] = json!({"count":count+2,"focusSlot":count+1,"pages":(count+2).div_ceil(8),
            "page":count/8,"signature":"b".repeat(64),"components":rows,
            "detail":{"key":"u.primary","page":0,"pages":1,"properties":[]},
            "added":{"key":"u.primary","type":pair["primary"],"slot":count+1,
                "companion":{"key":"u.data","type":pair["extra"],"slot":count+2}}});
        (before, q, state)
    }

    #[test]
    fn pair_grant_needs_two_matching_assembly_qualified_types_and_no_other_action() {
        for kind in ["Camera", "Light"] {
            let catalog = page(kind, 2);
            let q = request(&catalog, &catalog["items"][0]).unwrap();
            assert!(reviewed(&catalog, &q));
            assert!(owner(&source(), &q));
            for (path, change) in [
                (
                    "/items/0/urpPair/extra",
                    page(if kind == "Camera" { "Light" } else { "Camera" }, 2)["items"][0]
                        ["urpPair"]["extra"]
                        .clone(),
                ),
                (
                    "/items/0/urpPair/extra",
                    json!(format!(
                        "UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data, ThirdParty"
                    )),
                ),
                ("/items/0/urpPair/version", json!(2)),
                ("/items/0/urpPair/count", json!(0)),
                ("/items/0/reason", json!("")),
                ("/items/0/urpPair/primary", json!("Other")),
                ("/items/0/urpPair/pipeline", json!("")),
                ("/items/0/urpPair/pipelineName", json!("bad\nname")),
            ] {
                let mut changed = catalog.clone();
                *changed.pointer_mut(path).unwrap() = change;
                assert!(request(&changed, &changed["items"][0]).is_none(), "{path}");
            }
            for field in ["prerequisite", "uiChild"] {
                let mut changed = catalog.clone();
                changed["items"][0][field] = json!({});
                assert!(!reviewed(&changed, &q));
            }
            let mut changed = catalog.clone();
            changed["items"][0]["urpPair"]["pipeline"] = json!("f".repeat(32));
            assert!(!reviewed(&changed, &q));
            let mut plain = q.clone();
            plain["op"] = json!("add");
            assert!(!reviewed(&catalog, &plain));
        }
    }

    #[test]
    fn pair_owner_expires_on_twin_selection_parent_protection_or_scene_changes() {
        let catalog = page("Camera", 2);
        let q = request(&catalog, &catalog["items"][0]).unwrap();
        for (path, value) in [
            ("/selection/id", json!("other")),
            ("/selection/prefab", json!(true)),
            ("/selection/name", json!("renamed")),
            ("/treeRevision", json!(8)),
            ("/playing", json!(true)),
            ("/activeScene", json!("Assets/Other.unity")),
            ("/sceneSet", json!("f".repeat(32))),
        ] {
            let mut changed = source();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(!owner(&changed, &q), "{path}");
        }
        let mut blocked = source();
        blocked["selection"]["hierarchyIssue"] = json!("locked");
        assert!(!owner(&blocked, &q));
    }

    #[test]
    fn paired_receipts_bind_both_slots_even_at_an_eight_item_page_boundary() {
        for kind in ["Light", "Camera"] {
            for count in [1, 2, 6, 7, 8, 15, 16] {
                let (before, args, state) = receipt(kind, count);
                assert!(matches(&before, &args, &state), "{kind} {count}");
                assert!(!added::matches(&before, &args, &state));
                for (key, value) in [
                    ("/inspector/added/key", json!("u.data")),
                    ("/inspector/added/companion/key", json!("u.primary")),
                    ("/inspector/added/companion/key", json!("u.original")),
                    ("/inspector/added/companion/key", json!("other.data")),
                    ("/inspector/added/companion/slot", json!(count + 1)),
                    ("/inspector/added/companion/type", args["type"].clone()),
                    ("/inspector/count", json!(count + 3)),
                    ("/inspector/added/companion", Value::Null),
                    ("/selection/dirty", json!(false)),
                    ("/componentEdited", json!(false)),
                ] {
                    let mut changed = state.clone();
                    *changed.pointer_mut(key).unwrap() = value;
                    assert!(!matches(&before, &args, &changed), "{kind} {count}: {key}");
                }
                if (count + 1) % 8 != 0 {
                    let mut changed = state.clone();
                    changed["inspector"]["components"][(count % 8 + 1) as usize]["key"] =
                        json!("u.other");
                    assert!(!matches(&before, &args, &changed));
                }
            }
        }
    }
}
