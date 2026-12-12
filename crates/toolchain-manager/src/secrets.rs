//! Secrets for MCP servers (e.g. `TRIPO_API_KEY`), stored in the OS secret
//! store under service `gamedev-studio` — Windows Credential Manager (target
//! `<NAME>.gamedev-studio`) or the macOS login Keychain (generic password,
//! service `gamedev-studio`, account `<NAME>`) — and injected as environment
//! variables when the studio spawns `codex app-server`. Codex forwards them to
//! MCP servers that list them in `env_vars`, so no secret is ever written into
//! `.codex/config.toml`.
//!
//! On other builds (Linux) an in-memory store is used (with a warning) so the
//! app and tests still run; values do not persist.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;

use anyhow::{bail, Result};
use serde::Serialize;

/// Credential Manager / Keychain service name.
pub const SERVICE: &str = "gamedev-studio";

/// Built-in secret names and what they are for.
pub const KNOWN_SECRETS: &[(&str, &str)] = &[
    ("TRIPO_API_KEY", "Tripo 3D API key: image → 3D model (model_from_image, Asset Forge → Image → 3D) and the optional Tripo MCP"),
    ("ELEVENLABS_API_KEY", "ElevenLabs audio generation (Audio MCP)"),
    ("OPENAI_API_KEY", "OpenAI API key (not the ChatGPT sign-in): image_generate concept art / textures / sprites, and Voice Quick Edit's optional cloud transcription"),
    ("SKETCHFAB_API_TOKEN", "Sketchfab API token (Sketchfab → Settings → Password & API): download models in Asset Forge → External models / extmodels_import (search needs no token)"),
    ("POLYPIZZA_API_KEY", "Poly Pizza API key (poly.pizza account → API): search and import low-poly CC0 / CC-BY models"),
    ("BUTLER_API_KEY", "itch.io publishing (butler) — studio only, never given to agents"),
    ("STEAM_USERNAME", "Steam build account for steamcmd — studio only (password asked at publish time)"),
    ("ANDROID_KEYSTORE_PASS", "Android keystore password for signed builds — studio only"),
    ("ANDROID_KEYALIAS_PASS", "Android key alias password for signed builds — studio only"),
];

/// Secrets the studio itself uses for explicit user actions (publishing, signed builds).
/// They are stored like the others but **never** injected into agent (`codex app-server`)
/// environments, so no agent can publish or sign on its own.
pub const STUDIO_ONLY_SECRETS: &[&str] = &["BUTLER_API_KEY", "STEAM_USERNAME", "ANDROID_KEYSTORE_PASS", "ANDROID_KEYALIAS_PASS"];

/// A secret value whose `Debug`/`Display` never reveal it.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The raw value. Only call this at the point of use (env injection).
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Listing entry (never contains the value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretInfo {
    pub name: String,
    pub description: String,
    pub is_set: bool,
}

/// Environment pairs for a child process. `Debug` redacts values; pass it
/// straight to `Command::envs`.
#[derive(Clone, Default)]
pub struct SecretEnv(Vec<(String, String)>);

impl SecretEnv {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Borrowing iterator of `(name, value)`.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

impl IntoIterator for SecretEnv {
    type Item = (String, String);
    type IntoIter = std::vec::IntoIter<(String, String)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl fmt::Debug for SecretEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(k, _)| (k, "<redacted>")))
            .finish()
    }
}

enum Backend {
    /// Windows Credential Manager or the macOS Keychain (keyring v3).
    #[cfg(any(windows, target_os = "macos"))]
    Native,
    Memory(Mutex<BTreeMap<String, String>>),
}

/// Secret store: Windows Credential Manager on Windows, the Keychain on macOS,
/// memory elsewhere.
pub struct SecretsVault {
    backend: Backend,
    extra_names: Vec<String>,
}

impl fmt::Debug for SecretsVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let backend = match &self.backend {
            #[cfg(windows)]
            Backend::Native => "credential-manager",
            #[cfg(target_os = "macos")]
            Backend::Native => "keychain",
            Backend::Memory(_) => "memory",
        };
        f.debug_struct("SecretsVault").field("backend", &backend).finish_non_exhaustive()
    }
}

/// Valid secret names look like environment variables: `[A-Z][A-Z0-9_]{0,63}`.
fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_uppercase()
        && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !ok {
        bail!("invalid secret name {name:?} (expected A-Z, 0-9, _; starting with a letter)");
    }
    Ok(())
}

impl SecretsVault {
    /// The platform vault (Credential Manager on Windows, Keychain on macOS).
    pub fn new(extra_names: Vec<String>) -> Self {
        #[cfg(any(windows, target_os = "macos"))]
        {
            Self { backend: Backend::Native, extra_names }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            tracing::warn!(
                "secrets vault: no OS secret store on this platform (Windows Credential Manager / macOS Keychain); using a non-persistent in-memory store"
            );
            Self::in_memory(extra_names)
        }
    }

    /// Non-persistent store (tests, Linux hosts).
    pub fn in_memory(extra_names: Vec<String>) -> Self {
        Self { backend: Backend::Memory(Mutex::new(BTreeMap::new())), extra_names }
    }

