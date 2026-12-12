//! Asset Forge → **External models**: search Sketchfab and Poly Pizza, see each model's licence
//! and what it means for this project, and import it through the 3D Modeling agent (download →
//! licence sidecar → Blender clean-up → audit → review — the usual gates). Fab models (no public
//! API) are imported from a file you downloaded on fab.com, with a licence declaration.
//!
//! Licences the project policy blocks (non-commercial in a commercial game, no-derivatives with
//! the clean-up, editorial, unknown) can only be imported after you confirm an exception here; the
//! exception is recorded with the model and in its licence sidecar. Agents use the same pipeline
//! through `extmodels_search` / `extmodels_import` but can never approve exceptions themselves.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, Entity, PathPromptOptions, SharedString};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::extimport::{self, ImportJob, ImportState};
use studio_media::extmodels::{self, fab::FabDeclaration, polypizza::PolyPizzaClient, sketchfab::SketchfabClient, ExtLicense, ExtModel, ExtPage, ExtQuery, ExtSource, Verdict};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExtLicFilter {
    /// What the project policy allows (CC0, CC-BY, CC-BY-SA; + NC when the game is not commercial).
    Allowed,
    Cc0Only,
    Any,
}

pub struct ExtModelsUi {
    pub query: Entity<TextInput>,
    pub source: ExtSource,
    pub filter: ExtLicFilter,
    pub max_tris: Option<u64>,
    pub results: Vec<ExtModel>,
    pub next: Option<String>,
    pub thumbs: HashMap<String, PathBuf>,
    pub busy: Option<String>,
    pub status: Option<(String, u32)>,
    /// Model id waiting for the second "confirm exception" click.
    pub confirm: Option<String>,
    pub fab_url: Entity<TextInput>,
    pub fab_title: Entity<TextInput>,
    pub fab_author: Entity<TextInput>,
    pub fab_license: ExtLicense,
    pub jobs: Vec<ImportJob>,
    last: Option<Instant>,
}

impl ExtModelsUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            query: cx.new(|cx| TextInput::new(cx, "Search models (e.g. low poly barrel, medieval cart, sci-fi crate)", false)),
            source: ExtSource::Sketchfab,
            filter: ExtLicFilter::Allowed,
            max_tris: Some(10_000),
            results: vec![],
            next: None,
            thumbs: HashMap::new(),
            busy: None,
            status: None,
            confirm: None,
            fab_url: cx.new(|cx| TextInput::new(cx, "Fab listing URL (https://www.fab.com/listings/…)", false)),
            fab_title: cx.new(|cx| TextInput::new(cx, "Title on Fab", false)),
            fab_author: cx.new(|cx| TextInput::new(cx, "Seller / author", false)),
            fab_license: ExtLicense::FabStandard,
            jobs: vec![],
            last: None,
        }
    }
}

/// Licences to search for a filter.
pub fn extmodels_filter_licenses(f: ExtLicFilter, commercial: bool) -> Vec<ExtLicense> {
    match f {
        ExtLicFilter::Allowed => {
            let mut v = vec![ExtLicense::Cc0, ExtLicense::CcBy, ExtLicense::CcBySa];
            if !commercial {
                v.extend([ExtLicense::CcByNc, ExtLicense::CcByNcSa]);
            }
            v
        }
        ExtLicFilter::Cc0Only => vec![ExtLicense::Cc0],
        ExtLicFilter::Any => vec![],
    }
}

