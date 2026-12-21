//! Group rows describe actual Unity slots and never stand in for an edit target.
use super::*;

const SLOT_LIMIT: u64 = 384;
const TYPE_LIMIT: usize = 64;

struct Row<'a> {
    name: &'a str,
    type_name: &'a str,
    assembly: &'a str,
    members: u64,
    min: u64,
    max: u64,
    total: u64,
    on: u64,
    off: u64,
}

struct Comparison<'a> {
    rows: Vec<Row<'a>>,
    missing: u64,
    missing_members: u64,
}

fn read(group: &Value, members: u64) -> Option<Comparison<'_>> {
    let data = &group["componentComparison"];
    if data["limited"] != false || !(2..=16).contains(&members) {
        return None;
    }
    let missing = data["missingSlots"].as_u64()?;
    let missing_members = data["objectsWithMissing"].as_u64()?;
    let types = data["types"].as_array()?.as_slice();
    if missing > SLOT_LIMIT || missing_members > members || missing_members > missing
        || (missing_members == 0) != (missing == 0) || types.len() > TYPE_LIMIT
    {
        return None;
    }
    let mut keys = HashSet::new();
    let mut total_slots = missing;
    let mut rows = Vec::with_capacity(types.len());
    for item in types {
        let text = |key: &str| item[key].as_str().filter(|v| !v.is_empty());
        let row = Row {
            name: text("name")?,
            type_name: text("type")?,
            assembly: text("assembly")?,
            members: item["objects"].as_u64()?,
            min: item["min"].as_u64()?,
            max: item["max"].as_u64()?,
            total: item["total"].as_u64()?,
            on: item["enabled"].as_u64()?,
            off: item["disabled"].as_u64()?,
        };
        let without = item["withoutToggle"].as_u64()?;
        if !keys.insert((row.type_name, row.assembly))
            || !(1..=members).contains(&row.members)
            || row.max == 0 || row.max > SLOT_LIMIT
            || row.min > row.max || row.total > SLOT_LIMIT
            || (row.min == 0) != (row.members != members)
            || row.total < row.members.max(row.max).max(row.min * row.members)
            || row.total > row.max * row.members
            || row.on.checked_add(row.off)?.checked_add(without)? != row.total
        {
            return None;
        }
        total_slots += row.total;
        if total_slots > SLOT_LIMIT {
            return None;
        }
        rows.push(row);
    }
    Some(Comparison { rows, missing, missing_members })
}

impl Row<'_> {
    fn counts(&self, selected: u64) -> String {
        if self.members < selected {
            format!("{}/{} objects", self.members, selected)
        } else if self.min == self.max {
            format!("{} each", self.min)
        } else {
            format!("{}–{} per object", self.min, self.max)
        }
    }

    fn state(&self) -> Option<String> {
        let toggled = self.on + self.off;
        if toggled == 0 {
            None
        } else if toggled != self.total {
            Some(format!("{} enabled · {} disabled · {} without toggle",
                self.on, self.off, self.total - toggled))
        } else if self.off == 0 {
            Some("Enabled".into())
        } else if self.on == 0 {
            Some("Disabled".into())
        } else {
            Some(format!("{} enabled · {} disabled", self.on, self.off))
        }
    }
}

