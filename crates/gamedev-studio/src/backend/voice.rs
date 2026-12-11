//! Voice Quick Edit glue: where whisper.cpp / the model live on this machine, the one-time
//! install (explicit click), and running a transcription off the UI thread.

use super::Backend;
use anyhow::{bail, Result};
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::events::Level;
use studio_core::voice::{self as v, VoiceBackend, VoiceConfig};
use studio_media::voice::Recording;

/// Game-dev vocabulary hint for the OpenAI backend (improves spelling of engine terms).
const OPENAI_PROMPT: &str = "Unity game development: prefab, ScriptableObject, MonoBehaviour, NavMesh, Rigidbody, collider, shader, URP, Cinemachine, Input System, UI Toolkit, jump height, Quick Edit.";

#[derive(Debug, Clone, Default)]
pub struct VoiceStatus {
    pub whisper_cli: Option<PathBuf>,
    pub model: Option<PathBuf>,
    pub openai_key: bool,
}

impl VoiceStatus {
    /// Ready to transcribe with the configured backend (else: why not).
    pub fn ready(&self, cfg: &VoiceConfig) -> std::result::Result<(), String> {
        match cfg.backend {
            VoiceBackend::Local if self.whisper_cli.is_none() => Err("whisper.cpp is not installed — Settings → Voice → Install local speech-to-text".into()),
            VoiceBackend::Local if self.model.is_none() => Err(format!("the {} model is not downloaded — Settings → Voice → Install local speech-to-text", cfg.local_model)),
            VoiceBackend::Openai if !self.openai_key => Err("OPENAI_API_KEY is not set — add it in Toolchain → API keys".into()),
            _ => Ok(()),
        }
    }
}

/// `whisper-cli`: the configured path, the studio's own install (Windows), then PATH/Homebrew.
pub fn find_whisper_cli(cfg: &VoiceConfig) -> Option<PathBuf> {
    if let Some(p) = cfg.whisper_cli.clone().filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = v::whisper_tool_dir().map(|d| d.join(v::WHISPER_CLI_WINDOWS.exe)).filter(|p| cfg!(windows) && p.is_file()) {
        return Some(p);
    }
    super::caps::find_tool(&v::WHISPER_BREW)
}

fn system_recipe(t: &studio_core::capabilities::SystemTool) -> Option<toolchain_manager::InstallRecipe> {
    let pkg = toolchain_manager::SystemPackage { winget: t.winget, brew_formula: t.brew_formula, brew_cask: t.brew_cask };
    toolchain_manager::system_package_recipe(t.exe, t.title, &pkg, toolchain_manager::Platform::current())
}

/// Recipes for local speech-to-text on this machine (only what is missing).
pub fn install_recipes(cfg: &VoiceConfig) -> Result<Vec<toolchain_manager::InstallRecipe>> {
    use toolchain_manager::{InstallRecipe, InstallStep};
    let downloads = toolchain_manager::studio_home().map(|h| h.join("downloads")).unwrap_or_else(std::env::temp_dir);
    let mut out = vec![];
    if find_whisper_cli(cfg).is_none() {
        if cfg!(windows) {
            let d = &v::WHISPER_CLI_WINDOWS;
            let file_name = format!("whisper.cpp-{}.zip", d.version);
            let dest = v::whisper_tool_dir().ok_or_else(|| anyhow::anyhow!("no studio data dir"))?;
            out.push(InstallRecipe {
                tool_id: "whisper.cpp".into(),
                title: format!("whisper.cpp {} (local speech-to-text, MIT)", d.version),
                steps: vec![
                    InstallStep::DownloadVerified { url: d.url.into(), sha256: d.sha256.into(), file_name: file_name.clone(), dest_dir: downloads.clone() },
                    InstallStep::ExtractZip {
                        archive: downloads.join(&file_name),
                        include: v::WHISPER_WINDOWS_INCLUDE.iter().map(|s| s.to_string()).collect(),
                        strip_root: true,
                        dest_dir: dest,
                    },
                ],
                requires_confirmation: true,
                unverified: false,
                post_install_manual_steps: vec![],
            });
        } else if let Some(r) = system_recipe(&v::WHISPER_BREW) {
            out.push(r);
        } else {
            bail!("install whisper.cpp yourself ({}) or set its path in Settings → Voice", v::WHISPER_BREW.install_hint());
        }
    }
    let m = v::whisper_model(&cfg.local_model).ok_or_else(|| anyhow::anyhow!("unknown model {}", cfg.local_model))?;
    if v::whisper_model_path(m).is_none_or(|p| !p.is_file()) {
        let dir = v::whisper_models_dir().ok_or_else(|| anyhow::anyhow!("no studio data dir"))?;
        out.push(InstallRecipe {
            tool_id: format!("whisper-model-{}", m.id),
            title: format!("Whisper model {}", m.title),
            steps: vec![InstallStep::DownloadVerified { url: m.url.into(), sha256: m.sha256.into(), file_name: m.file.into(), dest_dir: dir }],
            requires_confirmation: true,
            unverified: false,
            post_install_manual_steps: vec![],
        });
    }
    Ok(out)
}

