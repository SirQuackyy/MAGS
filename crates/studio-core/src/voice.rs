//! Voice Quick Edit settings and the pinned speech-to-text downloads.
//!
//! Push-to-talk records the default microphone into memory (16 kHz mono WAV, ≤ 60 s) and a
//! transcription backend turns it into text that lands in the prompt box for review:
//!
//! * **local** (default) — whisper.cpp's `whisper-cli` with a ggml model, both installed once
//!   per machine into the studio data dir (Windows: the pinned official release zip; macOS:
//!   Homebrew `whisper.cpp`). Audio never leaves the machine.
//! * **openai** — opt-in: the recording is uploaded to OpenAI's `/v1/audio/transcriptions`
//!   with the user's `OPENAI_API_KEY` (from Credential Manager / Keychain).
//!
//! Capture, DSP, WAV encoding and the transcription calls live in `studio_media::voice`.

use crate::capabilities::{PinnedDownload, SystemTool};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceBackend {
    /// whisper.cpp on this machine (nothing is uploaded).
    #[default]
    Local,
    /// OpenAI transcription API (the recording is sent to OpenAI).
    Openai,
}

impl VoiceBackend {
    pub fn label(self) -> &'static str {
        match self {
            VoiceBackend::Local => "Local (whisper.cpp — audio stays on this machine)",
            VoiceBackend::Openai => "OpenAI API (audio is sent to OpenAI)",
        }
    }
}

/// `[voice]` in the studio config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub backend: VoiceBackend,
    /// Local model id from [`WHISPER_MODELS`] (`base.en`, `small.en`).
    pub local_model: String,
    /// OpenAI transcription model (`gpt-transcribe` is the current recommendation).
    pub openai_model: String,
    /// ISO-639-1 language hint (`en`); empty = auto-detect (multilingual models only).
    pub language: String,
    /// gpui keystroke held for push-to-talk, e.g. `ctrl-shift-space` (`cmd-shift-space` on macOS).
    pub push_to_talk: String,
    /// Send the transcript as a Quick Edit as soon as the key is released (off: review first).
    pub send_on_release: bool,
    /// Recording cap in seconds (1..=120).
    pub max_seconds: u32,
    /// Explicit path to `whisper-cli` (otherwise the installed copy / PATH / Homebrew).
    pub whisper_cli: Option<PathBuf>,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            backend: VoiceBackend::Local,
            local_model: "base.en".into(),
            openai_model: OPENAI_DEFAULT_MODEL.into(),
            language: "en".into(),
            push_to_talk: default_push_to_talk().into(),
            send_on_release: false,
            max_seconds: 60,
            whisper_cli: None,
        }
    }
}

pub fn default_push_to_talk() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-shift-space"
    } else {
        "ctrl-shift-space"
    }
}

impl VoiceConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        if !(1..=120).contains(&self.max_seconds) {
            anyhow::bail!("voice.max_seconds must be 1..=120");
        }
        if whisper_model(&self.local_model).is_none() {
            anyhow::bail!("voice.local_model must be one of {:?}", WHISPER_MODELS.iter().map(|m| m.id).collect::<Vec<_>>());
        }
        if self.push_to_talk.trim().is_empty() {
            anyhow::bail!("voice.push_to_talk must name a key (e.g. {})", default_push_to_talk());
        }
        if !self.language.is_empty() && !(self.language.len() == 2 && self.language.chars().all(|c| c.is_ascii_lowercase())) {
            anyhow::bail!("voice.language must be a two-letter ISO-639-1 code (or empty for auto)");
        }
        Ok(())
    }

    /// The language actually sent to the backend: English-only models are always `en`.
    pub fn effective_language(&self) -> Option<String> {
        if self.backend == VoiceBackend::Local && self.local_model.ends_with(".en") {
            return Some("en".into());
        }
        (!self.language.is_empty()).then(|| self.language.clone())
    }
}

/// Current OpenAI speech-to-text model for recorded audio (developers.openai.com, Dec 2026:
/// "Start with gpt-transcribe"; whisper-1 / gpt-4o-*-transcribe are marked deprecated).
pub const OPENAI_DEFAULT_MODEL: &str = "gpt-transcribe";
pub const OPENAI_TRANSCRIPTIONS_URL: &str = "https://api.openai.com/v1/audio/transcriptions";
pub const OPENAI_KEY: &str = "OPENAI_API_KEY";

/// whisper.cpp v1.9.2 (MIT): the newest tagged release with prebuilt Windows binaries
/// (v1.9.3–v1.9.6 ship source only). SHA-256 matches GitHub's published asset digest.
/// Only the CLI and the DLLs it loads are extracted — never `whisper-server.exe` or the other
/// example programs.
pub static WHISPER_CLI_WINDOWS: PinnedDownload = PinnedDownload {
    name: "whisper.cpp",
    version: "1.9.2",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/whisper-bin-x64.zip",
    sha256: "49dcc16de826f20bd53d44f947a1ae49dfa81f86cad67a64d80820cb192d674a",
    member: "Release/whisper-cli.exe",
    exe: "whisper-cli.exe",
    license: "MIT",
};

