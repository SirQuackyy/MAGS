//! Licenses tab: third-party license inventory (packages, NuGet, asset-library downloads,
//! generated assets, fonts, third-party folders), issues with fix hints, declarations for items
//! the audit can't identify, and "Write files" → Docs/LICENSES.md, Docs/CREDITS.md and the
//! credits JSON the `credits` starter kit shows in game.

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::sync::Arc;
use studio_core::events::Level;
use studio_core::licenses::{self, Audit, Declared, ItemKind, License, LicenseSettings, Severity};

pub(super) struct LicensesUi {
    audit: Option<Arc<Audit>>,
    running: bool,
    error: Option<String>,
    kind: Option<ItemKind>,
    problems_only: bool,
    show_tools: bool,
    // declare form
    d_name: Entity<TextInput>,
    d_path: Entity<TextInput>,
    d_license: Entity<TextInput>,
    d_url: Entity<TextInput>,
    d_author: Entity<TextInput>,
}

impl LicensesUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let input = |cx: &mut Context<StudioApp>, p: &str| cx.new(|cx| TextInput::new(cx, p, false));
        Self {
            audit: None,
            running: false,
            error: None,
            kind: None,
            problems_only: false,
            show_tools: false,
            d_name: input(cx, "Item name (e.g. Polygon Fantasy Pack)"),
            d_path: input(cx, "Path it covers (e.g. Assets/PolygonFantasy) — optional"),
            d_license: input(cx, "License: MIT, CC-BY-4.0, CC0, OFL-1.1, Asset Store EULA…"),
            d_url: input(cx, "Link (store page / license) — optional"),
            d_author: input(cx, "Author — optional"),
        }
    }
}

pub(super) fn severity_color(s: Severity) -> u32 {
    match s {
        Severity::Error => ERR,
        Severity::Warn => WARN,
        Severity::Info => MUTED,
    }
}

fn license_color(l: License) -> u32 {
    match l {
        License::Unknown => WARN,
        License::Gpl | License::Agpl | License::Lgpl | License::CcByNc => ERR,
        License::Cc0 | License::Unlicense | License::UnityCompanion | License::AssetStoreEula => OK,
        _ => ACCENT,
    }
}