impl Backend {
    pub fn voice_status(&self) -> VoiceStatus {
        let cfg = self.config().voice;
        VoiceStatus {
            whisper_cli: find_whisper_cli(&cfg),
            model: v::whisper_model(&cfg.local_model).and_then(v::whisper_model_path).filter(|p| p.is_file()),
            openai_key: self.vault.get(v::OPENAI_KEY).ok().flatten().is_some(),
        }
    }

    /// Install whisper.cpp + the model (explicit click; once per machine).
    pub fn install_voice(self: &Arc<Self>) {
        let cfg = self.config().voice;
        let recipes = match install_recipes(&cfg) {
            Ok(r) => r,
            Err(e) => return self.log(Level::Error, "voice", format!("{e:#}")),
        };
        if recipes.is_empty() {
            return self.log(Level::Info, "voice", "local speech-to-text is already installed");
        }
        let this = self.clone();
        self.spawn("voice-install", async move {
            for r in recipes {
                this.log(Level::Info, "voice", format!("installing (once for this machine): {}", r.title));
                let tx = this.tx.clone();
                let sink = toolchain_manager::ProgressSink::new(move |p| {
                    if let toolchain_manager::InstallProgress::StepStarted { step, total, description } = &p {
                        let _ = tx.try_send(studio_core::events::StudioEvent::log(Level::Info, "install", format!("[{}/{total}] {description}", step + 1)));
                    }
                });
                let log = toolchain_manager::install(&r, &sink).await?;
                if !log.success {
                    let why = log.steps.iter().rev().find(|s| !s.success).and_then(|s| s.message.clone()).unwrap_or_default();
                    bail!("{} failed: {why}", r.title);
                }
                this.log(Level::Info, "voice", format!("done: {}", r.title));
            }
            Ok(())
        });
    }

    /// Transcribe on a blocking thread; the handle resolves to the cleaned transcript.
    pub fn transcribe(self: &Arc<Self>, rec: Recording) -> tokio::task::JoinHandle<Result<String>> {
        let cfg = self.config().voice;
        let status = self.voice_status();
        let key = if cfg.backend == VoiceBackend::Openai { self.vault.get(v::OPENAI_KEY).ok().flatten() } else { None };
        self.rt.spawn_blocking(move || {
            status.ready(&cfg).map_err(anyhow::Error::msg)?;
            let lang = cfg.effective_language();
            match cfg.backend {
                VoiceBackend::Local => {
                    let (exe, model) = (status.whisper_cli.unwrap(), status.model.unwrap());
                    studio_media::voice::transcribe_local(&exe, &model, &rec, lang.as_deref())
                }
                VoiceBackend::Openai => {
                    let key = key.ok_or_else(|| anyhow::anyhow!("OPENAI_API_KEY is not set"))?;
                    studio_media::voice::transcribe_openai(key.expose(), &cfg.openai_model, &rec, lang.as_deref(), Some(OPENAI_PROMPT))
                }
            }
        })
    }
}
