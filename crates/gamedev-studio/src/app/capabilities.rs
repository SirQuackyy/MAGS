//! Settings → Capabilities & Skills (per project, `.gamedev-agent/project.toml`).

use super::StudioApp;
use crate::backend::caps::PlanItem;
use crate::widgets::{button, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, PathPromptOptions, SharedString};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use studio_core::capabilities::{self as caps, Capability, OptionKind, ProjectCapabilities};

/// Cached drawer rows (status checks read the disk; refreshed every few seconds or on change).
#[derive(Default)]
pub struct CapsUi {
    pub cache: Option<(Instant, PathBuf, Vec<Row>)>,
    /// Capability awaiting "Enable & install" confirmation, with its plan.
    pub confirm: Option<(&'static str, Vec<PlanItem>)>,
}

pub struct Row {
    pub cap: &'static Capability,
    pub enabled: bool,
    pub consented: bool,
    pub plan: Vec<PlanItem>,
    pub settings: caps::CapabilitySettings,
}

impl StudioApp {
    fn caps_rows(&mut self, root: &PathBuf) -> &Vec<Row> {
        let stale = match &self.caps_ui.cache {
            Some((t, r, _)) => r != root || t.elapsed() > Duration::from_secs(3),
            None => true,
        };
        if stale {
            let pc = ProjectCapabilities::load(root).unwrap_or_default();
            let rows = self
                .backend
                .capability_status(root)
                .into_iter()
                .map(|(cap, enabled, consented, plan)| Row { cap, enabled, consented, plan, settings: pc.settings(cap.id) })
                .collect();
            self.caps_ui.cache = Some((Instant::now(), root.clone(), rows));
        }
        &self.caps_ui.cache.as_ref().unwrap().2
    }

    fn invalidate_caps(&mut self) {
        self.caps_ui.cache = None;
    }

