//! Token totals from the archived project ledger report.
use gpui::{div, prelude::*, relative, rgb, Div};
use serde::Deserialize;
use serde_json::Value;
use studio_core::{roles::ALL_ROLES, usage::Tokens, Role};

use crate::widgets::theme::{ACCENT, MUTED};

pub(super) struct SavedUsage {
    overall: Tokens,
    threads: usize,
    roles: Vec<(Role, RoleTotals)>,
}

#[derive(Deserialize)]
struct RoleTotals {
    threads: usize,
    tokens: Tokens,
}

fn valid(tokens: &Tokens) -> bool {
    tokens.input >= 0
        && (0..=tokens.input).contains(&tokens.cached_input)
        && tokens.output >= 0
        && tokens.reasoning >= 0
        && tokens.total >= 0
}

impl SavedUsage {
    pub(super) fn read(result: &Value) -> Option<Self> {
        let overall = Tokens::deserialize(result.get("overall")?).ok()?;
        let threads = usize::try_from(result.get("threads")?.as_u64()?).ok()?;
        let rows = result.get("byRole")?.as_array()?;
        if !valid(&overall) || rows.len() > ALL_ROLES.len() {
            return None;
        }
        let mut roles = Vec::with_capacity(rows.len());
        let mut remaining_threads = threads;
        let mut remaining_tokens = overall.total;
        for row in rows {
            let role: Role = row.get("key")?.as_str()?.parse().ok()?;
            let totals = RoleTotals::deserialize(row).ok()?;
            if !valid(&totals.tokens)
                || totals.threads == 0
                || roles.iter().any(|(seen, _)| *seen == role)
            {
                return None;
            }
            remaining_threads = remaining_threads.checked_sub(totals.threads)?;
            remaining_tokens = remaining_tokens.checked_sub(totals.tokens.total)?;
            roles.push((role, totals));
        }
        (remaining_threads == 0 && remaining_tokens == 0).then_some(Self {
            overall,
            threads,
            roles,
        })
    }

    pub(super) fn view(&self) -> Div {
        let tokens = &self.overall;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x191e28))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .child("Token usage · Saved report"),
            )
            .child(format!(
                "{} recorded {} across {} {}",
                tokens.total,
                if tokens.total == 1 { "token" } else { "tokens" },
                self.threads,
                if self.threads == 1 { "thread" } else { "threads" }
            ))
            .child(div().text_color(rgb(MUTED)).child(format!(
                "Input {} · Cached {} · Output {} · Reasoning {}",
                tokens.input, tokens.cached_input, tokens.output, tokens.reasoning
            )))
            .children(self.roles.iter().map(|(role, totals)| {
                let portion = totals.tokens.total as f32 / tokens.total.max(1) as f32;
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(div().child(role.display_name()))
                    .child(div().text_color(rgb(MUTED)).child(format!(
                        "{} {} · {} {}",
                        totals.tokens.total,
                        if totals.tokens.total == 1 { "token" } else { "tokens" },
                        totals.threads,
                        if totals.threads == 1 { "thread" } else { "threads" }
                    )))
                    .child(
                        div().w_full().h_1().rounded_full().bg(rgb(0x303744)).child(
                            div()
                                .w(relative(portion))
                                .h_full()
                                .rounded_full()
                                .bg(rgb(ACCENT)),
                        ),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_roles_agree_with_the_saved_summary_and_use_local_labels() {
        let tokens =
            json!({"input": 10, "cachedInput": 5, "output": 4, "reasoning": 2, "total": 14});
        let mut result = json!({
            "overall": tokens,
            "threads": 1,
            "byRole": [{
                "key": "unity-systems",
                "label": "/Users/private",
                "threads": 1,
                "tokens": tokens,
            }]
        });
        let saved = SavedUsage::read(&result).unwrap();
        assert_eq!(saved.roles[0].0, Role::UnitySystems);
        assert_eq!(saved.overall.total, 14);
        result["byRole"][0]["tokens"]["total"] = 13.into();
        assert!(SavedUsage::read(&result).is_none());
        result["byRole"][0]["tokens"]["total"] = 14.into();
        result["byRole"][0]["tokens"]["cachedInput"] = 11.into();
        assert!(SavedUsage::read(&result).is_none());
    }
}
