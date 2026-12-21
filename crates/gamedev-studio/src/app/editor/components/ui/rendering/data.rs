//! Unity rendering layers use an unsigned 32-bit mask and a sparse table.
//! Their bit numbers have no relationship to GameObject or physics layers.
use serde_json::Value;

pub(crate) struct Preview<'a> {
    pub bits: u32,
    names: [&'a str; 32],
}

pub(crate) fn read(row: &Value) -> Option<Preview<'_>> {
    let data = &row["renderingMaskPreview"];
    if row["kind"] != "summary"
        || row["editable"] != false
        || data["version"].as_u64() != Some(1)
        || [
            "numberEdit",
            "coordinateEdit",
            "layerMaskEdit",
            "displayValues",
            "layerTable",
            "layerNames",
        ]
        .into_iter()
        .any(|key| !row[key].is_null())
    {
        return None;
    }
    let bits = u32::try_from(data["mask"].as_u64()?).ok()?;
    if row["value"] != "RenderingLayerMask"
        && !(row["path"] == "m_RenderingLayerMask"
            && row["depth"] == 0
            && row["value"].as_str()? == bits.to_string())
    {
        return None;
    }
    let slots = data["slots"].as_array()?;
    if slots.len() != 32 {
        return None;
    }
    let mut names = [""; 32];
    for (name, raw) in names.iter_mut().zip(slots) {
        *name = raw.as_str()?;
        if name.encode_utf16().count() > 96 || name.chars().any(char::is_control) {
            return None;
        }
    }
    Some(Preview { bits, names })
}

impl Preview<'_> {
    pub fn on(&self, bit: usize) -> bool {
        self.bits & (1u32 << bit) != 0
    }
    pub fn named(&self, bit: usize) -> bool {
        !self.names[bit].trim().is_empty()
    }
    fn layer(&self, bit: usize) -> String {
        let name = if self.named(bit) {
            self.names[bit]
        } else {
            "Unnamed"
        };
        format!("#{bit}  {name}")
    }
    pub fn title(&self) -> String {
        format!(
            "Rendering · 0x{:08X} · {} on",
            self.bits,
            self.bits.count_ones()
        )
    }
    pub fn description(&self) -> String {
        match self.bits {
            0 => "No rendering layers".to_owned(),
            u32::MAX => "All 32 bits, including unassigned slots".to_owned(),
            _ => (0..32)
                .filter(|&i| self.on(i))
                .map(|i| self.layer(i))
                .collect::<Vec<_>>()
                .join("   ·   "),
        }
    }
    pub fn tip(&self, bit: usize) -> String {
        let status = if self.on(bit) { "On" } else { "Off" };
        format!(
            "Rendering layer {} · {status}\nBit value 0x{:08X}\nRendering layers are separate from GameObject layers.",
            self.layer(bit),
            1u32 << bit
        )
    }
    pub fn copy_text(&self) -> String {
        let mut text = self.title();
        for bit in 0..32 {
            if self.on(bit) {
                text.push('\n');
                text.push_str(&self.layer(bit));
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(bits: u32) -> Value {
        let mut names = [""; 32];
        names[0] = "World";
        names[15] = "Rim";
        names[20] = "Rim";
        json!({"kind":"summary","value":"RenderingLayerMask","editable":false,
            "renderingMaskPreview":{"version":1,"mask":bits,"slots":names}})
    }

    #[test]
    fn signed_high_bit_holes_and_duplicate_names_stay_distinct() {
        let field = row(0x80108001);
        let p = read(&field).unwrap();
        assert_eq!(
            p.copy_text(),
            "Rendering · 0x80108001 · 4 on\n#0  World\n#15  Rim\n#20  Rim\n#31  Unnamed"
        );
        assert!(p.tip(31).contains("Bit value 0x80000000"));
        assert!(p.tip(31).contains("Unnamed · On"));
        assert!(p.tip(1).contains("Unnamed · Off"));
        assert!(p.tip(20).contains("Rim · On"));
        assert!(p.description().contains("#15  Rim"));
        let empty = row(0);
        assert_eq!(read(&empty).unwrap().description(), "No rendering layers");
        let full = row(u32::MAX);
        assert_eq!(read(&full).unwrap().copy_text().lines().count(), 33);
    }

    #[test]
    fn separate_unsigned_native_representation_must_match_the_exact_renderer_field() {
        let mut f = row(0x80000001);
        f["value"] = json!("2147483649");
        f["depth"] = json!(0);
        assert!(read(&f).is_none());
        f["path"] = json!("m_RenderingLayerMask");
        assert!(read(&f).is_some());
        f["value"] = json!("1");
        assert!(read(&f).is_none());
        f["value"] = json!("2147483649");
        f["depth"] = json!(1);
        assert!(read(&f).is_none());
    }

    #[test]
    fn malformed_rendering_tables_and_culling_metadata_cannot_mix() {
        for (key, value) in [
            ("editable", json!(true)),
            ("layerMaskEdit", json!(1)),
            ("displayValues", json!([-1])),
            ("layerTable", json!([])),
            ("numberEdit", json!("UInt32")),
            ("layerNames", json!(["World"])),
            ("value", json!("LayerMask")),
            ("renderingMaskPreview", Value::Null),
        ] {
            let mut f = row(1);
            f[key] = value;
            assert!(read(&f).is_none(), "{key}");
        }
        for (path, value) in [
            ("/mask", json!(-1)),
            ("/mask", json!(4294967296_u64)),
            ("/version", json!(2)),
            ("/slots", json!(vec![""; 31])),
            ("/slots", json!(vec![""; 33])),
            ("/slots/9", json!("wrong\nname")),
            ("/slots/9", json!(true)),
            ("/slots/1", json!("x".repeat(97))),
        ] {
            let mut f = row(1);
            *f["renderingMaskPreview"].pointer_mut(path).unwrap() = value;
            assert!(read(&f).is_none(), "{path}");
        }
    }
}
