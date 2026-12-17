//! A key's time belongs to its shot, even if earlier shots move. Only the
//! Unity plan includes the preceding blend and the boundary holds.
use super::*;
use anyhow::ensure;
use toml::Spanned;

pub const MAX_CAMERA_KEYS: usize = 256;

pub(super) fn validate_keys(shot: &Shot) -> Result<()> {
    let keys = &shot.camera_keys;
    if keys.is_empty() {
        ensure!(
            shot.camera_interpolation == CameraInterpolation::Auto,
            "camera_interpolation requires authored camera_keys. Use Auto for procedural camera motion."
        );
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
        // The script keeps its source precision. The clip uses integer
        // milliseconds, with a final check against the published end below.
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

pub(super) fn planned(
    shot: &Shot,
    start: f64,
    clip_start: f64,
    end: f64,
) -> Result<Vec<CameraKey>> {
    if shot.camera_keys.is_empty() {
        // Preserve the original procedural motion over the entire blend.
        return Ok(preset(shot, end - clip_start));
    }
    project(&shot.camera_keys, shot.duration, start, clip_start, end)
}

impl ShotPlan {
    /// Project authored shot-local keys onto this clip without parsing or writing
    /// the script. Pass the unrounded source duration to identify its endpoint.
    pub fn project_camera_keys(&self, keys: &[CameraKey], duration: f64) -> Result<Vec<CameraKey>> {
        project(keys, duration, self.start, self.clip_start, self.end)
    }
}

// Quantize before translating to clip time. Adding a floating blend first can
// collapse adjacent keys: with 0.5 s pre-roll, 0.1165 and 0.1175 both round to
// 0.617. Unity's AnimationCurve drops a second point at the same timestamp.
fn project(
    authored: &[CameraKey],
    duration: f64,
    start: f64,
    clip_start: f64,
    end: f64,
) -> Result<Vec<CameraKey>> {
    ensure!(
        !authored.is_empty() && authored.len() <= MAX_CAMERA_KEYS,
        "Invalid camera key count."
    );
    ensure!(
        (MIN_SHOT_S..=MAX_SHOT_S).contains(&duration)
            && (0.0..=MAX_TOTAL_S + 0.001).contains(&end)
            && clip_start >= 0.0
            && clip_start <= start
            && start < end,
        "Invalid camera clip bounds."
    );
    let ms = |seconds: f64| (seconds * 1000.).round() as i64;
    let lead = ms(start) - ms(clip_start);
    let length = ms(end) - ms(clip_start);
    let mut keys = Vec::with_capacity(authored.len() + 2);
    let mut previous = -1;
    for (i, k) in authored.iter().enumerate() {
        ensure!(
            (0.0..=duration).contains(&k.t),
            "Camera key outside the shot."
        );
        // The displayed clip bounds were rounded independently. A key authored
        // at the end must reach that endpoint, even on a fractional-ms cut.
        let tick = if k.t == duration {
            length
        } else {
            (lead + ms(k.t)).min(length)
        };
        ensure!(
            tick > previous,
            "Camera keys {} and {} overlap on Unity's millisecond clock. Move them farther apart.",
            i,
            i + 1
        );
        if keys.is_empty() && tick > 0 {
            keys.push(CameraKey {
                t: 0.0,
                offset: k.offset,
            });
        }
        keys.push(CameraKey {
            t: tick as f64 / 1000.,
            offset: k.offset,
        });
        previous = tick;
    }
    if previous < length {
        keys.push(CameraKey {
            t: length as f64 / 1000.,
            offset: authored.last().unwrap().offset,
        });
    }
    Ok(keys)
}

#[derive(Deserialize)]
struct Source {
    shot: Vec<ShotSource>,
}
#[derive(Deserialize)]
struct ShotSource {
    id: Spanned<String>,
    camera_keys: Option<Spanned<Vec<CameraKey>>>,
    camera_interpolation: Option<Spanned<String>>,
    triggers: Option<Spanned<Vec<Spanned<TriggerSource>>>>,
}

// toml reports only the first header for an array of tables. Each entry has
// its own header span and its fields carry separate value spans.
#[derive(Deserialize)]
struct TriggerSource {
    target: Spanned<String>,
    trigger: Spanned<String>,
    at: Option<Spanned<f64>>,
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
    if s.shots
        .iter()
        .all(|shot| shot.camera_keys.is_empty() && shot.camera_interpolation.is_auto())
    {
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
        let targets = shot
            .triggers
            .as_ref()
            .map(|a| a.get_ref().as_slice())
            .unwrap_or_default();
        ensure!(
            old.starts_with('[')
                && old.ends_with(']')
                && !old.starts_with("[[")
                && uncommented(old, r.start, targets),
            "Edit commented or nested {field} tables in the script to preserve their formatting."
        );
        if field == "camera_keys" && value == "[]" && remove_plain_line(text, field, &range) {
            return Ok(());
        }
        text.replace_range(range, &value);
    } else if value != "[]" {
        insert_field(text, start, shot, field, &value)?;
    }
    Ok(())
}

fn insert_field(
    text: &mut String,
    start: usize,
    shot: &ShotSource,
    field: &str,
    value: &str,
) -> Result<()> {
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
    Ok(())
}

// Undo an insertion without leaving an empty field. If the author added a
// comment, custom spacing or used a quoted name, retain the line and reset
// only the value token. Never consume a following table or Markdown fence.
fn remove_plain_line(text: &mut String, field: &str, value: &std::ops::Range<usize>) -> bool {
    let line = text[..value.start].rfind('\n').map_or(0, |i| i + 1);
    let prefix = text[line..value.start].trim_start_matches([' ', '\t']);
    let suffix = &text[value.end..];
    if prefix != format!("{field} = ") || text[value.clone()].contains('\n') {
        return false;
    }
    let eol = if suffix.starts_with("\r\n") {
        2
    } else if suffix.starts_with('\n') {
        1
    } else {
        return false;
    };
    text.replace_range(line..value.end + eol, "");
    true
}

fn shot_source(text: &str, index: usize, id: &str) -> Result<(usize, ShotSource)> {
    let body = extract_toml_block(text).unwrap_or(text);
    let spans: Source = toml::from_str(body)?;
    let start = body.as_ptr() as usize - text.as_ptr() as usize;
    let span = spans.shot.into_iter().nth(index).context("Missing shot.")?;
    ensure!(span.id.get_ref() == id, "Shot identity changed.");
    Ok((start, span))
}

/// Preserve interpolation on key edits. Clearing keys restores the procedural preset.
pub fn patch_camera_keys(text: &str, index: usize, keys: &[CameraKey]) -> Result<String> {
    patch_motion(text, index, keys, None)
}

/// Stage keys and their position interpolation in a single local draft. The
/// desktop checks path, revision and original bytes under its lock on save.
pub fn patch_camera_motion(
    text: &str,
    index: usize,
    keys: &[CameraKey],
    interpolation: CameraInterpolation,
) -> Result<String> {
    patch_motion(text, index, keys, Some(interpolation))
}

fn patch_motion(
    text: &str,
    index: usize,
    keys: &[CameraKey],
    interpolation: Option<CameraInterpolation>,
) -> Result<String> {
    ensure!(
        keys.len() <= MAX_CAMERA_KEYS,
        "At most {MAX_CAMERA_KEYS} camera keys per shot."
    );
    let mut expected = parse(text)?;
    let shot = expected
        .shots
        .get_mut(index)
        .context("Camera shot no longer exists.")?;
    let mode = interpolation.unwrap_or(if keys.is_empty() {
        CameraInterpolation::Auto
    } else {
        shot.camera_interpolation
    });
    let keys_changed = shot.camera_keys != keys;
    let mode_changed = shot.camera_interpolation != mode;
    shot.camera_keys = keys.to_vec();
    shot.camera_interpolation = mode;
    validate_keys(shot)?;
    if !keys_changed && !mode_changed {
        return Ok(text.to_owned());
    }
    plan(&expected, "preview")?;
    let id = &expected.shots[index].id;
    let mut draft = text.to_owned();
    if keys_changed {
        let (start, span) = shot_source(&draft, index, id)?;
        patch(&mut draft, start, &span, keys)?;
    }
    if mode_changed {
        // Read fresh spans after a possible insertion or removal. Only the
        // complete draft is validated, so neither half can escape on failure.
        let (start, span) = shot_source(&draft, index, id)?;
        let field = "camera_interpolation";
        let value = format!("\"{}\"", mode.name());
        if let Some(old) = &span.camera_interpolation {
            let r = old.span();
            let range = start + r.start..start + r.end;
            if !mode.is_auto() || !remove_plain_line(&mut draft, field, &range) {
                draft.replace_range(range, &value);
            }
        } else {
            insert_field(&mut draft, start, &span, field, &value)?;
        }
    }
    ensure!(
        parse(&draft)? == expected,
        "Camera edit affected other script fields."
    );
    Ok(draft)
}

// The '#' in a quoted hierarchy name is data. Use the parser's string
// spans instead of attempting to reimplement TOML quoting and escapes.
fn uncommented(text: &str, offset: usize, rows: &[Spanned<TriggerSource>]) -> bool {
    text.match_indices('#').all(|(i, _)| {
        rows.iter()
            .any(|row| row.get_ref().target.span().contains(&(offset + i)))
    })
}

fn patch_trigger_tables(
    draft: &mut String,
    start: usize,
    body: &str,
    rows: &[Spanned<TriggerSource>],
    old: &[ShotTrigger],
    new: &[ShotTrigger],
) -> Result<()> {
    ensure!(
        !rows.is_empty() && rows.len() == old.len(),
        "Missing trigger table."
    );
    // Keep unmodified leading and trailing cues, including their exact
    // spelling and spacing, when a cue is inserted or removed in the middle.
    let first = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let keep = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let last = old.len() - keep;
    let mut ranges = Vec::new();
    for row in rows {
        let header = row.span();
        let fields = row.get_ref();
        let end = fields
            .target
            .span()
            .end
            .max(fields.trigger.span().end)
            .max(fields.at.as_ref().map_or(0, |a| a.span().end));
        let line = body[..header.start].rfind('\n').map_or(0, |i| i + 1);
        let after = body[end..].find('\n').map_or(body.len(), |i| end + i + 1);
        ensure!(
            body[header.clone()].starts_with("[[")
                && body[header.clone()].ends_with("]]")
                && body[line..header.start].trim().is_empty()
                && header.end < end
                && uncommented(&body[line..after], line, std::slice::from_ref(row))
                && body[end..after].trim().is_empty(),
            "Edit commented or unsupported trigger tables in the script to preserve their formatting."
        );
        ranges.push(line..after);
    }
    // An in-place edit needs no table rewrite. Replace only changed value
    // tokens, working backwards even if the author reordered the fields.
    if old.len() == new.len()
        && rows[first..last]
            .iter()
            .all(|row| row.get_ref().at.is_some())
    {
        let mut edits = Vec::new();
        for i in first..last {
            let fields = rows[i].get_ref();
            for (span, before, after) in [
                (fields.target.span(), &old[i].target, &new[i].target),
                (fields.trigger.span(), &old[i].trigger, &new[i].trigger),
            ] {
                if before != after {
                    edits.push((span, toml::Value::String(after.clone()).to_string()));
                }
            }
            if old[i].at != new[i].at {
                edits.push((
                    fields.at.as_ref().unwrap().span(),
                    format!("{:?}", new[i].at),
                ));
            }
        }
        edits.sort_unstable_by_key(|(range, _)| range.start);
        for (range, value) in edits.into_iter().rev() {
            draft.replace_range(start + range.start..start + range.end, &value);
        }
        return Ok(());
    }
    // Delete only the selected trigger tables. A dialogue, animation or
    // signal table can legally sit between two consecutive trigger entries.
    let at = ranges
        .get(first)
        .map_or(ranges.last().unwrap().end, |r| r.start);
    let eol = if body[ranges[0].clone()].contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let additions = &new[first..new.len() - keep];
    let mut block = String::new();
    if !additions.is_empty() && !body[..at].ends_with('\n') {
        block.push_str(eol);
    }
    for t in additions {
        block.push_str(&format!(
            "[[shot.triggers]]{eol}target = {}{eol}trigger = {}{eol}at = {:?}{eol}",
            toml::Value::String(t.target.clone()),
            toml::Value::String(t.trigger.clone()),
            t.at
        ));
    }
    for range in ranges[first..last].iter().rev() {
        draft.replace_range(start + range.start..start + range.end, "");
    }
    if at + start == draft.len() && !body.ends_with('\n') && block.ends_with(eol) {
        block.truncate(block.len() - eol.len());
    }
    draft.insert_str(start + at, &block);
    Ok(())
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
            !t.target.chars().any(char::is_control)
                && t.target == t.target.trim()
                && !t.target.split('/').any(|part| part == "."),
            "Use an exact hierarchy path without dot segments or surrounding whitespace."
        );
    }
    let old = std::mem::replace(&mut shot.triggers, triggers.to_vec());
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
    if let Some(rows) = span
        .triggers
        .as_ref()
        .filter(|a| body[a.span()].starts_with("[["))
    {
        patch_trigger_tables(&mut draft, start, body, rows.get_ref(), &old, triggers)?;
    } else {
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
    }
    ensure!(
        parse(&draft)? == expected,
        "Cue edit affected other script fields."
    );
    Ok(draft)
}

#[cfg(test)]
mod tests;
