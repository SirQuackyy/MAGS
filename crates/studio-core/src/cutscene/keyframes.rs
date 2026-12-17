//! A key's time belongs to its shot, even if earlier shots move. Only the
//! Unity plan includes the preceding blend and the boundary holds.
use super::*;
use anyhow::ensure;
use toml::Spanned;

pub const MAX_CAMERA_KEYS: usize = 256;

pub(super) fn validate_keys(shot: &Shot) -> Result<()> {
    let keys = &shot.camera_keys;
    if keys.is_empty() {
        return Ok(());
    }
    ensure!(
        shot.camera != CameraPreset::Tracking,
        "tracking follows the subject live. Choose another preset before adding camera keys."
    );
    ensure!(
        keys.len() <= MAX_CAMERA_KEYS,
        "at most {MAX_CAMERA_KEYS} camera keys per shot"
    );
    let limit = if shot.subject.is_some() {
        1000.0
    } else {
        1_000_000.0
    };
    let mut prev = None;
    for (i, k) in keys.iter().enumerate() {
        let n = i + 1;
        ensure!(
            k.t.is_finite() && (0.0..=shot.duration).contains(&k.t),
            "camera key {n} must fall inside the shot"
        );
        // The existing protocol rounds clip-local times to milliseconds.
        // Preserve at least one representable step under any blend offset.
        if let Some(last) = prev {
            ensure!(
                k.t - last >= 0.001 - 1e-12 && round3(k.t) > round3(last),
                "camera key {n} must follow the previous key by at least 1 ms"
            );
        }
        prev = Some(k.t);
        ensure!(
            k.offset.iter().all(|v| v.is_finite())
                && k.offset.iter().map(|v| v * v).sum::<f64>() <= limit * limit,
            "camera key {n} position must be finite and within {limit} units"
        );
    }
    Ok(())
}

fn preset(shot: &Shot, duration: f64) -> Vec<CameraKey> {
    match (&shot.subject, shot.position) {
        (None, Some(pos)) => vec![
            CameraKey {
                t: 0.0,
                offset: pos,
            },
            CameraKey {
                t: round3(duration),
                offset: pos,
            },
        ],
        _ => camera_keys(shot.camera, shot.offset, shot.orbit_degrees, duration),
    }
}

/// Return shot-local controls. Presets remain procedural until the first edit.
/// Tracking has an independent position owner in Cinemachine.
pub fn editable_camera_keys(s: &CutsceneScript, index: usize) -> Result<Vec<CameraKey>> {
    let shot = s
        .shots
        .get(index)
        .context("Camera shot no longer exists.")?;
    ensure!(
        shot.camera != CameraPreset::Tracking,
        "Tracking follows the subject. Choose another preset to edit camera position."
    );
    ensure!(
        (MIN_SHOT_S..=MAX_SHOT_S).contains(&shot.duration),
        "Invalid shot length."
    );
    validate_keys(shot)?;
    if !shot.camera_keys.is_empty() {
        return Ok(shot.camera_keys.clone());
    }
    let mut keys = preset(shot, shot.duration);
    if let Some(last) = keys.last_mut() {
        last.t = shot.duration;
    }
    Ok(keys)
}

pub(super) fn planned(shot: &Shot, blend: f64, duration: f64) -> Vec<CameraKey> {
    if shot.camera_keys.is_empty() {
        return preset(shot, duration);
    }
    let mut keys = Vec::with_capacity(shot.camera_keys.len() + 2);
    let end = round3(duration);
    for k in &shot.camera_keys {
        let t = round3(blend + k.t).min(end);
        if keys.is_empty() && t > 0.0 {
            keys.push(CameraKey {
                t: 0.0,
                offset: k.offset,
            });
        }
        keys.push(CameraKey {
            t,
            offset: k.offset,
        });
    }
    if let Some(last) = keys.last() {
        if last.t < end {
            keys.push(CameraKey {
                t: end,
                offset: last.offset,
            });
        }
    }
    keys
}

#[derive(Deserialize)]
struct Source {
    shot: Vec<ShotSource>,
}
#[derive(Deserialize)]
struct ShotSource {
    id: Spanned<String>,
    camera_keys: Option<Spanned<Vec<CameraKey>>>,
    triggers: Option<Spanned<Vec<ShotTrigger>>>,
}

// Use inline tables so replacing one shot does not disturb a following
// [[shot.dialogue]] table, comments, other cues or Markdown.
fn inline(keys: &[CameraKey]) -> String {
    let rows = keys
        .iter()
        .map(|k| {
            let [x, y, z] = k.offset;
            format!("{{ t = {:?}, offset = [{x:?}, {y:?}, {z:?}] }}", k.t)
        })
        .collect::<Vec<_>>();
    format!("[{}]", rows.join(", "))
}

