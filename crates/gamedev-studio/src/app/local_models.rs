//! Settings → Local models: point the studio at Ollama / LM Studio / any OpenAI-compatible
//! server on this machine, test it, check which models can drive agent tools, and pick which
//! kinds of work run locally. Core: `studio_core::local_models`.

use super::StudioApp;
use crate::widgets::{button, chip, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::StudioConfig;
use studio_core::events::Level;
use studio_core::local_models::{self as lm, LocalKind, LocalModel, LocalModelsConfig, ProbeResult, ToolCheck, LOCAL};
use studio_core::models::{ModelChoice, Route};

#[derive(Default)]
pub struct LocalModelsUi {
    base_url: Option<Entity<TextInput>>,
    default_model: Option<Entity<TextInput>>,
    probing: bool,
    probe: Option<Result<ProbeResult, String>>,
    /// Model whose tool-calling check is running.
    checking: Option<String>,
    totals: Option<lm::LocalTotals>,
    totals_ms: i64,
}

/// Roles that are risky on small local models (they write gameplay code / author assets).
fn heavy_route(key: &str) -> bool {
    matches!(key, "unity-systems" | "quick-edit" | "3d-modeling" | "animation-rigging")
}

fn suggested(key: &str) -> Option<&'static str> {
    lm::SUGGESTED_ROUTES.iter().find(|(k, _)| *k == key).map(|(_, why)| *why)
}

impl StudioApp {
    fn local_inputs(&mut self, cx: &mut Context<Self>) {
        if self.local_ui.base_url.is_some() {
            return;
        }
        let d = self.settings.draft.local_models.clone();
        let url = cx.new(|cx| {
            let mut t = TextInput::new(cx, "Server URL (empty = the default for the kind above, on 127.0.0.1)", false);
            t.text = d.base_url.clone();
            t
        });
        let model = cx.new(|cx| {
            let mut t = TextInput::new(cx, "Default local model (e.g. gpt-oss:20b) — or click “Use” next to a model", false);
            t.text = d.default_model.clone().unwrap_or_default();
            t
        });
        self.local_ui.base_url = Some(url);
        self.local_ui.default_model = Some(model);
    }

    /// Copy the section's text inputs into a config (called by Save settings and before tests).
    pub(super) fn local_models_commit(&self, c: &mut StudioConfig, cx: &Context<Self>) {
        if let Some(u) = &self.local_ui.base_url {
            c.local_models.base_url = u.read(cx).text.trim().to_owned();
        }
        if let Some(m) = &self.local_ui.default_model {
            let t = m.read(cx).text.trim().to_owned();
            c.local_models.default_model = if t.is_empty() { None } else { Some(t) };
        }
    }

    fn local_draft(&self, cx: &Context<Self>) -> LocalModelsConfig {
        let mut c = self.settings.draft.clone();
        self.local_models_commit(&mut c, cx);
        c.local_models
    }

