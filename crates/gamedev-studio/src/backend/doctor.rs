//! App side of the Doctor: fills [`DoctorInputs`] from a fresh toolchain scan and the settings,
//! adds the checks that need app-only crates (GPU preview adapter, capability tools, secret
//! names) and streams results into a shared [`DoctorRun`] the Setup tab renders.

use super::Backend;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use studio_core::doctor::{self, Check, DoctorInputs, Outcome, PendingCheck, Redactor};
use studio_core::events::{Level, StudioEvent};

/// State of the latest Doctor run (shared with the UI).
#[derive(Debug, Default, Clone)]
pub struct DoctorRun {
    pub running: bool,
    /// Scanning the toolchain before the checks start.
    pub preparing: bool,
    pub total: usize,
    /// Completion order while running; the fixed check order once finished.
    pub results: Vec<Check>,
    pub finished_ms: Option<i64>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, fallback: impl FnOnce(String) -> T) -> T {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| fallback(e.to_string()))
}

impl Backend {
    /// "Run Doctor": no-op while a run is in progress.
    pub fn run_doctor(self: &Arc<Self>, run: Arc<Mutex<DoctorRun>>) {
        {
            let mut r = run.lock().unwrap();
            if r.running {
                return;
            }
            *r = DoctorRun { running: true, preparing: true, ..Default::default() };
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let checks = this.doctor_checks().await;
            {
                let mut r = run.lock().unwrap();
                r.preparing = false;
                r.total = checks.len();
            }
            let _ = this.tx.try_send(StudioEvent::log(Level::Info, "doctor", format!("running {} checks…", checks.len())));
            let (tx, r2) = (this.tx.clone(), run.clone());
            let results = doctor::run_all(checks, move |c| {
                r2.lock().unwrap().results.push(c.clone());
                // detail strings never contain secret values (names only)
                let _ = tx.try_send(StudioEvent::log(Level::Debug, "doctor", format!("{} {} — {}", c.status.label(), c.title, c.detail)));
            })
            .await;
            let (p, w, f, _) = doctor::counts(&results);
            {
                let mut r = run.lock().unwrap();
                r.results = results;
                r.running = false;
                r.finished_ms = Some(studio_core::db::now_ms());
            }
            this.log(if f > 0 { Level::Warn } else { Level::Info }, "doctor", format!("{p} passed, {w} warning(s), {f} failure(s) — see Setup → Doctor"));
        });
    }

    /// Redacted plain-text report (secret values from the vault, e-mails and the home folder scrubbed).
    pub fn doctor_report(&self, checks: &[Check]) -> String {
        let values: Vec<String> = self.vault.list_known().into_iter().filter(|s| s.is_set).filter_map(|s| self.vault.get(&s.name).ok().flatten()).map(|v| v.expose().to_owned()).collect();
        doctor::report(checks, &Redactor::from_env(values))
    }

    async fn doctor_checks(self: &Arc<Self>) -> Vec<PendingCheck> {
        let cfg = self.config();
        let project = self.studio().map(|s| s.paths.root.clone());
        let status = {
            let (this, p) = (self.clone(), project.clone());
            tokio::task::spawn_blocking(move || this.scan(p.as_deref())).await.ok()
        };
        let inputs = DoctorInputs {
            project: project.clone(),
            codex_path: cfg.codex.path.clone().or_else(|| status.as_ref().and_then(|s| s.path_of("codex")).map(Into::into)),
            mcp_exe: cfg.studio_mcp_exe(),
            unity_editor: cfg.unity.editor_path.clone(),
            unity_editor_version: cfg.unity.version.clone(),
            unity_installed: status.as_ref().map(|s| s.unity_editors.iter().map(|e| e.version.clone()).collect()).unwrap_or_default(),
            blender: status.as_ref().and_then(|s| s.blender_installs.first()).map(|b| (b.path.clone(), b.version.clone())),
            blender_addon: status.as_ref().and_then(|s| s.get("blender-mcp-addon")).is_some_and(|i| i.is_ready()),
            blender_host: cfg.blender.host.clone(),
            blender_port: cfg.blender.port,
            git: status.as_ref().and_then(|s| s.path_of("git")).map(Into::into),
        };
        let mut checks = doctor::core_checks(&inputs);
        let s = Duration::from_secs;
        checks.push(doctor::pending("gpu", "GPU for asset previews", s(20), blocking(gpu_check, |e| Outcome::warn(format!("GPU probe crashed: {e}"), "Previews fall back to the CPU rasterizer."))));
        let this = self.clone();
        checks.push(doctor::pending("capabilities", "Tools for enabled capabilities", s(20), blocking(move || this.capabilities_check(project.as_deref()), |e| Outcome::warn(e, "Run Doctor again."))));
        let this = self.clone();
        checks.push(doctor::pending("secrets", "API keys", s(15), blocking(move || this.secrets_check(), |e| Outcome::warn(e, "Run Doctor again."))));
        let routes = studio_core::local_models::local_route_count(&cfg);
        checks.push(doctor::pending("local-models", "Local model server", s(15), studio_core::local_models::doctor_check(cfg.local_models.clone(), routes)));
        checks
    }

    fn capabilities_check(&self, project: Option<&std::path::Path>) -> Outcome {
        let Some(root) = project else { return Outcome::skip("no project open") };
        let status = self.capability_status(root);
        let enabled: Vec<_> = status.iter().filter(|(_, on, _, _)| *on).collect();
        if enabled.is_empty() {
            return Outcome::pass("no capabilities enabled for this project");
        }
        let missing: Vec<String> = enabled
            .iter()
            .flat_map(|(c, _, _, plan)| plan.iter().filter(|i| !i.done).map(move |i| format!("{}: {} {}", c.title, i.kind.to_lowercase(), i.label)))
            .collect();
        if missing.is_empty() {
            Outcome::pass(format!("{} enabled, everything installed", enabled.len()))
        } else {
            Outcome::warn(
                format!("{} missing — {}", missing.len(), missing.iter().take(4).cloned().collect::<Vec<_>>().join("; ") + if missing.len() > 4 { "; …" } else { "" }),
                "Settings → Capabilities → Sync (installs what you already consented to; others ask first).",
            )
        }
    }

    fn secrets_check(&self) -> Outcome {
        let known = self.vault.list_known();
        let set: Vec<&str> = known.iter().filter(|s| s.is_set).map(|s| s.name.as_str()).collect();
        let unset: Vec<&str> = known.iter().filter(|s| !s.is_set).map(|s| s.name.as_str()).collect();
        let store = toolchain_manager::Platform::current().secret_store_name();
        if !self.vault.is_persistent() {
            return Outcome::warn(format!("{store} unavailable — keys are kept for this session only"), "Keys must be re-entered after a restart on this machine.");
        }
        let mut d = if set.is_empty() { "no API keys stored".to_owned() } else { format!("stored: {}", set.join(", ")) };
        if !unset.is_empty() {
            d.push_str(&format!(" · not set (optional): {}", unset.join(", ")));
        }
        Outcome::pass(format!("{d} · in {store}"))
    }
}

fn gpu_check() -> Outcome {
    let p = studio_mesh::Previewer::new(true);
    if p.is_gpu() {
        Outcome::pass(format!("wgpu adapter: {}", p.backend_name()))
    } else {
        Outcome::warn(
            format!("no usable GPU adapter — previews use the CPU rasterizer ({})", p.backend_name()),
            "Previews still work (slower). Update the graphics driver if you expected GPU rendering.",
        )
    }
}
