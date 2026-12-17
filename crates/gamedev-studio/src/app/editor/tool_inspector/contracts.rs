//! Local input checks for the schema vocabulary actually advertised by Studio MCP.
//! Passing these checks makes a draft portable. It never authorizes execution.
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::{fmt, sync::LazyLock};

pub(super) static FORMS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("forms.json")).expect("generated tool contracts")
});
pub(super) const MAX_BYTES: usize = 32768;

// Do not silently change a nested user-supplied object by keeping the last key.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Decode;
        impl<'de> Visitor<'de> for Decode {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value with unique fields")
            }
            fn visit_bool<E: Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E: Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E: Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E: Error>(self, v: f64) -> Result<Unique, E> {
                if !v.is_finite() {
                    return Err(E::custom("nonfinite"));
                }
                Ok(Unique(v.into()))
            }
            fn visit_str<E: Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E: Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut items: S) -> Result<Unique, S::Error> {
                let mut values = vec![];
                while let Some(Unique(v)) = items.next_element::<Unique>()? {
                    values.push(v)
                }
                Ok(Unique(values.into()))
            }
            fn visit_map<M: MapAccess<'de>>(self, mut input: M) -> Result<Unique, M::Error> {
                let mut values = Map::new();
                while let Some(key) = input.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(M::Error::custom("repeated field"));
                    }
                    values.insert(key, input.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(values)))
            }
        }
        de.deserialize_any(Decode)
    }
}

/// Results share the form parser's duplicate-key and non-finite checks.
pub(crate) fn unique_value(text: &str) -> Option<Value> {
    serde_json::from_str::<Unique>(text).ok().map(|v| v.0)
}

pub(super) fn kind(spec: &Value) -> &str {
    spec["type"].as_str().unwrap_or("JSON")
}

pub(super) fn parse(spec: &Value, text: &str, required: bool) -> Result<Option<Value>, String> {
    if text.trim().is_empty() {
        return if required {
            Err("Required".into())
        } else {
            Ok(None)
        };
    }
    if text.len() > MAX_BYTES {
        return Err("Limit the input to 32 KiB".into());
    }
    let value = if kind(spec) == "string" {
        Value::String(text.to_owned())
    } else {
        serde_json::from_str::<Unique>(text)
            .map_err(|_| format!("Enter valid {} without repeated keys", kind(spec)))?
            .0
    };
    validate(spec, &value)?;
    Ok(Some(value))
}

fn validate(spec: &Value, v: &Value) -> Result<(), String> {
    let ty = kind(spec);
    let valid = match ty {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "number" => v.as_f64().is_some_and(f64::is_finite),
        "integer" => v.is_i64() || v.is_u64(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "JSON" => true,
        _ => false,
    };
    if !valid {
        return Err(format!("Expected {ty}"));
    }
    if spec["enum"]
        .as_array()
        .is_some_and(|allowed| !allowed.contains(v))
    {
        return Err("Choose a listed value".into());
    }
    if let Some(n) = v.as_f64() {
        if let Some(bound) = spec["minimum"].as_f64().filter(|&x| n < x) {
            return Err(format!("Minimum {bound}"));
        }
        if let Some(bound) = spec["maximum"].as_f64().filter(|&x| n > x) {
            return Err(format!("Maximum {bound}"));
        }
    }
    if let Some(items) = v.as_array() {
        if let Some(n) = spec["minItems"]
            .as_u64()
            .filter(|&x| (items.len() as u64) < x)
        {
            return Err(format!("At least {n} items"));
        }
        if let Some(n) = spec["maxItems"]
            .as_u64()
            .filter(|&x| (items.len() as u64) > x)
        {
            return Err(format!("At most {n} items"));
        }
        if let Some(item) = spec.get("items") {
            for (i, x) in items.iter().enumerate() {
                validate(item, x).map_err(|why| format!("Item {} · {why}", i + 1))?;
            }
        }
    }
    if let Some(obj) = v.as_object() {
        if let Some(required) = spec["required"].as_array() {
            for k in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(k) {
                    return Err(format!("Missing {k}"));
                }
            }
        }
        for (k, x) in obj {
            if let Some(field) = spec["properties"].get(k) {
                validate(field, x).map_err(|why| format!("{k} · {why}"))?;
            } else if spec["additionalProperties"] == false {
                return Err("Unexpected input".into());
            }
        }
    }
    Ok(())
}