/// The request the 3D Modeling agent gets for an import (goes through the blueprint gate).
pub fn extmodels_import_prompt(m: &ExtModel, fab_file: Option<&std::path::Path>, exception: bool) -> (String, Vec<String>) {
    let name = studio_core::img3d::mesh_asset_name(&m.name);
    let src = match m.source {
        ExtSource::Sketchfab => "sketchfab",
        ExtSource::Polypizza => "polypizza",
        ExtSource::Fab => "fab",
    };
    let call = match (m.source, fab_file) {
        (ExtSource::Fab, Some(f)) => format!(
            "extmodels_import {{source:\"fab\", file:\"{}\", listingUrl:\"{}\", title:\"{}\", author:\"{}\", license:\"{}\", name:\"{name}\", kind:\"prop\"}}",
            f.display().to_string().replace('\\', "/"),
            m.page_url,
            m.name.replace('"', "'"),
            m.author.replace('"', "'"),
            m.license.spdx()
        ),
        _ => format!("extmodels_import {{source:\"{src}\", id:\"{}\", name:\"{name}\", kind:\"prop\"}}", m.id),
    };
    let tris = m.triangles.map(|t| format!(" (~{t} triangles)")).unwrap_or_default();
    let body = format!(
        "Import a 3D model prop from {}: **{name}**{tris} — {}.\nLicence: {} — {}.{}\nCall {call}: it downloads the model, writes its licence sidecar (credits are generated from it), cleans it up in Blender (scale, pivot, triangle budget, LODs) and renders a turntable. Check the turntable and the mesh budget audit, fix scale/materials if needed (blender_batch), then submit_for_review with the assetId. Keep the licence sidecar next to the model.",
        m.source.label(),
        m.page_url,
        m.license.label(),
        m.attribution(),
        if exception { "\nThe developer approved a licence exception for this model in Asset Forge." } else { "" },
    );
    (body, vec!["art".to_string()])
}

fn ext_verdict_color(v: &Verdict) -> u32 {
    match v {
        Verdict::Allowed { notes } if notes.iter().any(|n| n.starts_with("Credit")) => WARN,
        Verdict::Allowed { .. } => OK,
        Verdict::Blocked { .. } => ERR,
    }
}

fn ext_stage_icon(s: &ImportState) -> (&'static str, u32) {
    match s {
        ImportState::Pending => ("○", MUTED),
        ImportState::Running => ("◐", ACCENT),
        ImportState::Done => ("●", OK),
        ImportState::Skipped { .. } => ("–", MUTED),
        ImportState::Failed { .. } => ("✕", ERR),
    }
}

fn ext_thumb_dir() -> PathBuf {
    studio_core::config::studio_data_dir().map(|d| d.join("cache").join("extmodels").join("thumbs")).unwrap_or_else(|| std::env::temp_dir().join("gds-extmodels-thumbs"))
}

impl StudioApp {
    fn ext_commercial(&self) -> bool {
        self.backend.studio().map(|s| studio_core::licenses::LicenseSettings::load(&s.paths.root).commercial).unwrap_or(true)
    }

    fn ext_key(&self, name: &str) -> Option<String> {
        self.backend.vault.get(name).ok().flatten().map(|v| v.expose().to_owned())
    }

