//! Inspect submitted strings before using the localization import tool.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Entry {
    collection: String,
    key: String,
    smart: bool,
    values: BTreeMap<String, String>,
}

pub(super) struct Preview {
    entries: Vec<Entry>,
    locales: Vec<String>,
    row: usize,
    locale: usize,
    wide: bool,
    partial: bool,
}

impl Preview {
    pub(super) fn read(payload: &str) -> Result<Self, &'static str> {
        let payload: Value = serde_json::from_str(payload).map_err(|_| "Invalid localization inputs.")?;
        if payload["action"] != "import" {
            return Err("Choose Import and supply inline table data to preview translated strings.");
        }
        let tables = payload["data"]["collections"].as_array()
            .ok_or("Supply inline table data to preview translated strings.")?;
        let mut locales = BTreeSet::new();
        let mut entries = Vec::new();
        let mut partial = false;
        'tables: for table in tables {
            let (Some(collection), Some(rows)) = (table["name"].as_str(), table["entries"].as_array()) else { continue };
            if collection.is_empty() { continue; }
            if let Some(codes) = table["locales"].as_array() {
                locales.extend(codes.iter().filter_map(Value::as_str).filter(|code| !code.is_empty()).map(str::to_owned));
            }
            for row in rows {
                let (Some(key), Some(values)) = (row["key"].as_str(), row["values"].as_object()) else { continue };
                if key.is_empty() { continue; }
                if entries.len() == 256 {
                    partial = true;
                    break 'tables;
                }
                let values: BTreeMap<_, _> = values.iter().filter_map(|(code, value)| {
                    (!code.is_empty()).then_some(())?;
                    Some((code.clone(), value.as_str()?.to_owned()))
                }).collect();
                locales.extend(values.keys().cloned());
                entries.push(Entry {
                    collection: collection.to_owned(),
                    key: key.to_owned(),
                    smart: row["smart"].as_bool().unwrap_or(false),
                    values,
                });
            }
        }
        if entries.is_empty() || locales.is_empty() {
            return Err("No entries and locale codes found in these tables.");
        }
        Ok(Self { entries, locales: locales.into_iter().collect(), row: 0, locale: 0, wide: false, partial })
    }

    fn selection(&self) -> (usize, usize, bool) {
        (self.row, self.locale, self.wide)
    }
}

impl Form {
    pub(super) fn localization_panel(&self, cx: &mut Context<StudioApp>) -> Option<Div> {
        let preview = match self.localization.as_ref()? {
            Ok(preview) => preview,
            Err(why) => return Some(label(*why).text_color(rgb(MUTED)).flex_none()),
        };
        let (row_index, locale_index, wide) = preview.selection();
        let entry = &preview.entries[row_index];
        let locale = &preview.locales[locale_index];
        let key = Arc::downgrade(&self.key);
        let stamp = Arc::downgrade(&self.preview_key);
        let control = |id: &'static str, text: &'static str, target, enabled| {
            let (key, stamp) = (key.clone(), stamp.clone());
            button(id, text, if enabled { ACCENT } else { MUTED })
                .when(enabled, |button| button.on_click(cx.listener(move |app, _, _, cx| {
                    if Self::current(app, &key).is_some_and(|form| {
                        stamp.ptr_eq(&Arc::downgrade(&form.preview_key))
                            && form.shown.is_some() && form.payload(cx).ok() == form.shown
                    }) {
                        if let Some(Ok(current)) = app.editor.tool_form.as_mut().and_then(|form| form.localization.as_mut()) {
                            if current.selection() == (row_index, locale_index, wide) {
                                (current.row, current.locale, current.wide) = target;
                                cx.notify();
                            }
                        }
                    }
                })))
        };
        let (body, color) = match entry.values.get(locale) {
            Some(value) if value.is_empty() => ("Empty translation".to_owned(), WARN),
            Some(value) => (value.clone(), 0xe9eff8),
            None => ("Missing translation".to_owned(), WARN),
        };
        Some(col().p_2().gap_2().flex_none().rounded_md().bg(rgb(0x191e28))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Localization preview"))
            .child(label(format!("{} / {}", entry.collection, entry.key)))
            .child(row().flex_wrap()
                .child(control("loc-previous-entry", "Previous entry", (row_index.saturating_sub(1), locale_index, wide), row_index > 0))
                .child(label(format!("{} of {}{}", row_index + 1, preview.entries.len(), if preview.partial { " shown" } else { "" })))
                .child(control("loc-next-entry", "Next entry", (row_index + 1, locale_index, wide), row_index + 1 < preview.entries.len())))
            .child(row().flex_wrap()
                .child(control("loc-previous-locale", "Previous language", (row_index, locale_index.saturating_sub(1), wide), locale_index > 0))
                .child(label(locale.clone()))
                .child(control("loc-next-locale", "Next language", (row_index, locale_index + 1, wide), locale_index + 1 < preview.locales.len())))
            .child(div().w(px(if wide { 310. } else { 186. })).max_w_full().max_h(px(150.))
                .id("localized-text").overflow_y_scroll().rounded_sm().bg(rgb(0x10141b))
                .p_2().text_color(rgb(color)).child(body))
            .child(row().flex_wrap()
                .child(control("loc-compact", "Compact", (row_index, locale_index, false), wide))
                .child(control("loc-wide", "Wide", (row_index, locale_index, true), !wide))
                .when(entry.smart, |row| row.child(label("Smart string source")))
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_lists_keep_translations_on_the_same_entry_and_preserve_empty_values() {
        let input = r#"{"action":"import","data":{"collections":[{"name":"UI","locales":["en","ja"],"entries":[
            {"key":"button","values":{"en":"Start","fr":"Commencer"}},
            {"key":"name","smart":true,"values":{"ja":"","en":"Player {0}"}}
        ]}]}}"#;
        let result = Preview::read(input).unwrap();
        assert_eq!(result.locales, ["en", "fr", "ja"]);
        assert_eq!(result.entries[0].values.get("ja"), None);
        assert_eq!(result.entries[1].values.get("ja").map(String::as_str), Some(""));
        assert_eq!(result.entries[1].values["en"], "Player {0}");
        assert!(result.entries[1].smart);
    }
}
