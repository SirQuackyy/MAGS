//! Transfer is a read-only preview. A clean active scene does not prove the
//! state of every loaded scene, the remote, or the snapshot archive.
use super::*;
use studio_core::gitops::inspection::{LocalRisk, TransferRisk};

const AMBER: u32 = 0xffbe75;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnityRisk {
    Disconnected,
    Unconfirmed,
    Dirty,
    Playing,
    Busy,
    Untitled,
    Unverified,
    ActiveOnly,
}

impl UnityRisk {
    pub(super) fn inspect(e: &Editor) -> Self {
        use UnityRisk::*;
        if e.save_unconfirmed {
            return Unconfirmed;
        }
        if !e.connected {
            return Disconnected;
        }
        let state = &e.state;
        if state["dirty"] == true || state["selection"]["dirty"] == true {
            return Dirty;
        }
        if state["playing"] == true || state["paused"] == true {
            return Playing;
        }
        if e.busy || e.drag.is_some() || e.capture || e.document_watch.is_some() {
            return Busy;
        }
        if state["activeScene"] == "" {
            return Untitled;
        }
        if !e.modern
            || state["dirty"] != false
            || state["playing"] != false
            || state["paused"] != false
            || state["epoch"].as_str().is_none_or(str::is_empty)
            || state["sceneSet"].as_str().is_none_or(str::is_empty)
            || !state["activeScene"]
                .as_str()
                .is_some_and(|p| p.starts_with("Assets/") && p.ends_with(".unity"))
        {
            return Unverified;
        }
        ActiveOnly
    }

    fn blocks_manual_sync(self) -> bool {
        matches!(
            self,
            Self::Dirty
                | Self::Playing
                | Self::Busy
                | Self::Untitled
                | Self::Unconfirmed
                | Self::Unverified
        )
    }

    fn message(self) -> &'static str {
        match self {
            Self::Disconnected => {
                "Unity disconnected. Check for unsaved scenes before an incoming update."
            }
            Self::Unconfirmed => {
                "A Unity save is unconfirmed. Verify the scene in Unity before an update."
            }
            Self::Dirty => {
                "Unsaved scene changes in Unity. Save or resolve them before an incoming update."
            }
            Self::Playing => {
                "Unity is playing or paused. Stop Play and review the scene before an update."
            }
            Self::Busy => "Unity has an operation in progress. Wait for a fresh scene check.",
            Self::Untitled => "The open scene is untitled. Save it before an incoming update.",
            Self::Unverified => {
                "Unity cannot verify the open scenes. Check them before an incoming update."
            }
            Self::ActiveOnly => {
                "Active scene last reported clean. Other open scenes remain unverified."
            }
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn manual_sync_state(&self) -> Option<&Value> {
        self.editor.connected.then_some(&self.editor.state)
    }

    // This gate covers an explicit desktop request only. Background watch
    // and the adapter's own file/version checks are independent.
    pub(in crate::app) fn manual_sync_scene(
        &self,
        root: &std::path::Path,
    ) -> Option<(&'static str, bool)> {
        if !self.editor_visible() {
            return None;
        }
        let e = &self.editor;
        if e.link.as_ref().is_none_or(|v| v.root != root) {
            return Some(("Waiting for the selected project's Unity connection.", true));
        }
        let risk = UnityRisk::inspect(e);
        let message = match risk {
            UnityRisk::ActiveOnly => "Sync once will check all loaded scenes in Unity first.",
            UnityRisk::Unverified => {
                "Sync paused. Reconnect this project's Unity Editor or close it to sync offline."
            }
            _ => risk.message(),
        };
        Some((message, risk.blocks_manual_sync()))
    }
}

pub(super) fn warnings(repo: &RepositoryStatus, e: &Editor) -> Div {
    let mut panel = col().gap_1().flex_none();
    let warning = |text: &str| label(text.to_owned()).text_color(rgb(AMBER));
    if e.repo_pending
        || e.repo_checked
            .is_none_or(|when| when.elapsed() > Duration::from_secs(15))
    {
        panel = panel.child(warning(
            "Git evidence is refreshing or stale. Check again before acting.",
        ));
    }
    let dirty = repo
        .details
        .as_ref()
        .and_then(|d| d.changes.as_ref())
        .map(|(n, _)| *n);
    if repo.conflicts.is_some_and(|n| n > 0) {
        panel = panel.child(warning(
            "Open Git conflicts block incoming changes. Review them in Conflicts.",
        ));
    } else if dirty.is_some_and(|n| n > 0) {
        panel = panel.child(warning(
            "Local changes could be overwritten. Review Changes before integrating.",
        ));
    } else if dirty.is_none() || repo.conflicts.is_none() {
        panel = panel.child(warning("Working files or conflicts could not be checked."));
    }
    if repo.upstream.is_some_and(|(a, b)| a > 0 && b > 0) {
        panel = panel.child(warning(
            "Branches have diverged. An incoming update cannot fast-forward.",
        ));
    }
    panel.child(warning(UnityRisk::inspect(e).message()))
}

fn detail(risk: LocalRisk) -> &'static str {
    match risk {
        LocalRisk::NoReportedChange => "no local change reported",
        LocalRisk::Staged => "staged edits at risk",
        LocalRisk::Working => "working edits at risk",
        LocalRisk::StagedAndWorking => "staged and working edits at risk",
        LocalRisk::Conflict => "unresolved conflict",
        LocalRisk::Untracked => "untracked file in the way",
        LocalRisk::Ignored => "ignored local file in the way",
        LocalRisk::Unsupported => "link, folder or unusual entry needs inspection",
        LocalRisk::Unknown => "local state unknown",
    }
}