pub(super) fn panel(app: &StudioApp, group: &Value, selected: usize, cx: &mut Context<StudioApp>) -> Option<Div> {
    let data = &group["componentComparison"];
    if data.is_null() {
        return None;
    }
    let mut body = div().flex().flex_col().gap_1().min_w_0().child("Components");
    if data["limited"] == true {
        return Some(body.child(label("Select fewer objects to compare their components.")));
    }
    let Some(comparison) = read(group, selected as u64) else {
        return Some(body.child(label("Component comparison unavailable. Refresh the Hierarchy.")));
    };
    let review = super::boolean::visible_review(app, cx);
    for (index, item) in comparison.rows.iter().enumerate() {
        let ambiguous = comparison.rows.iter().filter(|r| r.name == item.name).count() > 1;
        let title = if ambiguous { format!("{} · {}", item.type_name, item.assembly) } else { item.name.to_owned() };
        let mut line = div().flex().flex_col().gap_0().min_w_0().rounded_md().px_2().py_1().bg(rgb(0x1b2432))
            .child(row().min_w_0().child(div().flex_1().min_w_0().truncate().child(title))
                .child(label(item.counts(selected as u64)).flex_none()));
        if let Some(state) = item.state() {
            line = line.child(label(state));
        }
        let line = line
            .children(super::boolean::panel(app, item.type_name, Some(item.assembly), review, cx))
            .children(super::boolean::panel(app, item.type_name, None, review, cx))
            .children(super::boolean::fields::panel(
                app, item.type_name, item.assembly, index, cx,
            ))
            .id(("group-component-row", index));
        #[cfg(debug_assertions)]
        let line = match index {
            0 => measured(&app.editor, "group-component-first", line),
            1 => measured(&app.editor, "group-component-second", line),
            _ => line,
        };
        body = body.child(line);
    }
    if comparison.missing > 0 {
        let slot_label = if comparison.missing == 1 { "slot" } else { "slots" };
        let missing = label(format!("Missing scripts · {} {slot_label} on {} of {} objects",
            comparison.missing, comparison.missing_members, selected)).id("group-component-missing");
        #[cfg(debug_assertions)]
        let missing = measured(&app.editor, "group-component-missing", missing);
        body = body.child(missing);
    }
    Some(body)
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app::editor) fn check_component_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.as_ref().filter(|p| {
            p.join(".mags-group-component-fixture").is_file()
                && !p.join("ProjectSettings").exists()
                && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        }).cloned() else {
            return;
        };
        if self.backend.studio().is_some() {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            for _ in 0..100 {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                let ready = this.update(cx, |app, _| {
                    let e = &app.editor;
                    let group = &e.state["selectionGroup"];
                    let hit = e.lab_targets.borrow();
                    if e.lab.as_ref() != Some(&root) || !e.connected || e.state["epoch"] != "group-component-fixture"
                        || e.state["selection"] != Value::Null || e.state["playing"] != false || e.state["dirty"] != false
                        || app.backend.studio().is_some()
                        || !["group-component-first", "group-component-second", "group-component-missing"]
                            .iter().all(|name| hit.get(name).is_some_and(|b| b.size.width > px(30.) && b.size.height > px(8.)))
                    {
                        return None;
                    }
                    let c = read(group, 2)?;
                    Some(json!({
                        "names":c.rows.iter().map(|r| r.name).collect::<Vec<_>>(),
                        "counts":c.rows.iter().map(|r| r.counts(2)).collect::<Vec<_>>(),
                        "enabled":c.rows.iter().map(|r| r.state()).collect::<Vec<_>>(),
                        "missing":c.missing, "memberCount":group["count"]
                    }))
                });
                if let Ok(Some(ready)) = ready {
                    println!("MAGS_COMPONENT_COMPARISON {ready}");
                    cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
                    cx.update(|app| app.quit());
                    return;
                }
            }
            eprintln!("MAGS_COMPONENT_COMPARISON_FAILED no verified paint");
            cx.update(|app| app.quit());
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_slots_preserve_multiplicity_partial_presence_and_mixed_enabled() {
        let group = json!({"componentComparison":{"limited":false,"missingSlots":1,"objectsWithMissing":1,"types":[
            {"name":"BoxCollider","type":"UnityEngine.BoxCollider","assembly":"UnityEngine.PhysicsModule",
             "objects":2,"min":1,"max":2,"total":3,"enabled":2,"disabled":1,"withoutToggle":0},
            {"name":"Light","type":"UnityEngine.Light","assembly":"UnityEngine.CoreModule",
             "objects":1,"min":0,"max":1,"total":1,"enabled":1,"disabled":0,"withoutToggle":0}
        ]}});
        let found = read(&group, 2).unwrap();
        assert_eq!(found.rows[0].counts(2), "1–2 per object");
        assert_eq!(found.rows[0].state().as_deref(), Some("2 enabled · 1 disabled"));
        assert_eq!(found.rows[1].counts(2), "1/2 objects");
        assert_eq!(found.missing, 1);
        let mut duplicate = group.clone();
        let items = duplicate["componentComparison"]["types"].as_array_mut().unwrap();
        items.push(items[0].clone());
        assert!(read(&duplicate, 2).is_none());
        let mut malformed = group;
        malformed["componentComparison"]["types"][0]["withoutToggle"] = json!(u64::MAX);
        assert!(read(&malformed, 2).is_none());
        assert!(read(&json!({"members":[]}), 2).is_none());
    }
}
