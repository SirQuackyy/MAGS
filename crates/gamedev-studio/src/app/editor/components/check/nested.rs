//! Isolated read-only replay. A plain Board has one material. The explicitly
//! seeded variant has three child pages with a distinctive final material.
use super::*;

const MARKER: &str = ".mags-nested-materials";

pub(super) fn marked(root: &Path) -> bool {
    let file = |name: &str| {
        let path = root.join(name);
        path.is_file() && path.canonicalize().is_ok_and(|p| p == path)
    };
    root.file_name().is_some_and(|name| name == "Lab")
        && !root.join(".git").exists()
        && [
            "MAGS_COMPONENT_KEYS",
            "MAGS_COMPONENT_WRITE",
            "MAGS_COMPONENT_FIND",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && file("Assets/Oak.mat")
        && match std::env::var("MAGS_COMPONENT_NESTED").as_deref() {
            Ok("board") => !root.join(MARKER).exists() && !root.join(MARKER).is_symlink(),
            Ok("board25") => {
                file(MARKER)
                    && file("Assets/Editor/PierNestedLab.cs")
                    && file("Assets/Iron.mat")
                    && std::fs::read_to_string(root.join(MARKER))
                        .as_deref()
                        .is_ok_and(|s| s == "board-materials-v1")
            }
            _ => false,
        }
}

pub(super) fn boards(rows: &[Value], id: &str) -> bool {
    let mut deck = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r["scene"] == SCENE && r["name"] == "Planks");
    let Some((index, root)) = deck.next() else {
        return false;
    };
    let mut ids = std::collections::HashSet::new();
    root["depth"] == 0
        && deck.next().is_none()
        && rows
            .iter()
            .filter(|r| r["scene"] == SCENE && r["name"] == "Board")
            .count()
            == 24
        && rows.get(index + 1..index + 25).is_some_and(|boards| {
            boards[0]["id"] == id
                && boards.iter().all(|r| {
                    r["depth"] == 1
                        && r["name"] == "Board"
                        && r["scene"] == SCENE
                        && r["prefab"] == false
                        && r["id"].as_str().is_some_and(|s| {
                            s.starts_with("GlobalObjectId_") && ids.insert(s.to_owned())
                        })
                })
        })
}

struct Parent {
    key: Value,
    signature: Value,
    detail: Value,
    index: usize,
    size: usize,
}

impl Parent {
    fn verify(&self, test: &Replay, cx: &mut AsyncApp, page: usize, step: &str) -> Result<()> {
        test.clean(cx, |c| {
            let d = &c.data["detail"];
            let route = &d["nested"];
            let rows = d["properties"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("no children"))?;
            ensure!(
                c.data["signature"] == self.signature
                    && d["key"] == self.key
                    && d["parentPath"] == "m_Materials"
                    && d["page"] == page
                    && d["pages"] == self.size.div_ceil(12)
                    && d["elementCount"] == self.size
                    && d["truncated"] == false
                    && route["signature"] == self.signature
                    && route["index"] == self.index
                    && route["sourcePage"] == self.detail["page"]
                    && route["trail"] == json!([])
                    && page * 12 < self.size
                    && rows.len() == (self.size - page * 12).min(12)
                    && c.field.is_none()
                    && c.confirm.is_none()
                    && c.catalog.is_null(),
                "wrong component, revision, route or child page at {step}"
            );
            for (offset, row) in rows.iter().enumerate() {
                let i = page * 12 + offset;
                let material = if i == 24 { "Iron" } else { "Oak" };
                ensure!(
                    row["path"] == format!("m_Materials.Array.data[{i}]")
                        && row["editable"] == false
                        && row["targetId"].is_null()
                        && row["kind"] == "reference"
                        && row["referenceStatus"] == "asset"
                        && row["value"] == format!("Asset · {material} (Material)"),
                    "unexpected material or write affordance at {i}"
                );
            }
            println!(
                "MAGS_NESTED_PAGE {}",
                json!({"step":step,"page":page,"count":rows.len(),
                "last":rows.last().unwrap()["value"],"editable":false,"signature":self.signature})
            );
            Ok(())
        })
    }
}