    /// Whether values persist across restarts.
    pub fn is_persistent(&self) -> bool {
        !matches!(self.backend, Backend::Memory(_))
    }

    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        validate_name(name)?;
        if value.is_empty() {
            bail!("refusing to store an empty value for {name}");
        }
        match &self.backend {
            #[cfg(any(windows, target_os = "macos"))]
            Backend::Native => {
                keyring::Entry::new(SERVICE, name)?.set_password(value)?;
            }
            Backend::Memory(m) => {
                m.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into(), value.into());
            }
        }
        tracing::info!(secret = name, "secret stored");
        Ok(())
    }

    pub fn get(&self, name: &str) -> Result<Option<SecretString>> {
        validate_name(name)?;
        match &self.backend {
            #[cfg(any(windows, target_os = "macos"))]
            Backend::Native => match keyring::Entry::new(SERVICE, name)?.get_password() {
                Ok(v) => Ok(Some(SecretString(v))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(e.into()),
            },
            Backend::Memory(m) => Ok(m
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .cloned()
                .map(SecretString)),
        }
    }

    /// Delete; returns whether something was deleted.
    pub fn delete(&self, name: &str) -> Result<bool> {
        validate_name(name)?;
        let deleted = match &self.backend {
            #[cfg(any(windows, target_os = "macos"))]
            Backend::Native => match keyring::Entry::new(SERVICE, name)?.delete_credential() {
                Ok(()) => true,
                Err(keyring::Error::NoEntry) => false,
                Err(e) => return Err(e.into()),
            },
            Backend::Memory(m) => m.lock().unwrap_or_else(|e| e.into_inner()).remove(name).is_some(),
        };
        if deleted {
            tracing::info!(secret = name, "secret deleted");
        }
        Ok(deleted)
    }

    /// Known names (built-in + configured extras) and whether each is set.
    pub fn list_known(&self) -> Vec<SecretInfo> {
        let mut out: Vec<SecretInfo> = KNOWN_SECRETS
            .iter()
            .map(|(n, d)| ((*n).to_string(), (*d).to_string()))
            .chain(
                self.extra_names
                    .iter()
                    .filter(|n| validate_name(n).is_ok())
                    .filter(|n| !KNOWN_SECRETS.iter().any(|(k, _)| k == n))
                    .map(|n| (n.clone(), "user-defined".to_string())),
            )
            .map(|(name, description)| {
                let is_set = matches!(self.get(&name), Ok(Some(_)));
                SecretInfo { name, description, is_set }
            })
            .collect();
        out.dedup_by(|a, b| a.name == b.name);
        out
    }
}

/// Environment for `codex app-server`: every requested secret that is set.
/// Missing or invalid names are skipped (logged by name only); [`STUDIO_ONLY_SECRETS`] are
/// always skipped.
pub fn secret_env(vault: &SecretsVault, names: &[&str]) -> SecretEnv {
    let mut out = Vec::new();
    for name in names {
        if STUDIO_ONLY_SECRETS.contains(name) {
            continue;
        }
        match vault.get(name) {
            Ok(Some(v)) => out.push(((*name).to_string(), v.0)),
            Ok(None) => tracing::debug!(secret = *name, "secret not set; not injected"),
            Err(e) => tracing::warn!(secret = *name, error = %e, "secret lookup failed"),
        }
    }
    SecretEnv(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_vault_roundtrip_and_redaction() {
        let v = SecretsVault::in_memory(vec!["MY_TOOL_KEY".into(), "bad name".into()]);
        assert!(!v.is_persistent());
        v.set("TRIPO_API_KEY", "tsk_live_123").unwrap();
        let got = v.get("TRIPO_API_KEY").unwrap().unwrap();
        assert_eq!(got.expose(), "tsk_live_123");
        assert!(!format!("{got:?} {got}").contains("tsk_live"));

        let env = secret_env(&v, &["TRIPO_API_KEY", "ELEVENLABS_API_KEY"]);
        assert_eq!(env.names().collect::<Vec<_>>(), vec!["TRIPO_API_KEY"]);
        assert!(!format!("{env:?}").contains("tsk_live"));
        assert!(!format!("{v:?}").contains("tsk_live"));
        let pairs: Vec<(String, String)> = env.into_iter().collect();
        assert_eq!(pairs, vec![("TRIPO_API_KEY".into(), "tsk_live_123".into())]);

        v.set("BUTLER_API_KEY", "itch_secret").unwrap();
        let env = secret_env(&v, &["TRIPO_API_KEY", "BUTLER_API_KEY"]);
        assert_eq!(env.names().collect::<Vec<_>>(), vec!["TRIPO_API_KEY"], "studio-only secrets never reach agents");
        assert_eq!(v.get("BUTLER_API_KEY").unwrap().unwrap().expose(), "itch_secret");
        v.delete("BUTLER_API_KEY").unwrap();

        let known = v.list_known();
        let names: Vec<_> = known.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, vec!["TRIPO_API_KEY", "ELEVENLABS_API_KEY", "OPENAI_API_KEY", "SKETCHFAB_API_TOKEN", "POLYPIZZA_API_KEY", "BUTLER_API_KEY", "STEAM_USERNAME", "ANDROID_KEYSTORE_PASS", "ANDROID_KEYALIAS_PASS", "MY_TOOL_KEY"]);
        assert!(known[0].is_set && !known[1].is_set);

        assert!(v.delete("TRIPO_API_KEY").unwrap());
        assert!(!v.delete("TRIPO_API_KEY").unwrap());
        assert!(v.get("TRIPO_API_KEY").unwrap().is_none());
        assert!(v.set("lower", "x").is_err());
        assert!(v.set("OK_NAME", "").is_err());
    }
}
