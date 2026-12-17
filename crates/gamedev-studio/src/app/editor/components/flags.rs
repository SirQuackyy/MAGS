//! Named bits on a plain [Flags] enum. Neither an enum's display order nor
//! a layer number identifies a member. Unknown serialized bits survive edits.
use super::*;

pub(super) const KIND: &str = "ScriptFlags";

#[derive(Clone, Copy)]
pub(super) struct Mapping<'a> {
    pub(super) before: u32,
    pub(super) named: u32,
    pub(super) slots: &'a [Value],
    pub(super) groups: &'a [Value],
}

// Named combinations are shortcuts for declared bits, never additional
// writable positions. The richer offer is optional on protocol-1 peers.
fn signed_bits(number: &Value) -> Option<u32> {
    Some(i32::try_from(number.as_i64()?).ok()? as u32)
}

pub(super) fn mapping(offer: &Value) -> Option<Mapping<'_>> {
    let ty = offer["type"].as_str()?;
    let slots = offer["slots"].as_array()?;
    let groups = match (offer["version"].as_u64()?, offer.as_object()?.len()) {
        (1, 4) => &[][..],
        (2, 6) => {
            let rows = offer["groups"].as_array()?;
            if !(1..=12).contains(&rows.len()) {
                return None;
            }
            rows.as_slice()
        }
        _ => return None,
    };
    if ty.trim().is_empty()
        || ty.encode_utf16().count() > 512
        || ty.chars().any(char::is_control)
        || slots.len() != 32
    {
        return None;
    }
    let before = signed_bits(&offer["bits"])?;
    let mut seen = std::collections::HashSet::new();
    let mut unique = |name: &str| {
        !name.is_empty()
            && name.trim() == name
            && name.encode_utf16().count() <= 64
            && !name.chars().any(char::is_control)
            && seen.insert(name.to_lowercase())
    };
    let mut named = 0u32;
    for (bit, entry) in slots.iter().enumerate() {
        let name = entry.as_str()?;
        if name.is_empty() {
            continue;
        }
        if !unique(name) {
            return None;
        }
        named |= 1u32 << bit;
    }
    if !groups.is_empty() {
        let zero = offer["zero"].as_str()?;
        if !zero.is_empty() && !unique(zero) {
            return None;
        }
    }
    let mut last = 0;
    for group in groups {
        let mask = signed_bits(&group["bits"])?;
        if group.as_object()?.len() != 2
            || !unique(group["name"].as_str()?)
            || mask.count_ones() < 2
            || mask & !named != 0
            || mask <= last
        {
            return None;
        }
        last = mask;
    }
    (named != 0).then_some(Mapping {
        before,
        named,
        slots,
        groups,
    })
}

pub(super) fn current(row: &Value) -> Option<Mapping<'_>> {
    let table = mapping(&row["flagEdit"])?;
    let path = row["path"].as_str()?;
    if row["kind"] != "summary"
        || row["editable"] != false
        || row["depth"].as_u64() != Some(0)
        || path.is_empty()
        || path.contains('.')
        || row["unityDrawer"] == true
        || row["browseChildren"] == true
        || [
            "options",
            "enumChoice",
            "numberEdit",
            "coordinateEdit",
            "displayValues",
            "layerTable",
            "layerMaskEdit",
            "renderingMaskPreview",
            "layerNames",
            "revert",
            "referenceStatus",
            "targetId",
        ]
        .iter()
        .any(|key| !row[*key].is_null())
        || !row["value"]
            .as_str()?
            .ends_with(&format!(" · 0x{:08X}", table.before))
    {
        return None;
    }
    Some(table)
}

impl<'a> Mapping<'a> {
    pub(super) fn group(self, index: usize) -> Option<(&'a str, u32)> {
        let entry = self.groups.get(index)?;
        Some((entry["name"].as_str()?, signed_bits(&entry["bits"])?))
    }

    pub(super) fn parse(self, raw: &str) -> Result<u32> {
        let value = if raw.trim().eq_ignore_ascii_case("all") {
            self.named
        } else {
            layers::parse(raw)
                .map_err(|_| anyhow::anyhow!("Use the listed flag numbers, All or None."))?
                as u32
        };
        ensure!(
            value & !self.named == 0,
            "Use only the listed flag numbers. Other bits are preserved."
        );
        Ok(value | (self.before & !self.named))
    }

    pub(super) fn stage(self, raw: &str, action: layers::Pick) -> Option<String> {
        let mask = match action {
            layers::Pick::All => self.named,
            layers::Pick::None => 0,
            layers::Pick::Group(index, mask) if self.group(index)?.1 == mask => {
                let staged = self.parse(raw).ok()?;
                if staged & mask == mask {
                    staged & !mask
                } else {
                    staged | mask
                }
            }
            layers::Pick::Bit(bit) if bit < 32 && self.named & (1u32 << bit) != 0 => {
                self.parse(raw).ok()? ^ (1u32 << bit)
            }
            _ => return None,
        };
        Some(layers::input((mask & self.named) as i32))
    }
}

