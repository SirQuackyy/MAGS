//! Balance tab: Monte Carlo simulation of `Design/balance/*.toml` models (percentile bands,
//! currency curves, drop shares, warnings) and ScriptableObject data tables — export a type to
//! CSV through the Unity bridge, edit it in a sortable grid with column stats, save → import
//! back (Undo-recorded in the Editor, per-cell errors shown).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, InputEvent, TextInput};
use gpui::{div, prelude::*, px, rgb, rgba, Context, Entity, SharedString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use studio_core::balance::{self, BalanceModel, Percentiles, SimOptions, SimReport};
use studio_core::data_table::{self as dt, Table};
use studio_core::editor_session::EditorSession;
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::unity::{CallOptions, UnityBridge};

const MAX_GRID_ROWS: usize = 400;
const CELL_W: f32 = 104.0;
const NAME_W: f32 = 150.0;

pub struct TypeRow {
    pub full: String,
    pub name: String,
    pub assets: u64,
}

pub struct Sheet {
    visit: Arc<()>,
    pub type_name: String,
    /// Project-relative CSV path (Design/balance/tables/<Type>.csv).
    pub csv_rel: String,
    baseline_csv: String,
    review: Option<BalanceReview>,
    pub original: Table,
    pub table: Table,
    pub sort: Option<(usize, bool)>,
    /// (row, column) in `table`.
    pub sel: Option<(usize, usize)>,
    pub busy: bool,
    pub result: Option<String>,
    pub errors: Vec<String>,
    pub validation_changes: Vec<String>,
    pub skipped: Vec<String>,
}

impl Sheet {
    fn has_draft(&self, input: &str) -> bool {
        let pending = self.sel.and_then(|(row, column)| self.table.rows.get(row)?.get(column));
        pending.is_some_and(|value| value != input) || !self.table.changes_since(&self.original).is_empty()
    }
}

struct BalanceReview {
    csv: String,
    token: String,
    epoch: String,
}

pub struct BalanceUi {
    pub models: Vec<PathBuf>,
    pub selected: Option<PathBuf>,
    pub report: Option<Result<SimReport, String>>,
    pub running: bool,
    pub types: Option<Result<Vec<TypeRow>, String>>,
    pub loading_types: bool,
    pub sheet: Option<Sheet>,
    pub cell: Entity<TextInput>,
}

impl BalanceUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let cell = cx.new(|cx| TextInput::new(cx, "Select a cell, type a value, Enter to set it", false));
        cx.subscribe(&cell, |this: &mut StudioApp, _, ev: &InputEvent, cx| {
            if let InputEvent::Submit(v) = ev {
                this.set_selected_cell(v.clone());
                cx.notify();
            }
        })
        .detach();
        Self { models: vec![], selected: None, report: None, running: false, types: None, loading_types: false, sheet: None, cell }
    }
    pub(super) fn retire(&mut self, cx: &mut Context<StudioApp>) {
        self.models.clear();
        self.selected = None;
        self.report = None;
        self.running = false;
        self.types = None;
        self.loading_types = false;
        self.sheet = None;
        self.cell.update(cx, |input, cx| {
            input.text.clear();
            cx.notify();
        });
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Asset file stem for the grid's first column.
fn asset_label(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).trim_end_matches(".asset").to_owned()
}

fn fmt_num(v: f64) -> String {
    if v.abs() >= 1000.0 || v.fract().abs() < 1e-9 {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
    }
}

/// Bridge for the user's main project; live Editor only (never a silent batch-mode launch).
fn live_bridge(root: &Path, editor: Option<PathBuf>) -> Result<UnityBridge, String> {
    let b = UnityBridge::new(root, editor);
    if !b.is_online() {
        return Err("Unity is not running on this project (or the Agent Bridge is not installed) — open it in Unity first".into());
    }
    Ok(b)
}

/// The path-based legacy bridge can validate a draft from Library without
/// replacing the tracked table. The caller keeps the file alive through the reply.
fn validation_csv(root: &Path, csv: &str) -> std::io::Result<(tempfile::NamedTempFile, String)> {
    let library = root.canonicalize()?.join("Library");
    if library.canonicalize()? != library {
        return Err(std::io::Error::other("Unity Library must be inside the project"));
    }
    let mut file = tempfile::Builder::new()
        .prefix("mags-balance-validate-")
        .suffix(".csv")
        .tempfile_in(library)?;
    file.write_all(csv.as_bytes())?;
    file.flush()?;
    let name = file.path().file_name().and_then(|name| name.to_str())
        .ok_or_else(|| std::io::Error::other("Invalid validation filename"))?;
    let path = format!("Library/{name}");
    Ok((file, path))
}

