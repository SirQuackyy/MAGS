//! Read-only navigation in the same visible property rows Unity uses to
//! authorize edits. The query is never interpreted as a writable field path.
use super::*;

const PAGE_SIZE: u64 = 12;
const MAX_PAGES: u64 = 80;

fn bounds(detail: &Value) -> Option<(u64, u64)> {
    let page = detail["page"].as_u64()?;
    let pages = detail["pages"].as_u64()?;
    let rows = detail["properties"].as_array()?.len() as u64;
    (detail["fieldFindVersion"] == 1
        && detail["nested"].is_null()
        && (2..=MAX_PAGES).contains(&pages)
        && page < pages
        && (1..=PAGE_SIZE).contains(&rows)
        && (page + 1 == pages || rows == PAGE_SIZE))
        .then_some((page, pages))
}

fn card(data: &Value) -> Option<&str> {
    let detail = &data["detail"];
    bounds(detail)?;
    let key = detail["key"].as_str().filter(|k| !k.is_empty())?;
    data["signature"].as_str().filter(|s| !s.is_empty())?;
    let mut rows = data["components"]
        .as_array()?
        .iter()
        .filter(|c| c["key"] == key);
    let row = rows.next()?;
    (rows.next().is_none() && row["missing"] == false && row["hidden"] == false).then_some(key)
}

impl Components {
    pub(super) fn can_find_field(&self) -> bool {
        card(&self.data).is_some()
    }

    pub(super) fn field_query(&self, text: &str, hit: u64) -> Result<Value> {
        let data = &self.data;
        let detail = &data["detail"];
        ensure!(
            self.can_find_field(),
            "Refresh the component to search its fields."
        );
        let query = text.trim();
        ensure!(
            query.encode_utf16().count() <= 96 && !query.chars().any(char::is_control),
            "Enter one line of up to 96 characters."
        );
        let mut request = self
            .property_read(detail["page"].as_u64().unwrap_or_default())
            .ok_or_else(|| anyhow::anyhow!("Refresh the component."))?;
        if query.is_empty() {
            ensure!(hit == 0, "Restart the field search.");
            return Ok(request);
        }
        let previous = &detail["fieldFind"];
        ensure!(
            hit == 0
                || (previous["request"]["query"] == query
                    && previous["request"]["signature"] == data["signature"]
                    && previous["count"]
                        .as_u64()
                        .is_some_and(|n| hit < n && n <= MAX_PAGES * PAGE_SIZE)),
            "The result list changed. Search again."
        );
        request["fieldFind"] = json!({"signature":data["signature"], "query":query, "hit":hit});
        Ok(request)
    }

    // Both the call site and reply validator use the same canonical request.
    // This excludes arbitrary addresses, nested routes and target overrides.
    pub(super) fn valid_field_request(&self, request: &Value) -> bool {
        if request.get("fieldFind").is_none() {
            return true;
        }
        let query = &request["fieldFind"];
        query["query"]
            .as_str()
            .zip(query["hit"].as_u64())
            .is_some_and(|(q, hit)| self.field_query(q, hit).as_ref().ok() == Some(request))
    }