impl Compare {
    pub(in crate::app::editor::repository) fn origin_warnings(
        repo: &RepositoryStatus,
        e: &Editor,
    ) -> Div {
        warnings(repo, e)
    }

    pub(in crate::app::editor::repository) fn origin_file_evidence(
        risk: TransferRisk,
        path: &str,
    ) -> (String, bool) {
        let mut details = format!("File — {}", detail(risk.file));
        if let Some(other) = risk.companion {
            let pair = if path.ends_with(".meta") {
                "Asset"
            } else {
                ".meta"
            };
            details.push_str(&format!("   ·   {pair} — {}", detail(other)));
        }
        let blocked = risk.file != LocalRisk::NoReportedChange
            || risk
                .companion
                .is_some_and(|p| p != LocalRisk::NoReportedChange);
        (details, blocked)
    }
}

pub(super) fn local_warning(value: Option<(TransferRisk, Instant)>, path: &str) -> Div {
    let Some((risk, when)) = value else {
        return label("Local overwrite risks are unknown. Compare again.").text_color(rgb(AMBER));
    };
    let mut panel = col().gap_1().flex_none();
    if risk.operation {
        panel = panel.child(
            label("A Git operation, lock or recovery is pending. Finish it before updating.")
                .text_color(rgb(AMBER)),
        );
    }
    let (status, blocked) = Compare::origin_file_evidence(risk, path);
    let details = format!("At comparison   ·   {status}");
    panel = panel.child(label(details).when(blocked, |d| d.text_color(rgb(AMBER))));
    if when.elapsed() > Duration::from_secs(15) {
        panel = panel
            .child(label("Previous local check. Compare again to refresh.").text_color(rgb(AMBER)));
    }
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_sync_is_paused_for_known_unsaved_or_unsettled_unity_edits() {
        use UnityRisk::*;
        for risk in [Dirty, Untitled, Unconfirmed, Playing, Busy, Unverified] {
            assert!(risk.blocks_manual_sync());
        }
        for risk in [Disconnected, ActiveOnly] {
            assert!(!risk.blocks_manual_sync());
            assert!(!risk.message().contains("all scenes clean"));
        }
    }

    #[test]
    fn an_active_scene_alone_cannot_authorize_overwriting_any_open_scene() {
        let mut e = Editor::default();
        e.state = json!({"epoch":"attached","dirty":false,"activeScene":"Assets/Open.unity","playing":false,
            "paused":false,"sceneSet":"opaque","selection":{"dirty":false}});
        let check = UnityRisk::inspect;
        assert_eq!(check(&e), UnityRisk::Disconnected);
        e.connected = true;
        assert_eq!(check(&e), UnityRisk::Unverified);
        e.modern = true;
        assert_eq!(check(&e), UnityRisk::ActiveOnly);
        assert!(check(&e).message().contains("unverified"));
        e.state["selection"]["dirty"] = json!(true);
        assert_eq!(check(&e), UnityRisk::Dirty);
        e.state["selection"]["dirty"] = json!(false);
        e.state["dirty"] = json!(true);
        assert_eq!(check(&e), UnityRisk::Dirty);
        e.state["dirty"] = Value::Null;
        assert_eq!(check(&e), UnityRisk::Unverified);
        e.state["dirty"] = json!(false);
        e.state["playing"] = json!(true);
        assert_eq!(check(&e), UnityRisk::Playing);
        e.state["playing"] = json!(false);
        e.busy = true;
        assert_eq!(check(&e), UnityRisk::Busy);
        e.busy = false;
        e.state["activeScene"] = json!("");
        assert_eq!(check(&e), UnityRisk::Untitled);
        e.connected = false;
        e.save_unconfirmed = true;
        assert_eq!(check(&e), UnityRisk::Unconfirmed);
    }
}