async fn jump(test: &Replay, cx: &mut AsyncApp) -> Result<()> {
    test.press(cx, "property-jump").await?;
    let (input, ticket) = test.clean(cx, |c| {
        let field = c
            .field
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("index dialog missing"))?;
        ensure!(c.accepts(&field.ticket));
        Ok((field.input.clone(), c.token.clone()))
    })?;
    for (q, name) in [("25", "index-refused"), ("24", "index-accepted")] {
        wait(cx, 200).await;
        test.clean(cx, |c| {
            ensure!(c.accepts(&ticket) && c.field.as_ref().is_some_and(|d| d.input == input));
            Ok(())
        })?;
        cx.update_window(test.window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && input.read(cx).focus_handle().is_focused(w)
                    && !input.read(cx).composition_pending(),
                "index field lost focus"
            );
            let len = input.read(cx).text.encode_utf16().count();
            input.update(cx, |f, cx| f.replace_text_in_range(Some(0..len), q, w, cx));
            ensure!(input.read(cx).text == q && !input.read(cx).composition_pending());
            w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
            Ok(())
        })??;
        test.idle(cx, name).await?;
        test.clean(cx, |c| {
            ensure!(c.field.is_some() == (q == "25") && c.accepts(&ticket) == (q == "25"));
            Ok(())
        })?;
    }
    Ok(())
}

pub(super) async fn run(test: &Replay, cx: &mut AsyncApp) -> Result<()> {
    ensure!(marked(&test.root) && test.source_name == "Board");
    let size = if test.root.join(MARKER).is_file() {
        25
    } else {
        1
    };
    let key = test.clean(cx, |c| {
        let rows = c.data["components"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("no components"))?;
        let mut renderers = rows
            .iter()
            .filter(|r| r["type"] == "UnityEngine.MeshRenderer");
        let renderer = renderers
            .next()
            .ok_or_else(|| anyhow::anyhow!("no MeshRenderer"))?;
        ensure!(
            renderers.next().is_none()
                && renderer["hidden"] == false
                && renderer["missing"] == false
                && renderer["key"].as_str().is_some_and(|key| !key.is_empty())
        );
        Ok(renderer["key"].clone())
    })?;
    test.press(cx, "component-read-renderer").await?;
    let mut page = 0;
    let parent = loop {
        let found = test.clean(cx, |c| {
            let d = &c.data["detail"];
            ensure!(
                d["key"] == key
                    && d["page"] == page
                    && d["nested"].is_null()
                    && c.data["signature"].is_string()
            );
            let rows = d["properties"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("no renderer fields"))?;
            if let Some(index) = rows.iter().position(|r| r["path"] == "m_Materials") {
                ensure!(
                    rows[index]["editable"] == false
                        && rows[index]["browseChildren"] == true
                        && rows[index]["elementCount"] == size
                );
                Ok(Some(Parent {
                    key: key.clone(),
                    signature: c.data["signature"].clone(),
                    detail: d.clone(),
                    index,
                    size,
                }))
            } else {
                ensure!(
                    d["nextPage"] == page + 1 && page < 79,
                    "renderer materials not found"
                );
                Ok(None)
            }
        })?;
        if let Some(value) = found {
            break value;
        }
        test.press(cx, "property-next").await?;
        page += 1;
    };
    println!(
        "MAGS_NESTED_SOURCE {}",
        json!({"source":test.id,"key":key,"revision":test.revision,
        "tree":test.tree,"signature":parent.signature,"page":page,"index":parent.index,"size":size})
    );
    test.press(cx, "property-browse-materials").await?;
    parent.verify(test, cx, 0, "browse")?;
    if size == 25 {
        for (name, page) in [
            ("property-next", 1),
            ("property-prev", 0),
            ("property-last", 2),
            ("property-first", 0),
        ] {
            test.press(cx, name).await?;
            parent.verify(test, cx, page, name)?;
        }
        jump(test, cx).await?;
        parent.verify(test, cx, 2, "index-accepted")?;
    }
    let hold = std::env::var("MAGS_COMPONENT_HOLD_MS")
        .unwrap_or_else(|_| "0".to_owned())
        .parse::<u64>()?;
    ensure!(hold <= 5000);
    if hold > 0 {
        println!("MAGS_NESTED_CAPTURE");
        wait(cx, hold).await;
    }
    test.press(cx, "property-back").await?;
    test.clean(cx, |c| {
        ensure!(
            c.data["detail"] == parent.detail
                && c.data["signature"] == parent.signature
                && c.field.is_none()
                && c.confirm.is_none()
                && c.catalog.is_null(),
            "Back did not restore the same renderer property page"
        );
        println!(
            "MAGS_NESTED_DONE {}",
            json!({"source":test.id,"revision":test.revision,"tree":test.tree,
            "signature":parent.signature,"page":page,"size":size,"dirty":false,"write":false})
        );
        Ok(())
    })
}