pub(super) fn to_source(s: &CutsceneScript) -> Result<String> {
    if s.shots.iter().all(|shot| shot.camera_keys.is_empty()) {
        return Ok(toml::to_string_pretty(s)?);
    }
    let mut without = s.clone();
    for shot in &mut without.shots {
        shot.camera_keys.clear();
    }
    let mut text = toml::to_string_pretty(&without)?;
    let spans: Source = toml::from_str(&text)?;
    for (i, shot) in s.shots.iter().enumerate().rev() {
        validate_keys(shot)?;
        if !shot.camera_keys.is_empty() {
            patch(&mut text, 0, &spans.shot[i], &shot.camera_keys)?;
        }
    }
    ensure!(
        parse(&text)? == *s,
        "Camera values changed while serializing."
    );
    Ok(text)
}

fn patch(text: &mut String, start: usize, shot: &ShotSource, keys: &[CameraKey]) -> Result<()> {
    patch_array(
        text,
        start,
        shot,
        "camera_keys",
        shot.camera_keys.as_ref().map(|a| a.span()),
        inline(keys),
    )
}

fn patch_array(
    text: &mut String,
    start: usize,
    shot: &ShotSource,
    field: &str,
    existing: Option<std::ops::Range<usize>>,
    value: String,
) -> Result<()> {
    if let Some(r) = existing {
        let range = start + r.start..start + r.end;
        let old = text.get(range.clone()).context("Missing array range.")?;
        ensure!(
            old.starts_with('[')
                && old.ends_with(']')
                && !old.starts_with("[[")
                && !old.contains('#'),
            "Edit commented or nested {field} tables in the script to preserve their formatting."
        );
        text.replace_range(range, &value);
    } else if value != "[]" {
        let at = start + shot.id.span().start;
        let prefix = text.get(..at).context("Missing shot id.")?;
        let line = prefix.rfind('\n').map_or(start, |p| p + 1);
        let indent = &prefix[line..];
        let indent = &indent[..indent.len() - indent.trim_start_matches([' ', '\t']).len()];
        let eol = if text[start..].contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        text.insert_str(line, &format!("{indent}{field} = {value}{eol}"));
    }
    Ok(())
}

/// Edit a draft only. The desktop checks the original path, revision and
/// file bytes under its document lock before an explicit save.
pub fn patch_camera_keys(text: &str, index: usize, keys: &[CameraKey]) -> Result<String> {
    ensure!(
        keys.len() <= MAX_CAMERA_KEYS,
        "At most {MAX_CAMERA_KEYS} camera keys per shot."
    );
    let mut expected = parse(text)?;
    let shot = expected
        .shots
        .get_mut(index)
        .context("Camera shot no longer exists.")?;
    if shot.camera_keys == keys {
        return Ok(text.to_owned());
    }
    shot.camera_keys = keys.to_vec();
    validate_keys(shot)?;
    plan(&expected, "preview")?;
    let body = extract_toml_block(text).unwrap_or(text);
    let spans: Source = toml::from_str(body)?;
    let start = body.as_ptr() as usize - text.as_ptr() as usize;
    let span = spans.shot.get(index).context("Missing shot.")?;
    ensure!(
        span.id.get_ref() == &expected.shots[index].id,
        "Shot identity changed."
    );
    let mut draft = text.to_owned();
    patch(&mut draft, start, span, keys)?;
    ensure!(
        parse(&draft)? == expected,
        "Camera edit affected other script fields."
    );
    Ok(draft)
}

/// Stage only the selected shot's optional Animator requests. Existing manual
/// reactions and actual controller parameters are checked again inside Unity.
pub fn patch_shot_triggers(text: &str, index: usize, triggers: &[ShotTrigger]) -> Result<String> {
    ensure!(triggers.len() <= MAX_SIGNALS, "Too many Animator cues.");
    let mut expected = parse(text)?;
    let shot = expected
        .shots
        .get_mut(index)
        .context("Shot no longer exists.")?;
    if shot.triggers == triggers {
        return Ok(text.to_owned());
    }
    for t in triggers {
        ensure!(
            !t.target.chars().any(char::is_control) && t.target == t.target.trim(),
            "Use an exact hierarchy path with no surrounding whitespace."
        );
    }
    shot.triggers = triggers.to_vec();
    plan(&expected, "preview")?;
    let body = extract_toml_block(text).unwrap_or(text);
    let spans: Source = toml::from_str(body)?;
    let start = body.as_ptr() as usize - text.as_ptr() as usize;
    let span = spans.shot.get(index).context("Missing shot.")?;
    ensure!(
        span.id.get_ref() == &expected.shots[index].id,
        "Shot identity changed."
    );
    let mut draft = text.to_owned();
    let rows = triggers
        .iter()
        .map(|t| {
            format!(
                "{{ target = {}, trigger = {}, at = {:?} }}",
                toml::Value::String(t.target.clone()),
                toml::Value::String(t.trigger.clone()),
                t.at
            )
        })
        .collect::<Vec<_>>();
    patch_array(
        &mut draft,
        start,
        span,
        "triggers",
        span.triggers.as_ref().map(|a| a.span()),
        format!("[{}]", rows.join(", ")),
    )?;
    ensure!(
        parse(&draft)? == expected,
        "Cue edit affected other script fields."
    );
    Ok(draft)
}

#[cfg(test)]
mod tests;