    pub(super) fn matches_field_read(&self, args: &Value, state: &Value) -> bool {
        let panel = &state["inspector"];
        let result = &panel["detail"]["fieldFind"];
        let Some(request) = args.get("fieldFind") else {
            return result.is_null();
        };
        let Some((query, hit)) = request["query"].as_str().zip(request["hit"].as_u64()) else {
            return false;
        };
        let Ok(canonical) = self.field_query(query, hit) else {
            return false;
        };
        let detail = &panel["detail"];
        let Some((page, pages)) = bounds(detail) else {
            return false;
        };
        let Some(count) = result["count"].as_u64() else {
            return false;
        };
        let old = &self.data["detail"];
        if query.is_empty()
            || canonical
                .as_object()
                .is_none_or(|fields| fields.iter().any(|(k, v)| args[k] != *v))
            || ["nested", "focusSlot", "expectedSlots", "browse"]
                .iter()
                .any(|k| args.get(*k).is_some())
            || state["inspectorStamp"] != self.stamp
            || card(panel).is_none()
            || card(panel) != card(&self.data)
            || panel["components"] != self.data["components"]
            || panel["signature"] != self.data["signature"]
            || detail["pages"] != old["pages"]
            || result["request"] != *request
            || count > pages * PAGE_SIZE
            || (old["fieldFind"]["request"]["query"] == query && old["fieldFind"]["count"] != count)
        {
            return false;
        }
        let rows = detail["properties"].as_array().unwrap();
        let query = query.to_lowercase();
        let matches = |row: &Value| {
            ["label", "path"].iter().any(|k| {
                row[*k]
                    .as_str()
                    .is_some_and(|v| v.to_lowercase().contains(&query))
            })
        };
        if count == 0 {
            return hit == 0
                && result.get("index").is_some_and(Value::is_null)
                && old["page"] == page
                && !rows.iter().any(matches);
        }
        let Some(index) = result["index"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|n| *n < rows.len())
        else {
            return false;
        };
        let row = &rows[index];
        let before = rows[..index].iter().filter(|p| matches(p)).count() as u64;
        let after = rows[index + 1..].iter().filter(|p| matches(p)).count() as u64;
        // The visible neighbours must agree with their ranks. On either
        // edge page we also know exactly how many prior/later matches exist.
        hit < count
            && (before..=before + page * PAGE_SIZE).contains(&hit)
            && (after..=after + (pages - page - 1) * PAGE_SIZE).contains(&(count - hit - 1))
            && row["path"].as_str().is_some_and(|p| !p.is_empty())
            && matches(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(playing: bool) -> Editor {
        let fields = (0..12)
            .map(|n| json!({"path":format!("field{n}"),"label":"Current","editable":false}))
            .collect::<Vec<_>>();
        let state = json!({"componentInspector":1,"epoch":"now","playing":playing,"revision":3,
            "selection":{"id":"one","scene":"Pier"},"inspectorStamp":"ordered",
            "inspector":{"signature":"bytes","count":2,"page":0,"pages":1,
                "components":[{"key":"transform","missing":false,"hidden":false},
                    {"key":"author","type":"Twin.Signal","scriptAssembly":"Live","missing":false,"hidden":false}],
                "detail":{"key":"author","fieldFindVersion":1,"page":0,"pages":2,"properties":fields}}});
        let mut e = Editor {
            state,
            modern: true,
            connected: true,
            ..Default::default()
        };
        e.components.update(&e.state, true);
        e
    }

    fn found(e: &Editor) -> (Value, Value) {
        let q = e.components.field_query("  LEVEL ", 0).unwrap();
        let mut s = e.state.clone();
        let d = &mut s["inspector"]["detail"];
        d["page"] = json!(1);
        d["properties"] = json!([
            {"path":"other","label":"Other","editable":true,"kind":"bool","value":true},
            {"path":"audio.level","label":"Audio Level","editable":false,"kind":"float","value":1.25}]);
        d["fieldFind"] = json!({"request":q["fieldFind"],"index":1,"count":1});
        (q, s)
    }

    fn check(e: &mut Editor, mut q: Value, s: Value) -> bool {
        q["id"] = json!("one");
        q["action"] = json!("inspect");
        q["revision"] = json!(3);
        e.components.pending = true;
        e.checked_inspector_reply(&Operation::Objects(q), Ok(s))
            .is_some_and(|r| r.is_ok())
    }

    #[test]
    fn search_is_one_signed_read_and_can_land_on_a_later_ordinary_page() {
        for playing in [true, false] {
            let mut e = source(playing);
            let (q, s) = found(&e);
            assert_eq!(
                q,
                json!({"op":"read","key":"author","page":0,"propertyPage":0,
                "fieldFind":{"signature":"bytes","query":"LEVEL","hit":0}})
            );
            assert!(e.components.valid_field_request(&q));
            assert!(check(&mut e, q, s.clone()));
            e.components.data = s["inspector"].clone();
            let clear = e.components.field_query("", 0).unwrap();
            assert_eq!(
                clear,
                json!({"op":"read","key":"author","page":0,"propertyPage":1})
            );
            assert!(e.components.field_query("LEVEL", 1).is_err());
            assert!(e.components.field_query("field2", 0).is_ok());
        }
    }

    #[test]
    fn field_search_never_attaches_to_a_changed_page_or_unrelated_field() {
        for race in [
            "signature",
            "other query",
            "sibling",
            "wrong count",
            "type",
            "invalid page",
            "key",
            "index",
            "label",
            "hidden",
            "version",
            "selection",
            "epoch",
            "revision",
            "stamp",
            "missing hit",
            "short page",
            "nested",
        ] {
            let mut e = source(false);
            let (q, mut s) = found(&e);
            let d = &mut s["inspector"]["detail"];
            match race {
                "signature" => s["inspector"]["signature"] = json!("changed"),
                "sibling" => s["inspector"]["components"][0]["key"] = json!("changed"),
                "wrong count" => d["fieldFind"]["count"] = json!(2),
                "other query" => d["fieldFind"]["request"]["query"] = json!("Other"),
                "type" => s["inspector"]["components"][1]["scriptAssembly"] = json!("Elsewhere"),
                "invalid page" => d["page"] = json!(2),
                "key" => d["key"] = json!("transform"),
                "index" => d["fieldFind"]["index"] = json!(15),
                "label" => d["fieldFind"]["index"] = json!(0),
                "hidden" => s["inspector"]["components"][1]["hidden"] = json!(true),
                "version" => d["fieldFindVersion"] = Value::Null,
                "selection" => s["selection"]["id"] = json!("two"),
                "epoch" => s["epoch"] = json!("then"),
                "revision" => s["revision"] = json!(4),
                "stamp" => s["inspectorStamp"] = json!("moved"),
                "missing hit" => d["fieldFind"] = Value::Null,
                "short page" => d["page"] = json!(0),
                "nested" => d["nested"] = json!({}),
                _ => unreachable!(),
            }
            assert!(!check(&mut e, q, s), "{race}");
        }
    }

    #[test]
    fn legacy_nested_injected_and_out_of_range_lookups_are_disabled() {
        let mut e = source(true);
        let c = &mut e.components;
        for text in ["level\ninvalid", "level\u{0}name", "🕯".repeat(49).as_str()] {
            assert!(c.field_query(text, 0).is_err());
        }
        let q = c.field_query("Light", 0).unwrap();
        assert!(c.field_query("Light", 1).is_err());
        for k in [
            "path",
            "keyOverride",
            "expectedSlots",
            "browse",
            "nested",
            "focusSlot",
            "value",
        ] {
            let mut bad = q.clone();
            bad[k] = json!("target");
            assert!(!c.valid_field_request(&bad));
        }
        let mut bad = q.clone();
        bad["fieldFind"]["path"] = json!("hidden");
        assert!(!c.valid_field_request(&bad));
        c.data["detail"]["nested"] = json!({});
        assert!(c.field_query("level", 0).is_err());
        c.data["detail"]["nested"] = Value::Null;
        c.data["detail"]["fieldFindVersion"] = Value::Null;
        assert!(c.field_query("level", 0).is_err());
        assert!(c.property_read(1).is_some());
    }

    #[test]
    fn a_filtered_page_cannot_admit_an_edit_for_an_invisible_sibling() {
        let mut e = source(false);
        let (_, response) = found(&e);
        e.components.data = response["inspector"].clone();
        let edit = json!({"op":"set","key":"author","kind":"bool","path":"other","value":false});
        let error = e.components.prepare(edit.clone()).unwrap_err().to_string();
        assert!(error.contains("Show the field"));
        e.components.data["detail"]["fieldFind"] = Value::Null;
        let direct = e.components.prepare(edit).unwrap();
        assert_eq!(direct["path"], "other");
        assert_eq!(direct["signature"], "bytes");
        assert_eq!(direct["propertyPage"], 1);
        assert!(direct.get("fieldFind").is_none());
    }

    #[test]
    fn empty_results_cannot_move_the_page_and_hit_navigation_keeps_its_query() {
        let mut e = source(false);
        let mut s = e.state.clone();
        let q = e.components.field_query("absent", 0).unwrap();
        s["inspector"]["detail"]["fieldFind"] =
            json!({"request":q["fieldFind"],"count":0,"index":null});
        assert!(check(&mut e, q.clone(), s.clone()));
        s["inspector"]["detail"]["page"] = json!(1);
        assert!(!check(&mut e, q, s));
        let (q, mut s) = found(&e);
        s["inspector"]["detail"]["fieldFind"]["count"] = json!(2);
        e.components.data = s["inspector"].clone();
        assert_eq!(
            e.components.field_query("LEVEL", 1).unwrap()["fieldFind"]["hit"],
            1
        );
        assert!(e.components.field_query("another", 1).is_err());
        assert_eq!(q["fieldFind"]["hit"], 0);
    }
}