    fn ext_refresh_jobs(&mut self, force: bool) {
        if !force && self.extmodels_ui.last.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
            return;
        }
        self.extmodels_ui.last = Some(Instant::now());
        if let Some(s) = self.backend.studio() {
            self.extmodels_ui.jobs = extimport::load_all(&s.db).unwrap_or_default();
        }
    }

    fn ext_search(&mut self, more: bool, cx: &mut Context<Self>) {
        let text = self.extmodels_ui.query.read(cx).text.trim().to_owned();
        if text.is_empty() || self.extmodels_ui.busy.is_some() {
            return;
        }
        let source = self.extmodels_ui.source;
        let q = ExtQuery {
            text,
            licenses: extmodels_filter_licenses(self.extmodels_ui.filter, self.ext_commercial()),
            max_triangles: self.extmodels_ui.max_tris,
            animated: None,
            limit: 24,
            cursor: if more { self.extmodels_ui.next.clone() } else { None },
        };
        let key = self.ext_key(extmodels::polypizza::KEY_ENV);
        if source == ExtSource::Polypizza && key.is_none() {
            self.extmodels_ui.status = Some(("Poly Pizza needs an API key: add POLYPIZZA_API_KEY in Settings → API keys (poly.pizza → account → API).".into(), WARN));
            cx.notify();
            return;
        }
        self.extmodels_ui.busy = Some(format!("searching {}…", source.label()));
        self.extmodels_ui.status = None;
        let handle = self.backend.rt.spawn(async move {
            tokio::task::spawn_blocking(move || -> anyhow::Result<(ExtPage, HashMap<String, PathBuf>)> {
                let page = match source {
                    ExtSource::Sketchfab => SketchfabClient::new(4 << 20).search(&q)?,
                    ExtSource::Polypizza => PolyPizzaClient::new(4 << 20).search(&q, key.as_deref().unwrap_or(""))?,
                    ExtSource::Fab => anyhow::bail!("Fab has no public search — use the Fab file import below"),
                };
                // thumbnails (JPEG/PNG only; cached per model)
                let dir = ext_thumb_dir();
                std::fs::create_dir_all(&dir)?;
                let sf = SketchfabClient::new(2 << 20);
                let pp = PolyPizzaClient::new(2 << 20);
                let mut thumbs = HashMap::new();
                for m in &page.models {
                    let Some(url) = &m.thumbnail else { continue };
                    let path = dir.join(format!("{}-{}.img", extmodels::slug(m.source.label()), m.id));
                    if !path.is_file() {
                        let bytes = match m.source {
                            ExtSource::Sketchfab => sf.thumbnail(url),
                            _ => pp.fetch(url),
                        };
                        let Ok(bytes) = bytes else { continue };
                        let decodable = bytes.starts_with(&[0xFF, 0xD8]) || bytes.starts_with(b"\x89PNG");
                        if !decodable || std::fs::write(&path, &bytes).is_err() {
                            continue;
                        }
                    }
                    thumbs.insert(m.id.clone(), path);
                }
                Ok((page, thumbs))
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.extmodels_ui.busy = None;
                match r {
                    Ok(Ok(Ok((page, thumbs)))) => {
                        if more {
                            app.extmodels_ui.results.extend(page.models);
                        } else {
                            app.extmodels_ui.results = page.models;
                        }
                        app.extmodels_ui.thumbs.extend(thumbs);
                        app.extmodels_ui.next = page.next_cursor;
                        if app.extmodels_ui.results.is_empty() {
                            app.extmodels_ui.status = Some(("No downloadable models match — try other words, another licence filter or a higher triangle limit.".into(), MUTED));
                        }
                    }
                    Ok(Ok(Err(e))) => app.extmodels_ui.status = Some((format!("{e:#}"), ERR)),
                    _ => app.extmodels_ui.status = Some(("the search stopped unexpectedly".into(), ERR)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ext_import(&mut self, m: ExtModel, exception: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            self.backend.log(Level::Warn, "extmodels", "open a project first");
            return;
        };
        if exception {
            let verdict = extmodels::check(m.license, self.ext_commercial(), true);
            let reason = match &verdict {
                Verdict::Blocked { reason, overridable: true } => format!("approved by the developer in Asset Forge despite: {reason}"),
                _ => return,
            };
            let src = serde_json::to_value(m.source).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
            if let Err(e) = extimport::approve_override(&s.db, &src, &m.id, &reason) {
                self.extmodels_ui.status = Some((format!("{e:#}"), ERR));
                return;
            }
            self.backend.log(Level::Warn, "extmodels", format!("licence exception for {} ({}) recorded", m.name, m.license.label()));
        }
        if m.source == ExtSource::Sketchfab && self.ext_key(extmodels::sketchfab::TOKEN_ENV).is_none() {
            self.extmodels_ui.status = Some(("Sketchfab downloads need your API token: add SKETCHFAB_API_TOKEN in Settings → API keys (Sketchfab → Settings → Password & API).".into(), WARN));
            cx.notify();
            return;
        }
        let (prompt, labels) = extmodels_import_prompt(&m, None, exception);
        self.extmodels_ui.confirm = None;
        self.submit_with_attachments(prompt, labels, cx);
        self.backend.log(Level::Info, "extmodels", format!("import request for {} sent — approve the blueprint to start it", m.name));
        self.tab = Tab::Blueprint;
        cx.notify();
    }

    fn ext_fab_pick(&mut self, cx: &mut Context<Self>) {
        let decl = FabDeclaration {
            listing_url: self.extmodels_ui.fab_url.read(cx).text.trim().to_owned(),
            title: self.extmodels_ui.fab_title.read(cx).text.trim().to_owned(),
            author: self.extmodels_ui.fab_author.read(cx).text.trim().to_owned(),
            license: self.extmodels_ui.fab_license,
        };
        if let Err(e) = decl.validate() {
            self.extmodels_ui.status = Some((format!("{e:#}"), ERR));
            cx.notify();
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select the model you downloaded from Fab (.glb, .gltf, .fbx, .obj, .blend or a .zip)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    let Some(file) = paths.into_iter().find(|p| extmodels::fab::importable_file(p)) else {
                        app.extmodels_ui.status = Some(("pick a .glb, .gltf, .fbx, .obj, .blend or .zip file".into(), ERR));
                        cx.notify();
                        return;
                    };
                    let Some(s) = app.backend.studio() else { return };
                    let m = decl.to_model();
                    // agents can read the project's .gamedev-studio/refs/ folder: copy it there
                    let dir = s.paths.root.join(".gamedev-studio").join("refs").join("fab").join(extmodels::slug(&m.name));
                    let dest = dir.join(file.file_name().and_then(|n| n.to_str()).and_then(studio_media::library::sanitize_component).unwrap_or_else(|| "model.zip".into()));
                    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&file, &dest).map(|_| ())) {
                        app.extmodels_ui.status = Some((format!("copying the file failed: {e}"), ERR));
                        cx.notify();
                        return;
                    }
                    let blocked = !extmodels::check(m.license, app.ext_commercial(), true).allowed();
                    if blocked {
                        let src = "fab";
                        let reason = "declared by the developer for a downloaded Fab file".to_string();
                        let _ = extimport::approve_override(&s.db, src, &m.id, &reason);
                    }
                    let (prompt, labels) = extmodels_import_prompt(&m, Some(&dest), blocked);
                    app.submit_with_attachments(prompt, labels, cx);
                    app.tab = Tab::Blueprint;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn extmodels_section(&mut self, cx: &mut Context<Self>) -> Div {
        self.ext_refresh_jobs(false);
        let commercial = self.ext_commercial();
        let ui = &self.extmodels_ui;
        let row = |label: &str| div().flex().flex_wrap().items_center().gap_1().child(div().w(px(130.)).text_xs().text_color(rgb(MUTED)).child(label.to_string()));
        let mut sources = row("Source");
        for src in [ExtSource::Sketchfab, ExtSource::Polypizza] {
            let on = ui.source == src;
            sources = sources.child(button(SharedString::from(format!("xs-{}", src.label())), src.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.extmodels_ui.source = src;
                this.extmodels_ui.results.clear();
                this.extmodels_ui.next = None;
                cx.notify();
            })));
        }
        let key_note = match ui.source {
            ExtSource::Sketchfab => {
                if self.ext_key(extmodels::sketchfab::TOKEN_ENV).is_some() {
                    ("search is public · downloads use your SKETCHFAB_API_TOKEN".to_string(), MUTED)
                } else {
                    ("search is public · importing needs SKETCHFAB_API_TOKEN (Settings → API keys)".to_string(), WARN)
                }
            }
            _ => {
                if self.ext_key(extmodels::polypizza::KEY_ENV).is_some() {
                    ("uses your POLYPIZZA_API_KEY".to_string(), MUTED)
                } else {
                    ("needs POLYPIZZA_API_KEY (Settings → API keys)".to_string(), WARN)
                }
            }
        };
        sources = sources.child(div().text_xs().text_color(rgb(key_note.1)).child(key_note.0));
        let mut filters = row("Licences");
        for (f, label) in [
            (ExtLicFilter::Allowed, if commercial { "Fine for a commercial game" } else { "Fine for a free game" }),
            (ExtLicFilter::Cc0Only, "CC0 only (no credit needed)"),
            (ExtLicFilter::Any, "Any (show blocked too)"),
        ] {
            let on = ui.filter == f;
            filters = filters.child(button(SharedString::from(format!("xf-{label}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.extmodels_ui.filter = f;
                cx.notify();
            })));
        }
        let mut tris = row("Max triangles");
        for (t, label) in [(Some(3_000u64), "3k (prop)"), (Some(10_000), "10k"), (Some(50_000), "50k (hero)"), (None, "any")] {
            let on = ui.max_tris == t;
            tris = tris.child(button(SharedString::from(format!("xt-{label}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.extmodels_ui.max_tris = t;
                cx.notify();
            })));
        }
        let status = match (&ui.busy, &ui.status) {
            (Some(b), _) => Some(chip(b.clone(), WARN)),
            (None, Some((t, c))) => Some(chip(t.clone(), *c)),
            _ => None,
        };
        let search = div()
            .flex()
            .gap_1()
            .items_center()
            .child(div().flex_1().child(ui.query.clone()))
            .child(primary("xs-go", "Search", OK).on_click(cx.listener(|this, _, _, cx| this.ext_search(false, cx))));
        // results grid
        let mut grid = div().flex().flex_wrap().gap_2();
        for (i, m) in ui.results.iter().enumerate() {
            let verdict = extmodels::check(m.license, commercial, true);
            let color = ext_verdict_color(&verdict);
            let mut card = div().flex().flex_col().gap_px().w(px(250.)).p_1().rounded_md().bg(rgb(PANEL));
            card = match ui.thumbs.get(&m.id) {
                Some(p) => card.child(div().rounded_sm().overflow_hidden().child(img(p.clone()).w(px(242.)).h(px(136.)))),
                None => card.child(div().w(px(242.)).h(px(136.)).rounded_sm().bg(rgb(BORDER)).flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("no preview")),
            };
            card = card
                .child(div().text_sm().text_color(rgb(TEXT)).child(m.name.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("by {}{}", if m.author.is_empty() { "unknown" } else { &m.author }, m.triangles.map(|t| format!(" · {t} tris")).unwrap_or_default())))
                .child(chip(format!("{} · {}", m.license.label(), verdict.short()), color));
            if let Verdict::Blocked { reason, .. } = &verdict {
                card = card.child(div().text_xs().text_color(rgb(ERR)).child(reason.clone()));
            } else if m.license.requires_attribution() {
                card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Credit: {}", m.attribution())));
            }
            let page = m.page_url.clone();
            let mut actions = div().flex().gap_1().child(button(("xr-page", i as u64), "Open page", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&page))));
            let mm = m.clone();
            actions = match &verdict {
                Verdict::Allowed { .. } => actions.child(button(("xr-imp", i as u64), "Import", OK).on_click(cx.listener(move |this, _, _, cx| this.ext_import(mm.clone(), false, cx)))),
                Verdict::Blocked { overridable: true, .. } => {
                    if ui.confirm.as_deref() == Some(m.id.as_str()) {
                        actions.child(button(("xr-conf", i as u64), "Confirm exception & import", ERR).on_click(cx.listener(move |this, _, _, cx| this.ext_import(mm.clone(), true, cx))))
                    } else {
                        let id = m.id.clone();
                        actions.child(button(("xr-any", i as u64), "Import anyway…", WARN).on_click(cx.listener(move |this, _, _, cx| {
                            this.extmodels_ui.confirm = Some(id.clone());
                            cx.notify();
                        })))
                    }
                }
                Verdict::Blocked { .. } => actions.child(chip("cannot be used in a game", ERR)),
            };
            grid = grid.child(card.child(actions));
        }
        let more = ui.next.is_some() && !ui.results.is_empty();
        // Fab
        let mut fab_lic = row("Licence on Fab");
        for l in extmodels::fab::FAB_LICENSES.iter().copied() {
            let on = ui.fab_license == l;
            fab_lic = fab_lic.child(button(SharedString::from(format!("xfl-{}", l.spdx())), l.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.extmodels_ui.fab_license = l;
                cx.notify();
            })));
        }
        // jobs
        let mut jobs = div().flex().flex_col().gap_1();
        for (i, j) in ui.jobs.iter().take(6).enumerate() {
            let mut stages = div().flex().flex_wrap().gap_1();
            for r in &j.stages {
                let (icon, c) = ext_stage_icon(&r.state);
                stages = stages.child(chip(format!("{icon} {}", r.stage.label()), c));
            }
            let mut card = div().flex().flex_col().gap_1().p_1().rounded_md().bg(rgb(PANEL)).child(div().text_sm().text_color(rgb(TEXT)).child(j.summary())).child(stages);
            if let Some((_, msg)) = j.failed() {
                card = card.child(div().text_xs().text_color(rgb(ERR)).child(msg.to_string()));
            }
            if let Some(t) = j.outputs.thumbnails.first() {
                card = card.child(div().rounded_md().overflow_hidden().child(img(PathBuf::from(t)).h(px(140.)).max_w(px(440.))));
            }
            if let Some(a) = &j.outputs.attribution {
                card = card.child(div().text_xs().text_color(rgb(MUTED)).child(a.clone()));
            }
            let key = j.clone();
            card = card.child(div().flex().gap_1().when(j.outputs.review_id.is_some(), |d| {
                d.child(button(("xj-rv", i as u64), "Open review", OK).on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Review;
                    cx.notify();
                })))
            }).child(button(("xj-rm", i as u64), "Remove from list", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = this.backend.studio() {
                    let _ = extimport::delete(&s.db, &key);
                }
                this.ext_refresh_jobs(true);
                cx.notify();
            }))));
            jobs = jobs.child(card);
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("EXTERNAL MODELS — SKETCHFAB · POLY PIZZA · FAB"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Find a ready-made model with its licence checked against this project. Import sends a 3D Modeling request: the agent downloads it, records the licence (for your credits), cleans it up in Blender and sends it to review. Try the free CC0 library first (Generate → PBR material / 3D prop searches it automatically)."))
            .child(sources)
            .child(search)
            .child(filters)
            .child(tris)
            .children(status)
            .child(grid)
            .when(more, |d| d.child(button("xs-more", "Load more", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ext_search(true, cx)))))
            .child(section("FAB (DOWNLOADED FILE)"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Fab has no public API: download the model on fab.com (signed in to your Epic account), then declare where it is from so the credits and licence audit know."))
            .child(ui.fab_url.clone())
            .child(div().flex().gap_1().child(div().flex_1().child(ui.fab_title.clone())).child(div().flex_1().child(ui.fab_author.clone())))
            .child(fab_lic)
            .child(button("xfab-go", "Pick the downloaded file & import…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ext_fab_pick(cx))))
            .when(!ui.jobs.is_empty(), |d| d.child(section("IMPORTS")).child(jobs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::router::{classify, TaskKind};

    fn model(source: ExtSource, license: ExtLicense) -> ExtModel {
        ExtModel {
            source,
            id: "a9f7dd1d84864736a9786d8e2878eaa8".into(),
            name: "Old Barrel".into(),
            author: "Jane".into(),
            author_url: None,
            page_url: "https://sketchfab.com/3d-models/old-barrel-a9f7".into(),
            license,
            license_label: license.label().into(),
            license_url: String::new(),
            thumbnail: None,
            triangles: Some(2400),
            vertices: None,
            formats: vec!["glb".into()],
            download_bytes: None,
            animated: false,
            downloadable: true,
            tags: vec![],
            direct_download: None,
        }
    }

    #[test]
    fn import_requests_route_to_the_3d_agent() {
        let (p, l) = extmodels_import_prompt(&model(ExtSource::Sketchfab, ExtLicense::CcBy), None, false);
        assert!(p.contains("extmodels_import {source:\"sketchfab\", id:\"a9f7dd1d84864736a9786d8e2878eaa8\", name:\"SM_OldBarrel\""), "{p}");
        let c = classify(&p, &l);
        assert_eq!(c.kind, TaskKind::AssetOnly, "{c:?}");
        assert!(c.roles.contains(&studio_core::Role::Modeling3d), "{c:?}");
        let (p, _) = extmodels_import_prompt(&model(ExtSource::Fab, ExtLicense::FabStandard), Some(std::path::Path::new("/p/.gamedev-studio/refs/fab/Old_Barrel/barrel.fbx")), true);
        assert!(p.contains("source:\"fab\", file:\"/p/.gamedev-studio/refs/fab/Old_Barrel/barrel.fbx\"") && p.contains("licence exception"));
    }

    #[test]
    fn filters_follow_the_commercial_flag() {
        assert!(!extmodels_filter_licenses(ExtLicFilter::Allowed, true).contains(&ExtLicense::CcByNc));
        assert!(extmodels_filter_licenses(ExtLicFilter::Allowed, false).contains(&ExtLicense::CcByNc));
        assert_eq!(extmodels_filter_licenses(ExtLicFilter::Cc0Only, true), vec![ExtLicense::Cc0]);
        assert!(extmodels_filter_licenses(ExtLicFilter::Any, true).is_empty());
        assert_eq!(ext_verdict_color(&extmodels::check(ExtLicense::CcBy, true, true)), WARN);
        assert_eq!(ext_verdict_color(&extmodels::check(ExtLicense::Cc0, true, true)), OK);
        assert_eq!(ext_verdict_color(&extmodels::check(ExtLicense::CcByNc, true, true)), ERR);
    }
}