pub(super) fn draft(key: &str, row: &Value) -> Option<Value> {
    if key.is_empty() {
        return None;
    }
    let table = current(row)?;
    Some(
        json!({"op":"edit","key":key,"path":row["path"],"kind":KIND,"label":row["label"],
        "value":layers::input((table.before&table.named) as i32),"flagEdit":row["flagEdit"]}),
    )
}

pub(super) fn valid_set(row: &Value, q: &Value) -> bool {
    let Some(table) = current(row) else {
        return false;
    };
    let Some(after) = q["value"].as_i64().and_then(|n| i32::try_from(n).ok()) else {
        return false;
    };
    let changes = table.before ^ (after as u32);
    q["kind"] == KIND
        && q["flagEdit"] == row["flagEdit"]
        && q["path"] == row["path"]
        && changes != 0
        && changes & !table.named == 0
        && ["previousMask", "layerTable", "previousColor", "numberBits"]
            .iter()
            .all(|key| q.get(*key).is_none())
}

pub(super) fn finish(data: &Value, command: &Value, raw: &str) -> Result<Value> {
    let stale =
        || anyhow::anyhow!("Flag names or values changed. Cancel and refresh this component.");
    let detail = &data["detail"];
    let key = command["key"].as_str().ok_or_else(stale)?;
    if detail["key"] != key
        || !detail["nested"].is_null()
        || !data["page"].is_u64()
        || !detail["page"].is_u64()
    {
        return Err(stale());
    }
    let mut rows = detail["properties"]
        .as_array()
        .ok_or_else(stale)?
        .iter()
        .filter(|row| row["path"] == command["path"]);
    let row = rows.next().ok_or_else(stale)?;
    let original = draft(key, row).ok_or_else(stale)?;
    if rows.next().is_some()
        || ["op", "kind", "flagEdit", "value"]
            .iter()
            .any(|key| command[*key] != original[*key])
    {
        return Err(stale());
    }
    let table = current(row).ok_or_else(stale)?;
    let value = table.parse(raw)?;
    ensure!(value != table.before, "Choose different flags or cancel.");
    Ok(
        json!({"op":"set","key":key,"path":row["path"],"kind":KIND,"flagEdit":row["flagEdit"],"value":value as i32}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field() -> Value {
        let mut slots = vec![""; 32];
        slots[0] = "Local";
        slots[2] = "Remote";
        slots[31] = "High";
        json!({"kind":"summary","path":"audience","value":"Unknown · 0x80000003","editable":false,"depth":0,
            "flagEdit":{"version":1,"bits":-2147483645,"type":"Sample+Audience, Assembly-CSharp","slots":slots}})
    }
    fn mixed() -> Value {
        let mut row = field();
        row["flagEdit"]["version"] = json!(2);
        row["flagEdit"]["zero"] = json!("None");
        row["flagEdit"]["groups"] = json!([
            {"name":"Both", "bits":5},
            {"name":"HighPair", "bits":-2147483644_i32}
        ]);
        row
    }

    #[test]
    fn combined_flags_toggle_only_their_own_members_and_keep_hidden_bits() {
        let row = mixed();
        let view = current(&row).unwrap();
        let action = layers::Pick::Group(0, 5);
        assert_eq!(view.group(0), Some(("Both", 5)));
        assert_eq!(view.group(1), Some(("HighPair", 0x80000004)));
        assert_eq!(view.stage("0, 31", action).as_deref(), Some("0, 2, 31"));
        assert_eq!(view.stage("0, 2, 31", action).as_deref(), Some("31"));
        assert_eq!(view.stage("None", action).as_deref(), Some("0, 2"));
        let high = layers::Pick::Group(1, 0x80000004);
        assert_eq!(view.stage("0, 31", high).as_deref(), Some("0, 2, 31"));
        assert_eq!(view.stage("0, 2, 31", high).as_deref(), Some("0"));
        assert!(view.stage("invalid", action).is_none());
        assert!(view.stage("0", layers::Pick::Group(0, 1)).is_none());
        assert!(view.stage("0", layers::Pick::Group(1, 5)).is_none());
        assert!(current(&field()).unwrap().stage("0", action).is_none());
        let data = json!({"page":1,"detail":{"key":"box","page":2,"properties":[row]}});
        let cmd = draft("box", &row).unwrap();
        let set = finish(&data, &cmd, "0, 2, 31").unwrap();
        assert_eq!(set["value"], -2147483641);
        assert!(valid_set(&row, &set));
        let mut stale = data.clone();
        stale["detail"]["properties"][0]["flagEdit"]["groups"][0]["name"] = json!("Other");
        assert!(finish(&stale, &cmd, "0, 2, 31").is_err());
        assert!(!valid_set(&stale["detail"]["properties"][0], &set));
    }

    #[test]
    fn combined_grants_fail_closed_on_ambiguous_unbounded_or_unlisted_declarations() {
        for (path, value) in [
            ("/version", json!(1)),
            ("/zero", json!("both")),
            ("/groups", json!([])),
            ("/groups", json!(vec![json!({"bits":5, "name":"Both"}); 13])),
            ("/groups/0/name", json!("HIGH")),
            ("/groups/0/name", json!("")),
            ("/groups/0/name", json!("Invalid\nName")),
            ("/groups/0/bits", json!(0)),
            ("/groups/0/bits", json!(1)),
            ("/groups/0/bits", json!(3)),
            ("/groups/0/bits", json!(-1)),
            ("/groups/1/bits", json!(5)),
            ("/groups/1/bits", json!(2147483652u32)),
            (
                "/groups/1",
                json!({"name":"Pair","bits":-2147483644_i32,"extra":1}),
            ),
        ] {
            let mut row = mixed();
            *row["flagEdit"].pointer_mut(path).unwrap() = value;
            assert!(current(&row).is_none(), "{path}");
        }
        let mut reversed = mixed();
        reversed["flagEdit"]["groups"]
            .as_array_mut()
            .unwrap()
            .reverse();
        assert!(current(&reversed).is_none());
    }

    #[test]
    fn preserve_unlisted_bits_and_keep_high_bit_independent() {
        let row = field();
        let table = current(&row).unwrap();
        assert_eq!(table.named, 0x80000005);
        assert_eq!(table.slots[31], "High");
        assert_eq!(table.parse("None").unwrap(), 2);
        assert_eq!(table.parse("All").unwrap(), 0x80000007);
        assert_eq!(table.parse("31").unwrap(), 0x80000002);
        for input in ["1", "0, 1", "-1", "0,0", "1.0", "Unknown", "2,32"] {
            assert!(table.parse(input).is_err(), "{input}");
        }
        for (action, expected) in [
            (layers::Pick::Bit(2), "0, 2, 31"),
            (layers::Pick::Bit(31), "0"),
            (layers::Pick::None, "None"),
            (layers::Pick::All, "0, 2, 31"),
        ] {
            assert_eq!(table.stage("0, 31", action).as_deref(), Some(expected));
        }
        assert!(table.stage("0", layers::Pick::Bit(1)).is_none());
        assert!(table.stage("0", layers::Pick::Bit(32)).is_none());
    }
    #[test]
    fn malformed_and_older_grants_do_not_enable_edits() {
        for (path, v) in [
            ("/flagEdit", Value::Null),
            ("/flagEdit/version", json!(2)),
            ("/flagEdit/bits", json!(2147483651_u64)),
            ("/flagEdit/slots/2", json!("local")),
            ("/flagEdit/type", json!("")),
            ("/flagEdit/slots/0", json!("too\nlong")),
            ("/flagEdit/slots", json!(vec![""; 32])),
            ("/flagEdit/slots", json!(vec![""; 31])),
            ("/depth", json!(1)),
            ("/path", json!("group.flags")),
            ("/editable", json!(true)),
            ("/value", json!("Local · 0x00000001")),
            ("/kind", json!("enum")),
        ] {
            let mut f = field();
            *f.pointer_mut(path).unwrap() = v;
            assert!(draft("box", &f).is_none(), "{path}");
        }
        for key in [
            "unityDrawer",
            "enumChoice",
            "layerTable",
            "coordinateEdit",
            "displayValues",
            "browseChildren",
        ] {
            let mut f = field();
            f[key] = json!(true);
            assert!(draft("box", &f).is_none(), "{key}");
        }
    }
    #[test]
    fn reviewed_set_never_survives_a_slot_type_or_hidden_bit_change() {
        let row = field();
        let panel = json!({"page":1,"detail":{"key":"two","page":2,"properties":[row]}});
        let cmd = draft("two", &row).unwrap();
        assert_eq!(cmd["value"], "0, 31");
        let set = finish(&panel, &cmd, "0, 2, 31").unwrap();
        assert_eq!(set["value"], -2147483641);
        assert!(valid_set(&row, &set));
        assert!(finish(&panel, &cmd, "0, 31").is_err());
        for (path, v) in [
            ("/detail/key", json!("twin")),
            ("/detail/page", Value::Null),
            ("/detail/properties/0/flagEdit/slots/2", json!("Camera")),
            ("/detail/properties/0/flagEdit/type", json!("Another.Type")),
        ] {
            let mut updated = panel.clone();
            *updated.pointer_mut(path).unwrap() = v;
            assert!(finish(&updated, &cmd, "2").is_err(), "{path}");
        }
        for (key, v) in [
            ("value", json!(0)),
            ("value", json!(0x80000007u32)),
            ("value", json!(2.0)),
            ("flagEdit", Value::Null),
            ("previousMask", json!(0)),
            ("kind", json!("enum")),
        ] {
            let mut wrong = set.clone();
            wrong[key] = v;
            assert!(!valid_set(&row, &wrong), "{key}");
        }
    }
}