pub(super) fn encode(spec: &Value, args: Map<String, Value>) -> Result<String, String> {
    let value = Value::Object(args);
    validate(spec, &value)?;
    let raw = serde_json::to_string(&value).map_err(|_| "Could not encode inputs")?;
    if raw.len() > MAX_BYTES {
        return Err("Limit all inputs to 32 KiB".into());
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn sample(spec: &Value) -> Value {
        if let Some(first) = spec["enum"].as_array().and_then(|v| v.first()) {
            return first.clone();
        }
        match kind(spec) {
            "object" => Value::Object(
                spec["properties"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, s)| (k.clone(), sample(s)))
                    .collect(),
            ),
            "array" => Value::Array(vec![
                sample(&spec["items"]);
                spec["minItems"].as_u64().unwrap_or(1) as usize
            ]),
            "integer" | "number" => spec
                .get("minimum")
                .cloned()
                .or_else(|| spec.get("maximum").cloned())
                .unwrap_or(json!(1)),
            "string" => json!("Value"),
            "boolean" => json!(false),
            "JSON" => json!({"a":2}),
            _ => panic!("unhandled type"),
        }
    }
    #[test]
    fn all_registered_contracts_check_every_field_and_reject_missing_and_unknown_arguments() {
        let forms = FORMS.as_object().unwrap();
        assert_eq!(forms.len(), 191);
        let mut n = 0;
        for (id, s) in forms {
            let original = sample(s);
            let mut args = original.as_object().unwrap().clone();
            let text = encode(s, args.clone()).unwrap_or_else(|e| panic!("{id} {e}"));
            assert_eq!(serde_json::from_str::<Unique>(&text).unwrap().0, original);
            for (k, f) in s["properties"].as_object().unwrap() {
                n += 1;
                let raw = if original[k].is_string() {
                    original[k].as_str().unwrap().to_owned()
                } else {
                    original[k].to_string()
                };
                assert_eq!(
                    parse(f, &raw, true).unwrap().unwrap(),
                    original[k],
                    "{id} {k}"
                );
            }
            for k in s["required"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
            {
                let mut missing = args.clone();
                missing.remove(k);
                assert!(encode(s, missing).is_err(), "{id} {k}");
            }
            args.insert("__invalid".into(), true.into());
            assert!(encode(s, args).is_err(), "{id}");
        }
        assert_eq!(n, 939);
    }
    #[test]
    fn input_roundtrip_rejects_duplicates_trailing_data_wrong_types_and_out_of_range_values() {
        let f = json!({"type":"array","minItems":1,"maxItems":1,"items":{"type":"object","required":["n"],"properties":{"n":{"type":"integer","minimum":0,"maximum":3}}}});
        for bad in [
            r#"[{"n":1,"n":3}]"#,
            r#"[{"n":2,"\u006e":3}]"#,
            r#"[{"n":0}] true"#,
            "[]",
            "[{},{}]",
            "[{}]",
            r#"[{"n":1.5}]"#,
            r#"[{"n":4}]"#,
            r#"[{"n":-1}]"#,
            "null",
            "NaN",
        ] {
            assert!(parse(&f, bad, false).is_err(), "{bad}");
        }
        assert_eq!(
            parse(&f, r#"[{"n":0}]"#, true).unwrap(),
            Some(json!([{"n":0}]))
        );
        assert_eq!(parse(&f, "", false).unwrap(), None);
        assert!(parse(&f, " ", true).is_err());
        assert!(parse(&json!({"type":"string","enum":["on"]}), "ON", true).is_err());
        assert!(parse(&json!({"type":"string"}), &"a".repeat(MAX_BYTES + 1), true).is_err());
        assert_eq!(
            parse(&json!({"type":"string"}), "  雪 ", true).unwrap(),
            Some(json!("  雪 "))
        );
    }
}