/// Files installed on Windows (names inside the archive's `Release/` folder): the CLI, the
/// whisper/ggml libraries it links and the per-CPU ggml backends it loads at run time.
pub const WHISPER_WINDOWS_INCLUDE: &[&str] = &[
    "whisper-cli.exe",
    "whisper.dll",
    "ggml.dll",
    "ggml-base.dll",
    "ggml-cpu-x64.dll",
    "ggml-cpu-sse42.dll",
    "ggml-cpu-sandybridge.dll",
    "ggml-cpu-haswell.dll",
    "ggml-cpu-skylakex.dll",
    "ggml-cpu-cannonlake.dll",
    "ggml-cpu-cascadelake.dll",
    "ggml-cpu-icelake.dll",
    "ggml-cpu-alderlake.dll",
];

/// macOS: Homebrew formula `whisper.cpp` (formerly `whisper-cpp`) installs `whisper-cli`.
pub static WHISPER_BREW: SystemTool = SystemTool {
    title: "whisper.cpp (local speech-to-text)",
    winget: None,
    brew_formula: Some("whisper.cpp"),
    brew_cask: None,
    exe: "whisper-cli",
    mac_app_exe: None,
};

/// A ggml Whisper model, pinned to a commit of huggingface.co/ggerganov/whisper.cpp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperModel {
    pub id: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    pub title: &'static str,
}

/// Hashes are the Git-LFS object ids at commit 5359861c (verified by download, Dec 2026).
pub const WHISPER_MODELS: &[WhisperModel] = &[
    WhisperModel {
        id: "base.en",
        file: "ggml-base.en.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin",
        sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
        bytes: 147_964_211,
        title: "base.en (148 MB, fast, English)",
    },
    WhisperModel {
        id: "small.en",
        file: "ggml-small.en.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.en.bin",
        sha256: "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
        bytes: 487_614_201,
        title: "small.en (488 MB, more accurate, English)",
    },
];

pub fn whisper_model(id: &str) -> Option<&'static WhisperModel> {
    WHISPER_MODELS.iter().find(|m| m.id == id)
}

/// `<data dir>/tools/whisper.cpp-<version>/` (Windows install target; shared by all projects).
pub fn whisper_tool_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("tools").join(format!("whisper.cpp-{}", WHISPER_CLI_WINDOWS.version)))
}

/// `<data dir>/models/whisper/` (shared by all projects).
pub fn whisper_models_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("models").join("whisper"))
}

pub fn whisper_model_path(m: &WhisperModel) -> Option<PathBuf> {
    whisper_models_dir().map(|d| d.join(m.file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex64(s: &str) -> bool {
        s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }

    #[test]
    fn pins_present_and_well_formed() {
        assert!(hex64(WHISPER_CLI_WINDOWS.sha256));
        assert!(WHISPER_CLI_WINDOWS.url.starts_with("https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/"));
        assert!(WHISPER_WINDOWS_INCLUDE.iter().all(|i| i.ends_with(".dll") || *i == "whisper-cli.exe"));
        assert!(!WHISPER_WINDOWS_INCLUDE.iter().any(|i| i.contains("server")), "never install the whisper HTTP server");
        assert_eq!(WHISPER_CLI_WINDOWS.member, format!("Release/{}", WHISPER_CLI_WINDOWS.exe));
        assert_eq!(WHISPER_BREW.brew_formula, Some("whisper.cpp"));
        assert_eq!(WHISPER_BREW.exe, "whisper-cli");
        for m in WHISPER_MODELS {
            assert!(hex64(m.sha256), "{}", m.id);
            assert!(m.url.starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c"), "{} must be commit-pinned", m.id);
            assert!(m.url.ends_with(m.file));
            assert!(m.bytes > 100_000_000);
        }
        assert!(whisper_model("base.en").is_some());
    }

    #[test]
    fn config_defaults_validate_and_round_trip() {
        let c = VoiceConfig::default();
        c.validate().unwrap();
        assert_eq!(c.backend, VoiceBackend::Local, "local transcription is the default");
        assert!(!c.send_on_release, "never auto-submit by default");
        assert_eq!(c.effective_language().as_deref(), Some("en"));
        let t = toml::to_string(&c).unwrap();
        let back: VoiceConfig = toml::from_str(&t).unwrap();
        assert_eq!(back, c);
        let partial: VoiceConfig = toml::from_str("backend = \"openai\"\nlanguage = \"\"").unwrap();
        assert_eq!(partial.backend, VoiceBackend::Openai);
        assert_eq!(partial.effective_language(), None);
        assert_eq!(partial.openai_model, OPENAI_DEFAULT_MODEL);
    }

    #[test]
    fn invalid_settings_are_rejected() {
        let mut c = VoiceConfig { max_seconds: 0, ..Default::default() };
        assert!(c.validate().is_err());
        c.max_seconds = 30;
        c.local_model = "huge".into();
        assert!(c.validate().is_err());
        c.local_model = "small.en".into();
        c.language = "English".into();
        assert!(c.validate().is_err());
        c.language = "fr".into();
        c.validate().unwrap();
        // English-only local models ignore the language hint
        assert_eq!(c.effective_language().as_deref(), Some("en"));
    }
}
