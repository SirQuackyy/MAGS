use super::*;

pub(super) fn check(
    c: &Components,
    i: usize,
    revision: i32,
    expanded: bool,
    cx: &mut Context<StudioApp>,
) -> Result<Option<Value>> {
    let before = json!([0, 0, 0, 1]);
    let fresh = json!([0, 0, 0, -1]);
    let detail = &c.data["detail"];
    if expanded {
        let rows = &detail["properties"];
        let wanted = match revision {
            1 => before.clone(),
            2 => fresh.clone(),
            _ => json!([0., 1., 0., 0.]),
        };
        ensure!(
            detail["key"] == KEY
                && rows.as_array().is_some_and(|r| r.len() == 2)
                && rows[0]["kind"] == "vector4"
                && rows[0]["path"] == "bias"
                && rows[0]["value"] == before
                && rows[0]["label"] == rows[1]["label"]
                && rows[1]["path"] == "facing"
                && rows[1]["displayValues"] == wanted
                && rotation::offered(&rows[1]),
            "Unexpected rotation or same-labelled Vector4 sibling at {i}"
        );
    } else {
        ensure!(detail.is_null(), "Stale rotation detail at {i}");
    }
    let Some(d) = &c.field else {
        return Ok(Some(Value::Null));
    };
    let expected = match i {
        3 => "0, 0, 0, 1",
        4 | 5 => "1,0,0,1",
        6..=9 => "0.5,-0.5,0.5,0.5",
        12 => "0, 0, 0, -1",
        13 | 14 => "Y 180",
        _ => anyhow::bail!("Unexpected rotation input"),
    };
    let error = match i {
        5 => Some("Enter a unit rotation. Values are never normalized automatically."),
        9 => Some("The selection changed. Cancel and reopen this field."),
        _ => None,
    };
    ensure!(
        d.command["key"] == KEY
            && d.command["kind"] == rotation::KIND
            && d.command["path"] == "facing"
            && d.command["value"] == (if i < 12 { before } else { fresh })
            && d.input.read(cx).text == expected
            && d.error.as_deref() == error,
        "Unexpected rotation draft or error at {i}"
    );
    let hits = d
        .rotation_hits
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Missing rotation probe"))?
        .get();
    if matches!(i, 4 | 5) {
        ensure!(
            hits.iter().all(Option::is_none),
            "An invalid rotation displayed a draft"
        );
        return Ok(Some(Value::Null));
    }
    let [Some((a, original)), Some((b, draft))] = hits else {
        return Ok(None);
    };
    ensure!(
        a.origin.x + a.size.width <= b.origin.x
            && f32::from(a.center().y - b.center().y).abs() < 1.,
        "Rotation previews overlapped or reversed"
    );
    Ok(Some(json!({"original":original,"draft":draft})))
}
