//! Navigation is by visible ordinals from a specific component revision.
//! The bridge reconstructs the path. The caption is never sent back as input.
use super::*;

const PAGE_SIZE: u64 = 12;

impl Components {
    pub(super) fn property_read(&self, page: u64) -> Option<Value> {
        let detail = &self.data["detail"];
        let key = detail["key"].as_str().filter(|key| !key.is_empty())?;
        let slot_page = self.data["page"].as_u64()?;
        let mut q = json!({"op":"read","key":key,"page":slot_page,"propertyPage":page});
        let route = &detail["nested"];
        if !route.is_null() {
            if route["signature"] != self.data["signature"]
                || !route["signature"].as_str().is_some_and(|s| !s.is_empty())
                || !route["sourcePage"].is_u64()
                || route["index"].as_u64()? >= PAGE_SIZE
                || route["trail"].as_array()?.len() >= 12
            {
                return None;
            }
            q["nested"] = route.clone();
        }
        Some(q)
    }

    pub(super) fn browse_child(&self, index: usize) -> Option<Value> {
        let detail = &self.data["detail"];
        let row = detail["properties"].as_array()?.get(index)?;
        if index >= PAGE_SIZE as usize || row["browseChildren"] != true || row["editable"] != false
        {
            return None;
        }
        let mut q = self.property_read(0)?;
        let page = detail["page"].as_u64()?;
        if q["nested"].is_null() {
            let signature = self.data["signature"].as_str().filter(|s| !s.is_empty())?;
            q["nested"] = json!({"signature":signature,"sourcePage":page,"index":index,"trail":[]});
        } else {
            let child = page.checked_mul(PAGE_SIZE)?.checked_add(index as u64)?;
            if child >= detail["elementCount"].as_u64()? {
                return None;
            }
            let trail = q["nested"]["trail"].as_array_mut()?;
            if trail.len() >= 11 {
                return None;
            }
            trail.push(json!(child));
        }
        Some(q)
    }

    pub(super) fn browse_parent(&self) -> Option<Value> {
        let mut q = self.property_read(0)?;
        let step = q["nested"]["trail"].as_array_mut()?.pop();
        if let Some(step) = step {
            q["propertyPage"] = json!(step.as_u64()? / PAGE_SIZE);
        } else {
            q["propertyPage"] = q["nested"]["sourcePage"].clone();
            q.as_object_mut()?.remove("nested");
        }
        Some(q)
    }

    pub(super) fn jump_to_child(&self, input: &str) -> Result<Value> {
        let detail = &self.data["detail"];
        let count = detail["elementCount"].as_u64().unwrap_or_default();
        ensure!(
            detail["nested"].is_object()
                && count > 0
                && detail["pages"] == count.div_ceil(PAGE_SIZE),
            "Refresh the collection and try again."
        );
        let input = input.trim();
        let index = input
            .parse::<u64>()
            .ok()
            .filter(|n| *n < count && input.bytes().all(|b| b.is_ascii_digit()));
        let Some(index) = index else {
            anyhow::bail!("Enter an index from 0 to {}.", count - 1);
        };
        self.property_read(index / PAGE_SIZE)
            .ok_or_else(|| anyhow::anyhow!("The collection changed. Refresh and try again."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Components {
        let mut c = Components::default();
        c.data = json!({"page":2,"signature":"snapshot","detail":{"key":"script.7","page":5,"pages":7,
            "properties":[{"editable":true},{"editable":false,"browseChildren":true,"path":"tracks"}]}});
        c
    }

    #[test]
    fn nested_browse_recreates_the_parent_page_and_never_uses_labels_or_paths() {
        let mut c = fixture();
        assert!(c.browse_child(0).is_none());
        assert!(c.browse_child(2).is_none());
        let first = c.browse_child(1).unwrap();
        assert_eq!(
            first,
            json!({"op":"read","key":"script.7","page":2,"propertyPage":0,
            "nested":{"signature":"snapshot","sourcePage":5,"index":1,"trail":[]}})
        );
        c.data["detail"]["nested"] = first["nested"].clone();
        c.data["detail"]["page"] = json!(4);
        c.data["detail"]["elementCount"] = json!(51);
        let inner = c.browse_child(1).unwrap();
        assert_eq!(inner["nested"]["trail"], json!([49]));
        assert_eq!(inner["propertyPage"], 0);
        let page = c.property_read(4).unwrap();
        c.data["detail"]["nested"] = inner["nested"].clone();
        c.data["detail"]["page"] = json!(0);
        assert_eq!(c.browse_parent().unwrap(), page);
        c.data["detail"]["nested"] = page["nested"].clone();
        assert_eq!(
            c.browse_parent().unwrap(),
            json!({"op":"read","key":"script.7","page":2,"propertyPage":5})
        );
    }

    #[test]
    fn nested_jumps_validate_bounds_and_stale_revisions_without_issuing_writes() {
        let mut c = fixture();
        assert!(c.jump_to_child("3").is_err());
        c.data["detail"]["nested"] = c.browse_child(1).unwrap()["nested"].clone();
        c.data["detail"]["elementCount"] = json!(4096);
        c.data["detail"]["pages"] = json!(342);
        let last = c.jump_to_child(" 4095 ").unwrap();
        assert_eq!(last["propertyPage"], 341);
        assert_eq!(last["nested"], c.data["detail"]["nested"]);
        assert_eq!(last["op"], "read");
        for input in [
            "4096",
            "-1",
            "+2",
            "2.5",
            "",
            "0xff",
            "9999999999999999999999",
        ] {
            assert!(c.jump_to_child(input).is_err());
        }
        for action in [
            json!({"op":"set","key":"script.7","path":"field","value":true}),
            json!({"op":"toggle","key":"script.7","value":true}),
            json!({"op":"remove","key":"script.7"}),
        ] {
            c.data["detail"]["properties"][0]["path"] = json!("field");
            assert!(c.prepare(action).is_err());
        }
        c.data["signature"] = json!("reloaded");
        assert!(c.browse_parent().is_none());
        assert!(c.browse_child(1).is_none());
        assert!(c.jump_to_child("12").is_err());
    }
}