fn write_balance_snapshot(path: &Path, csv: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("csv")),
        "Choose a filename ending in .csv."
    );
    let dir = path.parent().ok_or_else(|| anyhow::anyhow!("Choose an existing destination folder."))?;
    let mut draft = tempfile::NamedTempFile::new_in(dir)?;
    draft.write_all(csv.as_bytes())?;
    draft.as_file().sync_all()?;
    match draft.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            anyhow::bail!("That filename already exists. Choose a new name.")
        }
        Err(error) => Err(error.into()),
    }
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl StudioApp {
    fn balance_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn balance_current(&self, owner: &Weak<Studio>) -> bool {
        self.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
    }

    pub(super) fn balance_sheet_modal_open(&self) -> bool {
        !self.editor_visible() && self.balance.sheet.is_some()
    }

    pub(super) fn refresh_balance_models(&mut self) {
        let Some(root) = self.balance_root() else { return };
        self.balance.models = balance::list_models(&root);
        if self.balance.selected.as_ref().is_none_or(|s| !self.balance.models.contains(s)) {
            self.balance.selected = self.balance.models.first().cloned();
        }
    }

    fn new_balance_model(&mut self) {
        let Some(root) = self.balance_root() else { return };
        let dir = root.join(balance::MODELS_DIR);
        let mut path = dir.join("core.toml");
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("core-{n}.toml"));
            n += 1;
        }
        match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, balance::STARTER_MODEL)) {
            Ok(()) => {
                self.backend.log(Level::Info, "balance", format!("wrote {} — edit it, then Simulate", path.display()));
                self.refresh_balance_models();
                self.balance.selected = Some(path);
            }
            Err(e) => self.backend.log(Level::Error, "balance", format!("{e:#}")),
        }
    }

    fn run_simulation(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let Some(path) = self.balance.selected.clone() else { return };
        if self.balance.running || !path.starts_with(&studio.paths.root) {
            return;
        }
        let owner = Arc::downgrade(&studio);
        let model = path.clone();
        self.balance.running = true;
        let h = self.backend.rt.spawn_blocking(move || -> Result<SimReport, String> {
            let m = BalanceModel::load(&path).map_err(|e| format!("{e:#}"))?;
            balance::simulate(&m, &SimOptions::default()).map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(format!("worker failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return;
                }
                app.balance.running = false;
                if app.balance.selected.as_ref() == Some(&model) {
                    app.balance.report = Some(r);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_data_types(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        if self.balance.loading_types {
            return;
        }
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let editor = self.backend.config().unity.editor_path.clone();
        self.balance.loading_types = true;
        let h = self.backend.rt.spawn(async move {
            let b = live_bridge(&root, editor)?;
            let r = b.call_live("data_table", serde_json::json!({"action": "types"}), &opts(120)).await.map_err(|e| format!("{e:#}"))?;
            let v = r.into_result().map_err(|e| format!("{e:#}"))?;
            Ok::<_, String>(
                v["types"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|t| TypeRow {
                                full: t["type"].as_str().unwrap_or_default().to_owned(),
                                name: t["name"].as_str().unwrap_or_default().to_owned(),
                                assets: t["assets"].as_u64().unwrap_or(0),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(format!("worker failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return;
                }
                app.balance.loading_types = false;
                app.balance.types = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    /// Read the current Unity table without writing the project's CSV.
    fn open_data_sheet(&mut self, full: String, csv_rel: String, reload: bool, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        if self.balance.loading_types {
            return;
        }
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let editor = self.backend.config().unity.editor_path.clone();
        let visit = if reload {
            let Some(sheet) = self.balance.sheet.as_mut().filter(|sheet| !sheet.busy) else { return };
            if sheet.has_draft(&self.balance.cell.read(cx).text) {
                sheet.result = Some("Apply or revert your draft before refreshing.".into());
                cx.notify();
                return;
            }
            sheet.busy = true;
            sheet.result = None;
            sheet.errors.clear();
            Some(sheet.visit.clone())
        } else {
            None
        };
        let full2 = full.clone();
        self.balance.loading_types = true;
        let h = self.backend.rt.spawn(async move {
            let b = live_bridge(&root, editor)?;
            let args = serde_json::json!({"action": "export", "type": full2});
            let v = b.call_live("data_table", args, &opts(180)).await.map_err(|e| format!("{e:#}"))?.into_result().map_err(|e| format!("{e:#}"))?;
            let csv = v["csv"].as_str().ok_or("Unity export did not return a table")?;
            let table = dt::parse_csv(csv).map_err(|e| format!("{e:#}"))?;
            let skipped: Vec<String> = v["skipped"]
                .as_array()
                .map(|a| a.iter().map(|s| format!("{} ({})", s["column"].as_str().unwrap_or("?"), s["reason"].as_str().unwrap_or("?"))).collect())
                .unwrap_or_default();
            Ok::<_, String>((table, skipped, csv.to_owned()))
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(format!("worker failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return;
                }
                app.balance.loading_types = false;
                let current = if let Some(visit) = visit {
                    let Some(sheet) = app.balance.sheet.as_mut().filter(|sheet| Arc::ptr_eq(&sheet.visit, &visit)) else { return };
                    sheet.busy = false;
                    Some(sheet)
                } else {
                    None
                };
                match r {
                    Ok((mut table, skipped, baseline_csv)) => {
                        app.balance.cell.update(cx, |input, cx| {
                            input.text.clear();
                            cx.notify();
                        });
                        let original = table.clone();
                        let sort = current.and_then(|sheet| {
                            let (column, descending) = sheet.sort?;
                            let name = sheet.table.header.get(column)?;
                            let new_column = table.column(name)?;
                            table.sort_by(new_column, descending);
                            Some((new_column, descending))
                        });
                        app.balance.sheet = Some(Sheet {
                            visit: Arc::new(()),
                            type_name: full,
                            csv_rel,
                            baseline_csv,
                            review: None,
                            original,
                            table,
                            sort,
                            sel: None,
                            busy: false,
                            result: reload.then(|| "Refreshed from Unity.".into()),
                            errors: vec![],
                            validation_changes: vec![],
                            skipped,
                        })
                    }
                    Err(e) => {
                        if let Some(sheet) = current {
                            sheet.errors.push(format!("Could not refresh the Unity snapshot: {e}"));
                        } else {
                            app.backend.log(Level::Error, "balance", e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_selected_cell(&mut self, value: String) {
        let Some(sh) = self.balance.sheet.as_mut() else { return };
        let Some((r, c)) = sh.sel else { return };
        if sh.busy {
            return;
        }
        if let Some(cell) = sh.table.rows.get_mut(r).and_then(|row| row.get_mut(c)).filter(|cell| **cell != value) {
            *cell = value;
            sh.review = None;
            sh.result = None;
            sh.errors.clear();
            sh.validation_changes.clear();
        }
    }

    fn select_cell(&mut self, r: usize, c: usize, cx: &mut Context<Self>) {
        let Some(sh) = self.balance.sheet.as_mut() else { return };
        sh.sel = Some((r, c));
        let v = sh.table.rows.get(r).and_then(|row| row.get(c)).cloned().unwrap_or_default();
        self.balance.cell.update(cx, |i, _| i.text = v);
    }

    /// Validate a draft or explicitly apply it through the bridge.
    fn import_sheet(&mut self, dry: bool, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let editor = self.backend.config().unity.editor_path.clone();
        let docked = self.editor_visible();
        let Some(sh) = self.balance.sheet.as_mut() else { return };
        if sh.busy || (docked && !dry && sh.review.is_none()) {
            return;
        }
        let review = sh.review.take();
        let baseline = studio_core::golden::sha256_hex(sh.baseline_csv.as_bytes());
        sh.busy = true;
        sh.result = None;
        sh.errors.clear();
        sh.validation_changes.clear();
        let visit = sh.visit.clone();
        let (csv, rel, ty) = (dt::to_csv(&sh.table), sh.csv_rel.clone(), sh.type_name.clone());
        let h = self.backend.rt.spawn(async move {
            if docked {
                let session = EditorSession::attach(&root).await.map_err(|e| format!("{e:#}"))?;
                if session.supports("data_table_reviewed") {
                    let epoch = session.epoch.clone().ok_or("Update AgentBridge for reviewed Apply.")?;
                    let (candidate, args) = if dry {
                        let args = serde_json::json!({"op": "validate", "type": ty, "baseline": baseline, "csv": csv});
                        (csv, args)
                    } else {
                        let review = review.ok_or("Validate the Balance draft before applying.")?;
                        if review.epoch != epoch {
                            return Err("Unity reconnected. Validate the draft again.".into());
                        }
                        session.reconcile_pending_writes().map_err(|e| format!("{e:#}"))?;
                        let args = serde_json::json!({"op": "apply", "type": ty, "baseline": baseline, "csv": review.csv, "review": review.token});
                        (review.csv, args)
                    };
                    if candidate.len() > 4 * 1024 * 1024 {
                        return Err("The Balance draft exceeds 4 MiB.".into());
                    }
                    let result = session.request("data_table_reviewed", args).await.map_err(|e| format!("{e:#}"))?;
                    let review = if dry {
                        result["review"].as_str().map(|token| BalanceReview { csv: candidate, token: token.to_owned(), epoch })
                    } else {
                        None
                    };
                    return Ok((result, review));
                }
                if !dry {
                    return Err("Update AgentBridge for reviewed Apply.".into());
                }
            }
            let b = live_bridge(&root, editor)?;
            let (_scratch, path) = if dry {
                let (file, path) = validation_csv(&root, &csv).map_err(|e| format!("Preparing validation draft: {e}"))?;
                (Some(file), path)
            } else {
                let abs = root.join(&rel);
                if let Some(p) = abs.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                std::fs::write(&abs, csv).map_err(|e| format!("writing {rel}: {e}"))?;
                (None, rel)
            };
            let args = serde_json::json!({"action": "import", "type": ty, "path": path, "dryRun": dry});
            b.call_live("data_table", args, &opts(300)).await.map_err(|e| format!("{e:#}"))?.into_result().map(|value| (value, None)).map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.unwrap_or_else(|e| Err(format!("worker failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return;
                }
                let Some(sh) = app.balance.sheet.as_mut().filter(|sh| Arc::ptr_eq(&sh.visit, &visit)) else { return };
                sh.busy = false;
                match r {
                    Ok((v, review)) => {
                        sh.review = review;
                        let cells = v["changedCells"].as_u64().unwrap_or(0);
                        let assets = v["changedAssets"].as_array().map(|a| a.len()).unwrap_or(0);
                        sh.errors = v["errors"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .map(|e| format!("row {} · {} = {:?}: {}", e["row"], e["column"].as_str().unwrap_or("?"), e["value"].as_str().unwrap_or(""), e["error"].as_str().unwrap_or("?")))
                                    .collect()
                            })
                            .unwrap_or_default();
                        if dry {
                            sh.validation_changes = v["changes"].as_array().into_iter().flatten()
                                .take(30)
                                .filter_map(|row| Some(format!("{} · {}: {:?} → {:?}",
                                    asset_label(row["path"].as_str()?),
                                    row["column"].as_str()?,
                                    row["old"].as_str()?,
                                    row["new"].as_str()?,
                                )))
                                .collect();
                            if cells > sh.validation_changes.len() as u64 {
                                sh.validation_changes.push(format!("{} more change(s)", cells - sh.validation_changes.len() as u64));
                            }
                        }
                        sh.result = Some(if dry {
                            let status = format!("Validation: {cells} cell(s) in {assets} asset(s) would change, {} error(s)", sh.errors.len());
                            if docked && cells > 0 && sh.errors.is_empty() && sh.review.is_none() {
                                format!("{status}. Update AgentBridge to apply reviewed edits.")
                            } else {
                                status
                            }
                        } else if docked {
                            format!("Applied in Unity: {cells} cell(s) in {assets} asset(s). Use Unity to save or undo.")
                        } else {
                            format!("imported: {cells} cell(s) in {assets} asset(s) changed (Ctrl+Z in Unity undoes it), {} error(s)", sh.errors.len())
                        });
                        if !dry && docked {
                            if let Some((csv, table)) = v["csv"].as_str().and_then(|csv| dt::parse_csv(csv).ok().map(|table| (csv, table))) {
                                sh.baseline_csv = csv.to_owned();
                                sh.original = table.clone();
                                if sh.errors.is_empty() {
                                    sh.table = table;
                                    sh.sel = None;
                                    sh.sort = None;
                                }
                            } else {
                                sh.errors.push("Unity accepted Apply but readback is unavailable. Reopen the table to inspect it.".into());
                            }
                        } else if !dry && sh.errors.is_empty() {
                            sh.original = sh.table.clone();
                        }
                    }
                    Err(e) => sh.errors.push(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_balance_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let Some(sheet) = self.balance.sheet.as_mut() else { return };
        if sheet.busy {
            return;
        }
        if sheet.has_draft(&self.balance.cell.read(cx).text) {
            sheet.result = Some("Apply or revert your draft before exporting a snapshot.".into());
            cx.notify();
            return;
        }
        let visit = sheet.visit.clone();
        let csv = sheet.baseline_csv.clone();
        let owner = Arc::downgrade(&studio);
        let root = &studio.paths.root;
        let initial = root.join(dt::TABLES_DIR);
        let folder = if initial.is_dir() { &initial } else { root };
        let name = Path::new(&sheet.csv_rel).file_stem().and_then(|name| name.to_str()).unwrap_or("Balance");
        let suggested = format!("{name}-snapshot.csv");
        sheet.busy = true;
        let destination = cx.prompt_for_new_path(folder, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let destination = match destination.await {
                Ok(result) => result,
                Err(_) => Ok(None),
            };
            let worker = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return None;
                }
                let sheet = app.balance.sheet.as_mut().filter(|sheet| Arc::ptr_eq(&sheet.visit, &visit))?;
                match destination {
                    Ok(Some(path)) => Some(app.backend.rt.spawn_blocking(move || {
                        write_balance_snapshot(&path, &csv).map(|()| file_name(&path))
                    })),
                    result => {
                        sheet.busy = false;
                        if let Err(error) = result {
                            sheet.errors.push(format!("Could not choose a CSV destination: {error:#}"));
                        }
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some(worker)) = worker else { return };
            let result = worker.await.map_err(anyhow::Error::from).and_then(|result| result);
            let _ = this.update(cx, |app, cx| {
                if !app.balance_current(&owner) {
                    return;
                }
                let Some(sheet) = app.balance.sheet.as_mut().filter(|sheet| Arc::ptr_eq(&sheet.visit, &visit)) else { return };
                sheet.busy = false;
                match result {
                    Ok(name) => {
                        sheet.errors.clear();
                        sheet.result = Some(format!("Exported Unity snapshot to {name}"));
                    }
                    Err(error) => sheet.errors.push(format!("Could not export snapshot: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------ rendering

    pub(super) fn balance_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.editor_visible() && self.balance.sheet.is_some() {
            return self.balance_sheet(true, cx);
        }
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        if self.balance.models.is_empty() {
            self.refresh_balance_models();
        }
        let has_project = self.balance_root().is_some();
        let mut models = div().flex().flex_wrap().gap_1();
        for (i, m) in self.balance.models.iter().enumerate() {
            let sel = self.balance.selected.as_ref() == Some(m);
            let p = m.clone();
            models = models.child(button(SharedString::from(format!("bm-{i}")), file_name(m), if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.balance.selected = Some(p.clone());
                this.balance.report = None;
                cx.notify();
            })));
        }
        let sel = self.balance.selected.clone();
        let running = self.balance.running;
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(button("bm-new", "+ New model", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.new_balance_model();
                cx.notify();
            })))
            .child(button("bm-reload", "⟳", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.refresh_balance_models();
                cx.notify();
            })))
            .when_some(sel.clone(), |d, p| {
                d.child(button("bm-open", "Open in editor", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p))))
            })
            .when(sel.is_some() && !running, |d| {
                d.child(primary("bm-run", "▶ Simulate", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.run_simulation(cx);
                    cx.notify();
                })))
            })
            .when(running, |d| d.child(chip("simulating…", WARN)));

        let report = match &self.balance.report {
            None => div().text_xs().text_color(rgb(MUTED)).child("Models describe XP curves, currency sources/sinks and drop tables with pity; agents tune them with balance_simulate.").into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Some(Ok(r)) => report_view(r).into_any_element(),
        };

        let types = match &self.balance.types {
            None => div().text_xs().text_color(rgb(MUTED)).child("Edit ScriptableObject data (weapons, enemies, items…) as a sheet. Needs the project open in Unity.").into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Some(Ok(list)) if list.is_empty() => div().text_xs().text_color(rgb(MUTED)).child("No ScriptableObject assets of your own types yet.").into_any_element(),
            Some(Ok(list)) => {
                let mut d = div().flex().flex_wrap().gap_1();
                for (i, t) in list.iter().enumerate() {
                    let (full, name) = (t.full.clone(), t.name.clone());
                    d = d.child(button(SharedString::from(format!("dt-{i}")), format!("{} ({})", t.name, t.assets), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.open_data_sheet(full.clone(), format!("{}/{name}.csv", dt::TABLES_DIR), false, cx);
                        cx.notify();
                    })));
                }
                d.into_any_element()
            }
        };
        let loading = self.balance.loading_types;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!has_project, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first.")))
            .child(crate::app::desk::pair(wide,
                sections.panel("Balance models")
                .child(section(format!("Balance models ({})", balance::MODELS_DIR)))
                .child(models)
                .child(actions)
                .child(report),
                sections.panel("Data tables")
                .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button("dt-load", if loading { "loading…" } else { "Load types from Unity" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.load_data_types(cx);
                        cx.notify();
                    }))),
            )
                .child(types)))
    }

    pub(super) fn balance_sheet(&mut self, docked: bool, cx: &mut Context<Self>) -> gpui::Div {
        let Some(sh) = self.balance.sheet.as_ref() else { return div() };
        let t = &sh.table;
        let key = |n: &str| dt::KEY_COLUMNS.contains(&n);
        let cols: Vec<usize> = (0..t.header.len()).filter(|i| !key(&t.header[*i])).collect();
        let path_col = t.column("path");
        let changes = sh.table.changes_since(&sh.original).len();
        let busy = sh.busy;

        // header with sort toggles + stats
        let mut header = div().flex().child(div().w(px(NAME_W)).flex_none().text_xs().text_color(rgb(MUTED)).child("asset"));
        let mut stats = div().flex().child(div().w(px(NAME_W)).flex_none().text_xs().text_color(rgb(MUTED)).child("min / max / avg"));
        for &c in &cols {
            let arrow = match sh.sort {
                Some((sc, desc)) if sc == c => if desc { " ▼" } else { " ▲" },
                _ => "",
            };
            header = header.child(
                div()
                    .id(SharedString::from(format!("sh-h{c}")))
                    .w(px(CELL_W))
                    .flex_none()
                    .px_1()
                    .text_xs()
                    .text_color(rgb(ACCENT))
                    .cursor_pointer()
                    .overflow_hidden()
                    .child(format!("{}{arrow}", t.header[c]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(sh) = this.balance.sheet.as_mut().filter(|sheet| !sheet.busy) {
                            let desc = matches!(sh.sort, Some((sc, false)) if sc == c);
                            sh.table.sort_by(c, desc);
                            sh.sort = Some((c, desc));
                            sh.sel = None;
                        }
                        cx.notify();
                    })),
            );
            let s = t.stats(c).map(|s| format!("{} / {} / {}", fmt_num(s.min), fmt_num(s.max), fmt_num(s.mean))).unwrap_or_default();
            stats = stats.child(div().w(px(CELL_W)).flex_none().px_1().text_xs().text_color(rgb(MUTED)).overflow_hidden().child(s));
        }

        let mut rows = div().flex().flex_col();
        for (ri, row) in t.rows.iter().enumerate().take(MAX_GRID_ROWS) {
            let guid_col = t.column("guid");
            let base = guid_col.and_then(|g| sh.original.row_by_guid(&row[g])).map(|i| &sh.original.rows[i]);
            let label = path_col.map(|p| asset_label(&row[p])).unwrap_or_else(|| format!("row {}", ri + 1));
            let mut line = div().flex().border_b_1().border_color(rgb(BORDER)).child(div().w(px(NAME_W)).flex_none().px_1().text_xs().overflow_hidden().child(label));
            for &c in &cols {
                let v = row.get(c).cloned().unwrap_or_default();
                let changed = base.and_then(|b| sh.original.column(&t.header[c]).and_then(|oc| b.get(oc))).is_some_and(|o| *o != v);
                let selected = sh.sel == Some((ri, c));
                line = line.child(
                    div()
                        .id(SharedString::from(format!("sh-{ri}-{c}")))
                        .w(px(CELL_W))
                        .flex_none()
                        .px_1()
                        .text_xs()
                        .font_family(MONO)
                        .overflow_hidden()
                        .cursor_pointer()
                        .when(changed, |d| d.bg(rgba(0xf9e2af33)).text_color(rgb(WARN)))
                        .when(selected, |d| d.border_1().border_color(rgb(ACCENT)))
                        .child(v)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_cell(ri, c, cx);
                            cx.notify();
                        })),
                );
            }
            rows = rows.child(line);
        }
        let more = t.rows.len().saturating_sub(MAX_GRID_ROWS);
        let editing = sh.sel.map(|(r, c)| {
            let asset = path_col.and_then(|p| t.rows.get(r).map(|row| asset_label(&row[p]))).unwrap_or_default();
            format!("{asset} · {}", t.header.get(c).cloned().unwrap_or_default())
        });

        let top = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().text_lg().child(format!("Data table — {}", sh.type_name)))
            .child(div().text_xs().text_color(rgb(MUTED)).child(if docked {
                format!("{} Unity asset(s)", t.rows.len())
            } else {
                format!("{} asset(s) · {}", t.rows.len(), sh.csv_rel)
            }))
            .when(changes > 0, |d| d.child(chip(format!("{changes} unsaved change(s)"), WARN)))
            .child(div().flex_1())
            .when(!busy, |d| {
                d.child(button("sh-dry", "Validate (dry run)", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.import_sheet(true, cx);
                    cx.notify();
                })))
                .when(!docked || sh.review.is_some(), |d| d.child(primary("sh-save", if docked { "Apply in Unity" } else { "Save & import into Unity" }, OK).on_click(cx.listener(|this, _, _, cx| {
                    this.import_sheet(false, cx);
                    cx.notify();
                }))))
                .when(docked && changes == 0, |d| d.child(button("sh-export", "Export snapshot…", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.export_balance_snapshot(cx);
                    cx.notify();
                }))).child(button("sh-reload", "Refresh from Unity", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(sheet) = this.balance.sheet.as_ref() {
                        this.open_data_sheet(sheet.type_name.clone(), sheet.csv_rel.clone(), true, cx);
                    }
                    cx.notify();
                }))))
                .when(docked && changes > 0 && sh.review.is_none(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Validate the draft to enable Apply.")))
                .child(button("sh-revert", "Revert edits", WARN).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(sh) = this.balance.sheet.as_mut() {
                        sh.table = sh.original.clone();
                        sh.review = None;
                        sh.sort = None;
                        sh.sel = None;
                        sh.result = None;
                        sh.errors.clear();
                        sh.validation_changes.clear();
                    }
                    cx.notify();
                })))
            })
            .when(busy, |d| d.child(chip("working…", WARN)))
            .when(!busy, |d| d.child(button("sh-close", if docked { "Back to Balance" } else { "Close" }, MUTED)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.balance.sheet = None;
                    cx.notify();
                }))));
        let editor = div()
            .flex()
            .when(docked, |d| d.flex_col())
            .gap_2()
            .child(div().text_xs().text_color(rgb(MUTED)).child(editing.unwrap_or_else(|| "Select a cell to edit".into())))
            .when(!busy, |d| d.child(div().flex_1().min_w_0().child(self.balance.cell.clone())));
        let feedback = div()
            .id("balance-validation")
            .max_h(px(150.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(sh.result.clone(), |d, r| d.child(div().text_xs().text_color(rgb(if sh.errors.is_empty() { OK } else { WARN })).child(r)))
            .children(sh.validation_changes.iter().map(|change| div().text_xs().text_color(rgb(TEXT)).child(change.clone())))
            .children(sh.errors.iter().take(30).map(|e| div().text_xs().text_color(rgb(ERR)).child(e.clone())));
        let footer = div().flex().flex_col().gap_1()
            .when(!sh.skipped.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("not editable here: {}", sh.skipped.join(", ")))))
            .when(more > 0, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{more} more row(s) in the Unity table"))));
        let width = NAME_W + CELL_W * cols.len() as f32;
        let sheet = div()
            .id("balance-sheet")
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(top)
            .child(editor)
            .when(sh.result.is_some() || !sh.errors.is_empty(), |d| d.child(feedback))
            .child(
                div()
                    .id("sheet-grid")
                    .min_w_0()
                    .min_h_0()
                    .when(docked, |d| d.h(px(260.)).flex_none())
                    .when(!docked, |d| d.flex_1())
                    .overflow_scroll()
                    .child(div().w(px(width)).flex().flex_col().child(header).child(stats).child(rows)),
            )
            .child(footer);
        if docked {
            div().min_w_0().child(sheet)
        } else {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .bg(rgba(0x000000b0))
                .occlude()
                .p_4()
                .flex()
                .child(sheet.flex_1().occlude())
        }
    }
}

// ---------------------------------------------------------------------- charts

/// Vertical p10–p90 bands with a p50 tick, one column per point.
fn band_chart(id: &str, points: &[Percentiles], color: u32) -> impl IntoElement {
    const H: f32 = 72.0;
    let max = points.iter().map(|p| p.p90).fold(f64::NEG_INFINITY, f64::max);
    let min = points.iter().map(|p| p.p10).fold(f64::INFINITY, f64::min).min(0.0);
    let span = (max - min).max(1e-9);
    let y = |v: f64| (H as f64 * (1.0 - (v - min) / span)) as f32;
    let n = points.len().max(1);
    let w = (480.0 / n as f32).clamp(3.0, 24.0);
    let mut row = div().id(SharedString::from(id.to_owned())).flex().items_end().gap(px(1.0)).h(px(H)).border_b_1().border_color(rgb(BORDER));
    for p in points {
        let (top, bottom, mid) = (y(p.p90), y(p.p10), y(p.p50));
        row = row.child(
            div()
                .relative()
                .w(px(w))
                .h(px(H))
                .child(div().absolute().left_0().w(px(w)).top(px(top)).h(px((bottom - top).max(1.0))).bg(rgba((color << 8) | 0x55)))
                .child(div().absolute().left_0().w(px(w)).top(px(mid)).h(px(2.0)).bg(rgb(color))),
        );
    }
    div()
        .flex()
        .flex_col()
        .child(row)
        .child(div().flex().justify_between().text_xs().text_color(rgb(MUTED)).child(fmt_num(min)).child(format!("max p90 {}", fmt_num(max))))
}

fn report_view(r: &SimReport) -> impl IntoElement {
    let mut d = div().flex().flex_col().gap_1().child(
        div()
            .text_xs()
            .text_color(rgb(MUTED))
            .child(format!("{} — {} players × {} sessions (seed {}), median session {} min", r.name, r.players, r.sessions, r.seed, fmt_num(r.session_minutes.p50))),
    );
    for w in &r.warnings {
        d = d.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
    }
    if r.max_level > 1 {
        let last = r.level_by_session.last().cloned().unwrap_or_default();
        d = d
            .child(section(format!("Level by session (p10–p90, median tick) — after {}: median {}", r.sessions, fmt_num(last.p50))))
            .child(band_chart("lvl", &r.level_by_session, ACCENT));
        let milestones: Vec<String> = r
            .levels
            .iter()
            .filter(|l| l.level % 5 == 0 || l.level == 2 || l.reached < 1.0)
            .take(10)
            .map(|l| if l.reached > 0.0 { format!("L{} {} min ({:.0}%)", l.level, fmt_num(l.minutes.p50), l.reached * 100.0) } else { format!("L{} not reached", l.level) })
            .collect();
        d = d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("time to level (median): {}", milestones.join(" · "))));
    }
    for c in &r.currencies {
        d = d
            .child(section(format!("{} balance by session — earned {} / spent {} (median per player)", c.currency, fmt_num(c.earned.p50), fmt_num(c.spent.p50))))
            .child(band_chart(&format!("cur-{}", c.currency), &c.by_session, OK));
    }
    for t in &r.drops {
        d = d.child(section(format!("{} — {} rolls/player (median)", t.table, fmt_num(t.rolls.p50))));
        for it in &t.items {
            let w = (it.share * 300.0).max(1.0) as f32;
            d = d.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(150.)).text_xs().overflow_hidden().child(format!("{} ({})", it.item, it.rarity)))
                    .child(div().w(px(w)).h(px(8.)).bg(rgb(WARN)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.1}% · {:.0}% of players", it.share * 100.0, it.players_with * 100.0))),
            );
        }
        if let (Some(share), Some(first)) = (t.pity_share, &t.rolls_to_first_pity_rarity) {
            d = d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("pity: {:.0}% of the guaranteed rarity came from the timer · first one after {} rolls (median)", share * 100.0, fmt_num(first.p50))));
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn labels_and_numbers() {
        assert_eq!(asset_label("Assets/_Project/Data/Weapons/Sword.asset"), "Sword");
        assert_eq!(fmt_num(12.0), "12");
        assert_eq!(fmt_num(1.256), "1.26");
        assert_eq!(fmt_num(15234.7), "15235");
    }

    #[test]
    fn balance_snapshot_preserves_exact_bytes_and_existing_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("balance.CSV");
        let csv = "guid,path,label\n1,Assets/Foo.asset,\"a,b\"\n";
        write_balance_snapshot(&path, csv).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), csv.as_bytes());
        let error = write_balance_snapshot(&path, "other data").unwrap_err();
        assert!(error.to_string().contains("already exists"));
        assert_eq!(std::fs::read(&path).unwrap(), csv.as_bytes());
        assert!(write_balance_snapshot(&folder.path().join("wrong.txt"), csv).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn validation_drafts_are_unique_and_removed_when_released() {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("Library")).unwrap();
        let (first, first_path) = validation_csv(project.path(), "first draft").unwrap();
        let (second, second_path) = validation_csv(project.path(), "second draft").unwrap();
        assert_ne!(first_path, second_path);
        let first_path = project.path().join(first_path);
        let second_path = project.path().join(second_path);
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "first draft");
        assert_eq!(fs::read_to_string(&second_path).unwrap(), "second draft");
        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.exists());
        drop(second);
        assert!(!second_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn validation_refuses_a_redirected_library() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), project.path().join("Library")).unwrap();
        assert!(validation_csv(project.path(), "draft").is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
