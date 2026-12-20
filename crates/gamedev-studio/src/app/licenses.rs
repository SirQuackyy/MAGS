//! Licenses tab: third-party license inventory (packages, NuGet, asset-library downloads,
//! generated assets, fonts, third-party folders), issues with fix hints, declarations for items
//! the audit can't identify, and "Write files" → Docs/LICENSES.md, Docs/CREDITS.md and the
//! credits JSON the `credits` starter kit shows in game.

use super::{StudioApp, Tab, editor::{OutputScope, PreviewScope}};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{App, ClickEvent, Context, Div, Entity, SharedString, Window, div, prelude::*, px, rgb};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::licenses::{self, Audit, CreditReview, Declared, ItemKind, License, LicenseSettings, Severity};

pub(super) struct LicensesUi {
    owner: Option<Weak<Studio>>,
    project_generation: u64,
    audit: Option<Arc<Audit>>,
    review: Option<Arc<CreditReview>>,
    credit_file: usize,
    credit_page: usize,
    show_current: bool,
    writing: bool,
    receipt: Option<String>,
    credit_error: Option<String>,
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
            owner: None,
            project_generation: 0,
            audit: None,
            review: None,
            credit_file: 0,
            credit_page: 0,
            show_current: false,
            writing: false,
            receipt: None,
            credit_error: None,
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
        if self.licenses.running || self.licenses.writing {
            return;
        }
        self.licenses.running = true;
        self.licenses.error = None;
        self.licenses.review = None;
        self.licenses.receipt = None;
        self.licenses.credit_error = None;
        let owner = Arc::downgrade(&s);
        let generation = self.licenses.project_generation;
        cx.spawn(async move |this, cx| {
            let (audit, review) = cx.background_executor().spawn(async move {
                let settings = s.license_settings();
                let audit = licenses::audit(&s.paths.root, &settings);
                let review = s.license_review(&audit, &settings).map_err(|e| format!("{e:#}"));
                (audit, review)
            }).await;
            let _ = this.update(cx, |app, cx| {
                if app.backend.project_generation() != generation
                    || !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                {
                    return;
                }
                app.licenses.running = false;
                app.backend.log(Level::Info, "licenses", audit.summary());
                app.licenses.audit = Some(Arc::new(audit));
                match review {
                    Ok(review) => app.licenses.review = Some(Arc::new(review)),
                    Err(error) => app.licenses.credit_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn licenses_settings_change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut LicenseSettings)) {
        let Some(s) = self.backend.studio() else { return };
        if self.licenses.running || self.licenses.writing
            || self.licenses.project_generation != self.backend.project_generation()
            || !self.licenses.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&s)))
        {
            return;
        }
        let mut st = s.license_settings();
        f(&mut st);
        match s.license_save(&st) {
            Ok(()) => self.licenses_run(cx),
            Err(e) => self.licenses.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn licenses_declare(&mut self, cx: &mut Context<Self>) {
        if self.licenses.running || self.licenses.writing {
            return;
        }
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
        let (Some(s), Some(review)) = (self.backend.studio(), self.licenses.review.clone()) else { return };
        let owner = Arc::downgrade(&s);
        if self.licenses.running || self.licenses.writing
            || self.licenses.project_generation != self.backend.project_generation()
            || !self.licenses.owner.as_ref().is_some_and(|selected| selected.ptr_eq(&owner))
        {
            return;
        }
        let generation = self.licenses.project_generation;
        self.licenses.writing = true;
        self.licenses.credit_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                let paths = s.license_apply_review(&review).map_err(|e| format!("{e:#}"))?;
                let settings = s.license_settings();
                let audit = licenses::audit(&s.paths.root, &settings);
                let current = s.license_review(&audit, &settings).map_err(|e| format!("{e:#}"));
                Ok::<_, String>((paths, audit, current))
            }).await;
            let _ = this.update(cx, |app, cx| {
                if app.backend.project_generation() != generation
                    || !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s)))
                {
                    return;
                }
                app.licenses.writing = false;
                match result {
                    Ok((files, audit, current)) => {
                        app.licenses.audit = Some(Arc::new(audit));
                        app.licenses.review = match current {
                            Ok(review) => Some(Arc::new(review)),
                            Err(error) => {
                                app.licenses.credit_error = Some(error);
                                None
                            }
                        };
                        app.licenses.receipt = Some(if files.is_empty() {
                            "Credits already match the reviewed files.".into()
                        } else {
                            format!("Wrote {}. Include them in your next save point.", files.join(", "))
                        });
                    }
                    Err(error) => {
                        app.licenses.review = None;
                        app.licenses.credit_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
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

    fn bind_licenses(&mut self, studio: &Arc<Studio>, cx: &mut Context<Self>) {
        let owner = Arc::downgrade(studio);
        let generation = self.backend.project_generation();
        if self.licenses.project_generation != generation
            || !self.licenses.owner.as_ref().is_some_and(|previous| previous.ptr_eq(&owner))
        {
            self.licenses = LicensesUi::new(cx);
            self.licenses.owner = Some(owner);
            self.licenses.project_generation = generation;
        }
    }

    fn credit_review_click<F>(
        &self,
        dock: Option<&PreviewScope>,
        review: &Arc<CreditReview>,
        cx: &Context<Self>,
        change: F,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<F>
    where
        F: Fn(&mut Self, &mut Context<Self>) + 'static,
    {
        let scope = OutputScope::capture(self);
        let dock = dock.cloned();
        let review = Arc::downgrade(review);
        let app = cx.weak_entity();
        move |_, window, cx| {
            let _ = app.update(cx, |app, cx| {
                let visible = match &dock {
                    Some(scope) => scope.current(app, window, cx),
                    None => app.tab == Tab::Licenses && window.is_window_active(),
                };
                if visible
                    && scope.as_ref().is_some_and(|scope| scope.current(app))
                    && app.licenses.review.as_ref().is_some_and(|active| review.ptr_eq(&Arc::downgrade(active)))
                {
                    change(app, cx);
                    cx.notify();
                }
            });
        }
    }

    pub(in crate::app) fn licenses_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let panel = div().flex().flex_col().gap_2().text_xs();
        let owns = self.licenses.project_generation == self.backend.project_generation()
            && self.backend.studio().is_some_and(|studio| {
                self.licenses.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&studio)))
            });
        if owns && (self.licenses.review.is_some() || self.licenses.running || self.licenses.writing) {
            return panel.child(self.licenses_credit_preview(Some(scope), cx));
        }
        let scope = scope.clone();
        panel.child(div().child(button("lic-dock-scan", "Scan for credits", ACCENT)
            .on_click(cx.listener(move |app, _, window, cx| {
                if scope.current(app, window, cx) {
                    if let Some(studio) = app.backend.studio() {
                        app.bind_licenses(&studio, cx);
                        app.licenses_run(cx);
                    }
                }
            }))))
            .when(owns && self.licenses.credit_error.is_some(), |panel| {
                panel.child(div().text_color(rgb(ERR)).child(self.licenses.credit_error.clone().unwrap_or_default()))
            })
    }

    pub(super) fn licenses_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first (Setup tab).").into_any_element();
        };
        self.bind_licenses(&studio, cx);
        if self.licenses.audit.is_none() && !self.licenses.running && self.licenses.error.is_none() {
            self.licenses_run(cx);
        }
        let settings = studio.license_settings();
        let ui = &self.licenses;
        let mut col = div().flex().flex_col().gap_2();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Everything third-party in your game and the license it ships under — Unity / git / NuGet packages, asset-library downloads, AI-generated assets, fonts and imported asset packs. Fix the red and yellow items before you ship; \"Write previewed files\" produces Docs/LICENSES.md, Docs/CREDITS.md and the in-game credits list. Not legal advice — check anything important with the license text.",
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
            col = col.child(div().text_xs().text_color(rgb(OK)).child("The scan found no errors or warnings. Review the attribution in Credits."));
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
        col = col.child(desk.heading("Credits", "Credits"));
        col = col.child(self.licenses_credit_preview(None, cx));
        col = col.child(button("lic-kit", "Install credits screen (starter kit)", ACCENT).on_click(cx.listener(|app, _, _, cx| {
            app.licenses_install_kit();
            cx.notify();
        })));
        col.into_any_element()
    }

    fn licenses_credit_preview(&self, dock: Option<&PreviewScope>, cx: &Context<Self>) -> Div {
        let ui = &self.licenses;
        let mut col = div().flex().flex_col().gap_2();
        if ui.running {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("Scanning licenses and credits…"));
        }
        if let Some(error) = &ui.credit_error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(error.clone()));
        }
        if let Some(receipt) = &ui.receipt {
            col = col.child(div().text_xs().text_color(rgb(OK)).child(receipt.clone()));
        }
        if let Some(review) = &ui.review {
            let mut tabs = div().flex().flex_wrap().gap_1();
            for (index, file) in review.files().iter().enumerate() {
                let name = file.path.rsplit('/').next().unwrap_or(file.path);
                let status = if file.current.is_none() { "New" } else if file.changed() { "Changed" } else { "Current" };
                tabs = tabs.child(button(
                    SharedString::from(format!("lic-out-{index}")),
                    format!("{name} · {status}"),
                    if ui.credit_file == index { ACCENT } else { MUTED },
                ).on_click(self.credit_review_click(dock, review, cx, move |app, _| {
                    app.licenses.credit_file = index;
                    app.licenses.credit_page = 0;
                })));
            }
            let file = &review.files()[ui.credit_file];
            let text = if ui.show_current {
                file.current.as_deref().unwrap_or("This file does not exist yet.")
            } else {
                &file.proposed
            };
            const PAGE_LINES: usize = 160;
            let page_count = text.lines().count().div_ceil(PAGE_LINES).max(1);
            let page = ui.credit_page.min(page_count - 1);
            let lines = text.lines().skip(page * PAGE_LINES).take(PAGE_LINES).map(|line| {
                div().child(if line.is_empty() { " ".into() } else { line.to_owned() })
            });
            col = col
                .child(tabs)
                .child(div().flex().flex_wrap().gap_1().items_center()
                    .child(button("lic-current", "Current file", if ui.show_current { ACCENT } else { MUTED }).on_click(self.credit_review_click(dock, review, cx, |app, _| {
                        app.licenses.show_current = true;
                        app.licenses.credit_page = 0;
                    })))
                    .child(button("lic-proposed", "Proposed file", if ui.show_current { MUTED } else { ACCENT }).on_click(self.credit_review_click(dock, review, cx, |app, _| {
                        app.licenses.show_current = false;
                        app.licenses.credit_page = 0;
                    }))))
                .child(div().text_xs().text_color(rgb(MUTED)).child(file.path))
                .child(div().id("lic-credit-code").max_h(px(260.)).overflow_y_scroll().p_2().bg(rgb(PANEL2))
                    .text_xs().font_family(MONO).children(lines));
            if page_count > 1 {
                let mut pages = div().flex().gap_1().items_center()
                    .child(chip(format!("Page {} of {page_count}", page + 1), MUTED));
                if page > 0 {
                    pages = pages.child(button("lic-prev-page", "Previous", MUTED)
                        .on_click(self.credit_review_click(dock, review, cx, move |app, _| {
                            app.licenses.credit_page = page - 1;
                        })));
                }
                if page + 1 < page_count {
                    pages = pages.child(button("lic-next-page", "Next", ACCENT)
                        .on_click(self.credit_review_click(dock, review, cx, move |app, _| {
                            app.licenses.credit_page = page + 1;
                        })));
                }
                col = col.child(pages);
            }
            if ui.writing {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Checking the audit and writing credits…"));
            } else if dock.is_none() && review.files().iter().any(licenses::CreditFile::changed) {
                col = col.child(primary("lic-write", "Write previewed files", OK)
                    .on_click(self.credit_review_click(dock, review, cx, |app, cx| app.licenses_write(cx))));
            }
        } else if dock.is_none() {
            col = col.child(button("lic-review-rescan", "Refresh credits preview", ACCENT)
                .on_click(cx.listener(|app, _, _, cx| app.licenses_run(cx))));
        }
        col
    }
}