impl StudioApp {
    fn licenses_run(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.licenses.running {
            return;
        }
        self.licenses.running = true;
        self.licenses.error = None;
        cx.spawn(async move |this, cx| {
            let a = cx.background_executor().spawn(async move { s.license_audit() }).await;
            let _ = this.update(cx, |app, cx| {
                app.licenses.running = false;
                app.backend.log(Level::Info, "licenses", a.summary());
                app.licenses.audit = Some(Arc::new(a));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn licenses_settings_change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut LicenseSettings)) {
        let Some(s) = self.backend.studio() else { return };
        let mut st = s.license_settings();
        f(&mut st);
        match s.license_save(&st) {
            Ok(()) => self.licenses_run(cx),
            Err(e) => self.licenses.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn licenses_declare(&mut self, cx: &mut Context<Self>) {
        let read = |e: &Entity<TextInput>, cx: &Context<Self>| e.read(cx).text.trim().to_owned();
        let d = Declared { name: read(&self.licenses.d_name, cx), path: read(&self.licenses.d_path, cx), license: read(&self.licenses.d_license, cx), url: read(&self.licenses.d_url, cx), author: read(&self.licenses.d_author, cx), notes: String::new() };
        if d.name.is_empty() || License::parse_id(&d.license).is_none() {
            self.licenses.error = Some("Declare needs a name and a recognised license (MIT, Apache-2.0, BSD-3-Clause, CC0, CC-BY-4.0, CC-BY-SA, CC-BY-NC, OFL-1.1, Unity Companion License, Asset Store EULA…)".into());
            cx.notify();
            return;
        }
        for e in [&self.licenses.d_name, &self.licenses.d_path, &self.licenses.d_license, &self.licenses.d_url, &self.licenses.d_author] {
            e.update(cx, |t, _| t.text.clear());
        }
        self.licenses_settings_change(cx, move |st| {
            st.declared.retain(|x| x.name != d.name);
            st.declared.push(d);
        });
    }

    fn licenses_write(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(a)) = (self.backend.studio(), self.licenses.audit.clone()) else { return };
        match s.license_write_outputs(&a) {
            Ok(files) => self.backend.log(Level::Info, "licenses", format!("wrote {} — commit them with your next save point", files.join(", "))),
            Err(e) => self.licenses.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn licenses_install_kit(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        match studio_core::unity_requests::install_starter_kit(&s.paths.root, "credits") {
            Ok(r) => self.backend.log(
                Level::Info,
                "licenses",
                format!("credits screen kit: {} file(s) written, {} unchanged — add a CreditsScreen component to your menu scene and open it from a button", r.written.len(), r.unchanged.len()),
            ),
            Err(e) => self.backend.log(Level::Error, "licenses", format!("{e:#}")),
        }
    }

    pub(super) fn licenses_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first (Setup tab).").into_any_element();
        };
        if self.licenses.audit.is_none() && !self.licenses.running && self.licenses.error.is_none() {
            self.licenses_run(cx);
        }
        let settings = studio.license_settings();
        let ui = &self.licenses;
        let mut col = div().flex().flex_col().gap_2();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Everything third-party in your game and the license it ships under — Unity / git / NuGet packages, asset-library downloads, AI-generated assets, fonts and imported asset packs. Fix the red and yellow items before you ship; \"Write files\" produces Docs/LICENSES.md, Docs/CREDITS.md and the in-game credits list. Not legal advice — check anything important with the license text.",
        ));
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(primary("lic-run", if ui.running { "Scanning…" } else { "Scan again" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.licenses_run(cx))))
                .child(button("lic-com", if settings.commercial { "☑ Commercial game (sold / ads / IAP)" } else { "☐ Commercial game (sold / ads / IAP)" }, if settings.commercial { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.licenses_settings_change(cx, |s| s.commercial = !s.commercial);
                })))
                .child(button("lic-cc0", if settings.credit_cc0 { "☑ Credit CC0 assets too" } else { "☐ Credit CC0 assets too" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.licenses_settings_change(cx, |s| s.credit_cc0 = !s.credit_cc0);
                }))),
        );
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("⚠ {e}")));
        }
        let Some(a) = ui.audit.clone() else {
            return col.into_any_element();
        };
        let (e, w, n) = a.counts();
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(chip(format!("{e} error(s)"), if e > 0 { ERR } else { MUTED }))
                .child(chip(format!("{w} warning(s)"), if w > 0 { WARN } else { MUTED }))
                .child(chip(format!("{n} note(s)"), MUTED))
                .child(chip(format!("{} items", a.items.len()), MUTED))
                .children(licenses::license_counts(&a).into_iter().map(|(l, c)| chip(format!("{} ×{c}", l.id()), license_color(l)))),
        );

        // ---------------------------------------------------------------- issues
        let problems: Vec<&licenses::Issue> = a.issues.iter().filter(|i| i.severity != Severity::Info).collect();
        col = col.child(desk.heading("Issues", format!("NEEDS ATTENTION ({})", problems.len())));
        if problems.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(OK)).child("Nothing blocks shipping. Attribution notes below are covered by the generated credits."));
        }
        for i in problems.iter().take(80) {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(div().flex().gap_1().items_center().child(chip(i.severity.label(), severity_color(i.severity))).child(chip(i.kind.label(), MUTED)).child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(i.message.clone())))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Fix: {}", i.fix))),
            );
        }

        // ---------------------------------------------------------------- inventory
        let mut filters = div().flex().flex_wrap().gap_1();
        for (idx, k) in std::iter::once(None).chain(ItemKind::ALL.into_iter().map(Some)).enumerate() {
            if k == Some(ItemKind::StudioTool) && !ui.show_tools {
                continue;
            }
            let count = a.items.iter().filter(|i| k.is_none_or(|k| i.kind == k)).count();
            if k.is_some() && count == 0 {
                continue;
            }
            let on = ui.kind == k;
            filters = filters.child(button(SharedString::from(format!("lic-k{idx}")), format!("{} ({count})", k.map(|k| k.label()).unwrap_or("All")), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.licenses.kind = k;
                cx.notify();
            })));
        }
        filters = filters
            .child(button("lic-prob", if ui.problems_only { "☑ Problems only" } else { "☐ Problems only" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.licenses.problems_only = !this.licenses.problems_only;
                cx.notify();
            })))
            .child(button("lic-tools", if ui.show_tools { "☑ Studio tools" } else { "☐ Studio tools" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.licenses.show_tools = !this.licenses.show_tools;
                cx.notify();
            })));
        let flagged = |name: &str| a.issues.iter().any(|i| i.item == name && i.severity != Severity::Info);
        let rows: Vec<&licenses::Item> = a
            .items
            .iter()
            .filter(|i| ui.kind.is_none_or(|k| i.kind == k))
            .filter(|i| ui.show_tools || i.kind != ItemKind::StudioTool || ui.kind == Some(ItemKind::StudioTool))
            .filter(|i| !ui.problems_only || flagged(&i.name))
            .collect();
        col = col.child(desk.heading("Inventory", format!("INVENTORY ({})", rows.len()))).child(filters);
        for (idx, i) in rows.iter().take(300).enumerate() {
            let lic = if i.assumed { format!("{} (assumed)", i.license.id()) } else { i.license.id().to_owned() };
            let path = i.path.clone().map(|p| studio.paths.root.join(p));
            let url = i.url.clone().filter(|u| u.starts_with("https://") || u.starts_with("http://"));
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(lic, license_color(i.license)))
                            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(if i.version.is_empty() { i.name.clone() } else { format!("{}  {}", i.name, i.version) }))
                            .when(!i.shipped, |d| d.child(chip("not shipped", MUTED)))
                            .child(chip(i.kind.label(), MUTED))
                            .when_some(url, |d, u| d.child(button(SharedString::from(format!("lic-url{idx}")), "Link", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&u)))))
                            .when_some(path.filter(|p| p.exists()), |d, p| d.child(button(SharedString::from(format!("lic-open{idx}")), "Open", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p))))),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(i.license.obligation()))
                    .when(!i.notes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(i.notes.join(" · ")))),
            );
        }

        // ---------------------------------------------------------------- declare
        col = col
            .child(desk.heading("Declare", "Declare"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("For Asset Store packs, commissioned art or anything the scan can't identify. Saved in .gamedev-agent/project.toml [licenses]."))
            .child(div().flex().gap_1().child(div().flex_1().child(ui.d_name.clone())).child(div().flex_1().child(ui.d_path.clone())))
            .child(div().flex().gap_1().child(div().w(px(280.)).child(ui.d_license.clone())).child(div().flex_1().child(ui.d_url.clone())).child(div().w(px(220.)).child(ui.d_author.clone())))
            .child(div().flex().gap_1().child(button("lic-declare", "Add declaration", ACCENT).on_click(cx.listener(|this, _, _, cx| this.licenses_declare(cx)))));
        for (idx, d) in settings.declared.iter().enumerate() {
            let name = d.name.clone();
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(chip(d.license.clone(), ACCENT))
                    .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(if d.path.is_empty() { d.name.clone() } else { format!("{} — {}", d.name, d.path) }))
                    .child(button(SharedString::from(format!("lic-undeclare{idx}")), "Remove", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        let n = name.clone();
                        this.licenses_settings_change(cx, move |s| s.declared.retain(|x| x.name != n));
                    }))),
            );
        }

        // ---------------------------------------------------------------- outputs
        col = col
            .child(desk.heading("Credits", "Credits"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Write files: {}, {} (hand-written text outside the generated block is kept) and {} for the in-game credits screen.",
                licenses::LICENSES_MD,
                licenses::CREDITS_MD,
                licenses::CREDITS_JSON
            )))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(primary("lic-write", "Write files", OK).on_click(cx.listener(|this, _, _, cx| this.licenses_write(cx))))
                    .child(button("lic-kit", "Install credits screen (starter kit)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.licenses_install_kit();
                        cx.notify();
                    }))),
            );
        col.into_any_element()
    }
}