    pub(super) fn capabilities_section(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(root) = self.backend.studio().map(|s| s.paths.root.clone()) else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to choose its capabilities.").into_any_element();
        };
        let confirm = self.caps_ui.confirm.clone();
        let rows: Vec<(&'static Capability, bool, bool, Vec<PlanItem>, caps::CapabilitySettings)> =
            self.caps_rows(&root).iter().map(|r| (r.cap, r.enabled, r.consented, r.plan.clone(), r.settings.clone())).collect();
        let mut list = div().flex().flex_col().gap_2();
        for (cap, enabled, consented, plan, set) in rows {
            let id = cap.id;
            let r = root.clone();
            let mut head = div().flex().items_center().gap_1().child(
                button(SharedString::from(format!("cap-{id}")), format!("{}{}", if enabled { "● " } else { "○ " }, cap.title), if enabled { ACCENT } else { MUTED }).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if enabled {
                            this.backend.set_capability(r.clone(), id, false, false);
                        } else if this.backend.config().capability_consent.contains(id) {
                            this.backend.set_capability(r.clone(), id, true, false);
                        } else {
                            this.caps_ui.confirm = Some((id, this.backend.capability_plan(&r, id)));
                        }
                        this.invalidate_caps();
                        cx.notify();
                    },
                )),
            );
            head = head.child(div().text_xs().text_color(rgb(MUTED)).child(cap.category));
            if cap.experimental {
                head = head.child(div().text_xs().text_color(rgb(WARN)).child("experimental"));
            }
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .border_1()
                .border_color(rgb(BORDER))
                .rounded_sm()
                .child(head)
                .child(div().text_xs().text_color(rgb(TEXT)).child(cap.summary));
            if enabled {
                // options
                for o in cap.options {
                    let mut line = div().flex().items_center().gap_1().child(div().w(gpui::px(170.)).text_xs().text_color(rgb(MUTED)).child(o.label));
                    match o.kind {
                        OptionKind::Choice(choices) => {
                            let cur = set.str_opt(o.key).unwrap_or_default().to_owned();
                            for &ch in choices {
                                let (r, key) = (root.clone(), o.key);
                                line = line.child(button(SharedString::from(format!("opt-{id}-{key}-{ch}")), ch, if cur == ch { ACCENT } else { MUTED }).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.backend.set_capability_option(r.clone(), id, key, toml::Value::String(ch.into()));
                                        this.invalidate_caps();
                                        cx.notify();
                                    },
                                )));
                            }
                        }
                        OptionKind::Int { min, max } => {
                            let cur = set.int_opt(o.key).unwrap_or(min);
                            for (lbl, delta) in [("−", -1i64), ("+", 1)] {
                                let (r, key) = (root.clone(), o.key);
                                let next = (cur + delta).clamp(min, max);
                                line = line.child(button(SharedString::from(format!("opt-{id}-{key}-{lbl}")), lbl, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.set_capability_option(r.clone(), id, key, toml::Value::Integer(next));
                                    this.invalidate_caps();
                                    cx.notify();
                                })));
                            }
                            line = line.child(div().text_xs().text_color(rgb(TEXT)).child(cur.to_string()));
                        }
                        OptionKind::Bool => {
                            let cur = set.bool_opt(o.key).unwrap_or(false);
                            let (r, key) = (root.clone(), o.key);
                            line = line.child(button(SharedString::from(format!("opt-{id}-{key}")), if cur { "● on" } else { "○ off" }, ACCENT).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.backend.set_capability_option(r.clone(), id, key, toml::Value::Boolean(!cur));
                                    this.invalidate_caps();
                                    cx.notify();
                                },
                            )));
                        }
                        OptionKind::Path => {
                            let cfg = self.backend.config();
                            let cur = crate::backend::caps::machine_path(&cfg, id, o.key, &set)
                                .map(|p| format!("{}  (this machine, all projects)", p.display()))
                                .unwrap_or_else(|| "(not set — built/installed automatically where possible)".to_owned());
                            let (r, key) = (root.clone(), o.key);
                            line = line.child(div().flex_1().font_family(MONO).text_xs().text_color(rgb(TEXT)).truncate().child(cur)).child(
                                button(SharedString::from(format!("opt-{id}-{key}-browse")), "Browse…", ACCENT).on_click(cx.listener(move |_this, _, _, cx| {
                                    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select the .exe".into()) });
                                    let r = r.clone();
                                    cx.spawn(async move |this, cx| {
                                        if let Ok(Ok(Some(paths))) = rx.await {
                                            if let Some(p) = paths.into_iter().next() {
                                                let _ = this.update(cx, |app, cx| {
                                                    app.backend.set_machine_path(r.clone(), id, key, p.clone());
                                                    app.invalidate_caps();
                                                    cx.notify();
                                                });
                                            }
                                        }
                                    })
                                    .detach();
                                })),
                            );
                        }
                    }
                    card = card.child(line);
                }
                // status
                for it in &plan {
                    card = card.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(if it.done { OK } else { MUTED })).child(if it.done { "✓" } else { "·" }))
                            .child(div().w(gpui::px(110.)).flex_none().text_xs().text_color(rgb(MUTED)).child(it.kind))
                            .child(div().w(gpui::px(220.)).flex_none().text_xs().text_color(rgb(TEXT)).truncate().child(it.label.clone()))
                            .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(it.detail.clone())),
                    );
                }
                let missing = plan.iter().any(|i| !i.done);
                let r = root.clone();
                if !consented && missing {
                    card = card.child(primary(SharedString::from(format!("cap-consent-{id}")), "Enable & install on this machine…", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.caps_ui.confirm = Some((id, this.backend.capability_plan(&r, id)));
                        cx.notify();
                    })));
                } else if missing {
                    card = card.child(button(SharedString::from(format!("cap-sync-{id}")), "Install / sync missing", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.backend.sync_capabilities(r.clone());
                        this.invalidate_caps();
                        cx.notify();
                    })));
                }
            }
            if let Some((cid, items)) = confirm.as_ref().filter(|(c, _)| *c == id) {
                let mut panel = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().text_xs().text_color(rgb(TEXT)).child("Enabling this will, on this machine and in this project:"));
                for it in items {
                    panel = panel.child(div().text_xs().text_color(rgb(TEXT)).child(format!("• {} — {}: {}", it.kind, it.label, it.detail)));
                }
                panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Tools and skills are installed once on this machine and reused by every project (other projects only switch them on). Downloads are pinned (SHA-256 / exact commit + content hash) and refused on mismatch; Unity packages are the only per-project part.",
                ));
                let (r1, r2) = (root.clone(), root.clone());
                let cid = *cid;
                panel = panel.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary(SharedString::from(format!("cap-yes-{cid}")), "Enable & install", OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.backend.set_capability(r1.clone(), cid, true, true);
                            this.caps_ui.confirm = None;
                            this.invalidate_caps();
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("cap-noinstall-{cid}")), "Enable without installing", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.backend.set_capability(r2.clone(), cid, true, false);
                            this.caps_ui.confirm = None;
                            this.invalidate_caps();
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("cap-cancel-{cid}")), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.caps_ui.confirm = None;
                            cx.notify();
                        }))),
                );
                card = card.child(panel);
            }
            list = list.child(card);
        }
        let r = root.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("CAPABILITIES & SKILLS (this project — .gamedev-agent/project.toml)"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Each capability adds Unity packages, tools and agent skills (.agents/skills/), and a routing rule in GLOBAL_RULES.md so agents use them automatically.",
            ))
            .child(button("cap-sync-all", "Sync now", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.backend.sync_capabilities(r.clone());
                this.invalidate_caps();
                cx.notify();
            })))
            .child(list)
            .into_any_element()
    }
}