    fn local_probe(&mut self, cx: &mut Context<Self>) {
        let cfg = self.local_draft(cx);
        self.local_ui.probing = true;
        let h = self.backend.rt.spawn(async move { tokio::task::spawn_blocking(move || lm::probe(&cfg).map_err(|e| format!("{e:#}"))).await.unwrap_or_else(|e| Err(e.to_string())) });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |app, cx| {
                app.local_ui.probing = false;
                app.local_ui.probe = Some(r);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn local_tool_check(&mut self, model: String, cx: &mut Context<Self>) {
        let cfg = self.local_draft(cx);
        self.local_ui.checking = Some(model.clone());
        let m2 = model.clone();
        let h = self.backend.rt.spawn(async move {
            tokio::task::spawn_blocking(move || lm::tool_check(&cfg, &m2).map_err(|e| format!("{e:#}"))).await.unwrap_or_else(|e| Err(e.to_string()))
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |app, cx| {
                app.local_ui.checking = None;
                let check = r.unwrap_or_else(|e| ToolCheck { ok: false, responses_api: false, checked_ms: studio_core::db::now_ms(), detail: e });
                app.backend.log(if check.ok { Level::Info } else { Level::Warn }, "local-models", format!("{model}: {}", check.detail));
                app.settings.draft.local_models.checks.insert(model.clone(), check.clone());
                // the check result is a cache: keep it even without "Save settings"
                let mut saved = app.backend.config();
                saved.local_models.checks.insert(model.clone(), check);
                app.backend.save_config(saved);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_route_provider(&mut self, key: &str, local: bool) {
        let routes = &mut self.settings.draft.codex.routes;
        let cur = routes.get(key).cloned().unwrap_or_default();
        let next = if local {
            ModelChoice { provider: Some(LOCAL.into()), model: None, effort: cur.effort.clone() }
        } else {
            ModelChoice { provider: None, model: if cur.is_local() { None } else { cur.model.clone() }, effort: cur.effort.clone() }
        };
        if next.is_empty() {
            routes.remove(key);
        } else {
            routes.insert(key.to_owned(), next);
        }
    }

    fn cycle_route_model(&mut self, key: &str, models: &[String]) {
        let routes = &mut self.settings.draft.codex.routes;
        let Some(c) = routes.get_mut(key) else { return };
        let idx = c.model.as_ref().and_then(|m| models.iter().position(|x| x == m));
        c.model = match idx {
            None => models.first().cloned(),
            Some(i) if i + 1 < models.len() => Some(models[i + 1].clone()),
            Some(_) => None, // back to "default local model"
        };
    }

    pub(super) fn local_models_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.local_inputs(cx);
        let d = self.settings.draft.local_models.clone();
        let muted = |t: String| div().text_xs().text_color(rgb(MUTED)).child(t);
        let now = studio_core::db::now_ms();
        if now - self.local_ui.totals_ms > 5_000 {
            self.local_ui.totals_ms = now;
            self.local_ui.totals = self.backend.studio().and_then(|s| lm::totals(&s.db, Some(now - 7 * 86_400_000)).ok());
        }

        let mut col = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("LOCAL MODELS (Ollama · LM Studio · OpenAI-compatible)"))
            .child(muted(
                "Run cheap work — docs, translations, commit messages, devlog drafts, lint fixes — on a model on this computer. \
                 Gameplay code stays on the cloud model. Local tokens never count toward your budgets."
                    .into(),
            ))
            .child(
                button("lm-on", format!("{}Use a local model server", if d.enabled { "● " } else { "○ " }), if d.enabled { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.settings.draft.local_models.enabled = !this.settings.draft.local_models.enabled;
                    cx.notify();
                })),
            );
        if !d.enabled {
            return col.child(muted("Off: every agent uses the cloud model.".into()));
        }

        // server kind + URL + test
        let mut kinds = div().flex().items_center().gap_1().child(muted("Server:".into()));
        for k in LocalKind::ALL {
            let on = d.kind == k;
            kinds = kinds.child(button(SharedString::from(format!("lm-k-{}", k.label())), k.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.local_models.kind = k;
                cx.notify();
            })));
        }
        col = col.child(kinds).child(muted(format!(
            "{} default: {} — {}",
            d.kind.label(),
            d.kind.default_base_url(),
            match d.kind {
                LocalKind::Ollama => "install from ollama.com, then `ollama pull gpt-oss:20b` (needs Ollama 0.13.4+). Keep Ollama's default 127.0.0.1 binding.",
                LocalKind::LmStudio => "start the server in LM Studio (Developer tab) or `lms server start`.",
                LocalKind::Custom => "any server with /v1/models and the Responses API (/v1/responses).",
            }
        )));
        let url_check = lm::check_base_url(&self.local_draft(cx).effective_base_url(), d.allow_remote_host);
        let mut url_row = div().flex().items_center().gap_1().child(div().flex_1().children(self.local_ui.base_url.clone()));
        url_row = url_row.child(
            button("lm-test", if self.local_ui.probing { "Testing…" } else { "Test connection" }, if self.local_ui.probing { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                if !this.local_ui.probing {
                    this.local_probe(cx);
                }
            })),
        );
        col = col.child(url_row);
        match &url_check {
            Err(e) => col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("{e:#}"))),
            Ok(u) => {
                if let Some(w) = &u.warning {
                    col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
                }
            }
        }
        col = col.child(
            button(
                "lm-remote",
                format!("{}Allow a model server on another machine (advanced)", if d.allow_remote_host { "● " } else { "○ " }),
                if d.allow_remote_host { WARN } else { MUTED },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.draft.local_models.allow_remote_host = !this.settings.draft.local_models.allow_remote_host;
                cx.notify();
            })),
        );

        // probe result + models
        let models: Vec<LocalModel> = match &self.local_ui.probe {
            None => {
                col = col.child(muted("Click “Test connection” to list the server's models.".into()));
                vec![]
            }
            Some(Err(e)) => {
                col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("✗ {e}")));
                vec![]
            }
            Some(Ok(p)) => {
                let too_old = d.kind == LocalKind::Ollama && p.version.as_deref().is_some_and(lm::ollama_too_old);
                col = col.child(div().text_xs().text_color(rgb(if too_old { ERR } else { OK })).child(format!(
                    "✓ {} — {} model(s){}{}",
                    p.url,
                    p.models.len(),
                    p.version.as_ref().map(|v| format!(" · Ollama {v}")).unwrap_or_default(),
                    if too_old { " — too old for Codex (needs 0.13.4+), please update" } else { "" }
                )));
                p.models.clone()
            }
        };
        let default_model = self.local_draft(cx).default_model;
        for m in models.iter().take(30) {
            let name = m.name.clone();
            let is_default = default_model.as_deref() == Some(name.as_str());
            let check = d.checks.get(&name).cloned();
            let mut row = div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(gpui::px(8.)).h(gpui::px(8.)).rounded_full().bg(rgb(match &check {
                    Some(c) if c.ok => OK,
                    Some(_) => ERR,
                    None => BORDER,
                })))
                .child(div().text_sm().text_color(rgb(TEXT)).child(m.label()));
            if is_default {
                row = row.child(chip("default", ACCENT));
            } else {
                let n2 = name.clone();
                row = row.child(button(SharedString::from(format!("lm-use-{name}")), "Use as default", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(e) = &this.local_ui.default_model {
                        e.update(cx, |t, _| t.text = n2.clone());
                    }
                    this.settings.draft.local_models.default_model = Some(n2.clone());
                    cx.notify();
                })));
            }
            let busy = self.local_ui.checking.as_deref() == Some(name.as_str());
            let n3 = name.clone();
            row = row.child(
                button(SharedString::from(format!("lm-chk-{name}")), if busy { "Checking… (loading the model can take a minute)" } else { "Check tool calling" }, if busy { MUTED } else { ACCENT }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.local_ui.checking.is_none() {
                            this.local_tool_check(n3.clone(), cx);
                        }
                    }),
                ),
            );
            col = col.child(row);
            if let Some(c) = check {
                col = col.child(div().pl_4().text_xs().text_color(rgb(if c.ok { OK } else { WARN })).child(format!("{} {}", if c.ok { "✓" } else { "✗" }, c.detail)));
            }
        }
        col = col.child(div().flex().items_center().gap_1().child(div().flex_1().children(self.local_ui.default_model.clone())));
        col = col.child(muted(
            "Small models often can't drive agent tools (files, Unity, tests): check tool calling before routing work to a model.".into(),
        ));

        // routes
        col = col.child(section("WHAT RUNS LOCALLY"));
        let names: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
        for route in Route::all() {
            let key = route.key();
            let cur = self.settings.draft.codex.routes.get(&key).cloned().unwrap_or_default();
            let local = cur.is_local();
            let k1 = key.clone();
            let mut row = div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(gpui::px(150.)).text_sm().text_color(rgb(if local { ACCENT } else { TEXT })).child(route.label()))
                .child(button(SharedString::from(format!("lm-r-{key}")), if local { "● Local" } else { "○ Cloud" }, if local { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.set_route_provider(&k1, !local);
                    cx.notify();
                })));
            if local {
                let label = cur.model.clone().map(|m| format!("model: {m} ▸")).unwrap_or_else(|| format!("model: default ({}) ▸", default_model.clone().unwrap_or_else(|| "not set".into())));
                let (k2, n2) = (key.clone(), names.clone());
                row = row.child(button(SharedString::from(format!("lm-rm-{key}")), label, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    this.cycle_route_model(&k2, &n2);
                    cx.notify();
                })));
                if heavy_route(&key) {
                    row = row.child(chip("writes gameplay code — a cloud model is safer", WARN));
                }
            } else if let Some(why) = suggested(&key) {
                row = row.child(muted(format!("good fit: {why}")));
            }
            col = col.child(row);
        }
        if let Some(t) = &self.local_ui.totals {
            col = col.child(muted(format!(
                "Local tokens (last 7 days, this project): {} in {} thread(s){}",
                crate::widgets::fmt_tokens(t.total),
                t.threads,
                if t.by_model.is_empty() { String::new() } else { format!(" — {}", t.by_model.iter().map(|(m, n)| format!("{m} {}", crate::widgets::fmt_tokens(*n))).collect::<Vec<_>>().join(", ")) }
            )));
        }
        col.child(muted("Changes apply to new agent threads after “Save settings”. Doctor checks the server too.".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_and_suggested_routes() {
        assert!(heavy_route("unity-systems") && heavy_route("quick-edit") && !heavy_route("qa-telemetry"));
        assert!(suggested("ideation-chat").is_some() && suggested("unity-systems").is_none());
        for (k, _) in lm::SUGGESTED_ROUTES {
            assert!(Route::from_key(k).is_some(), "{k} is a real route");
            assert!(!heavy_route(k));
        }
    }
}
