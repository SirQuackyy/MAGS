//! Tier-2 per-asset review gate: accept & import, reject, send back.

use crate::blueprint::AssetKind;
use crate::db::{Db, ReviewItem, ReviewStatus};
use crate::guard::resolve_in_root;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum ReviewDecision {
    Accept,
    Reject { reason: String },
    SendBack { feedback: String },
}

pub fn sha256_file(p: &Path) -> Result<String> {
    let mut file=std::fs::File::open(p).with_context(||format!("reading {}",p.display()))?;
    let mut hasher=sha2::Sha256::new();
    let mut buf=[0u8;64*1024];
    loop {
        let n=std::io::Read::read(&mut file,&mut buf)?;
        if n==0{break;}
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b|format!("{b:02x}")).collect())
}

/// Destination under `Assets/_Project/<kind>/<idea>/…` for a staged path.
pub fn destination_for(kind: AssetKind, idea: &str, staged_rel: &str) -> Result<String> {
    let prefix = format!("_Staging/{idea}/{}/", kind.staging_dir());
    let tail = staged_rel
        .strip_prefix(&prefix)
        .with_context(|| format!("`{staged_rel}` is not under `{prefix}`"))?;
    if tail.split('/').any(|c| c == ".." || c.is_empty()) {
        bail!("invalid staged path `{staged_rel}`");
    }
    Ok(format!("{}/{idea}/{tail}", kind.destination_dir()))
}

/// Accept: move the staged file into `Assets/` inside the owning worktree and
/// commit it on the role branch. Unity imports it on its next refresh (the
/// engine also asks a live Editor to `asset_refresh`).
pub fn accept(db: &Db, id: i64) -> Result<(ReviewItem, String)> {
    db.import_pending(id, |item| import(item, id))
}

fn import(item: &ReviewItem, id:i64) -> Result<String> {
    let (src, _) = resolve_in_root(&item.worktree, &item.path)?;
    if !src.is_file() {
        bail!("staged file {} is missing", src.display());
    }
    if sha256_file(&src)? != item.sha256 {
        bail!("staged file changed after submission; ask the agent to resubmit");
    }
    let dest_rel = destination_for(item.kind, &item.idea_id, &item.path)?;
    let (dest, _) = resolve_in_root(&item.worktree, &dest_rel)?;
    std::fs::create_dir_all(dest.parent().unwrap())?;
    move_file(&src, &dest)?;
    // sidecar files staged next to the asset (e.g. .uss for .uxml, textures for .fbx) travel with it
    for sidecar in sidecars(&src) {
        if let Some(name) = sidecar.file_name() {
            let _ = move_file(&sidecar, &dest.parent().unwrap().join(name));
        }
    }
    // Deterministic GUIDs: every worktree that later imports this asset agrees on its ID.
    crate::unity_meta::ensure_added_metas(&item.worktree, "HEAD")?;
    crate::worktree::commit_all(&item.worktree, &format!("Accept {} for {} (review #{id})", dest_rel, item.idea_id))?;
    Ok(dest_rel)
}

pub(crate) fn sidecars(src: &Path) -> Vec<PathBuf> {
    let Some(stem) = src.file_stem().and_then(|s| s.to_str()) else { return vec![] };
    let Some(dir) = src.parent() else { return vec![] };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != src && p.is_file())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with(&format!("{stem}.")) || name.starts_with(&format!("{stem}_"))
        })
        .filter(|p| !matches!(p.extension().and_then(|e| e.to_str()), Some("json") | Some("png") if p.to_string_lossy().contains(".preview")))
        .collect()
}

fn move_file(src: &Path, dst: &Path) -> Result<()> {
    if std::fs::rename(src, dst).is_err() {
        std::fs::copy(src, dst)?;
        std::fs::remove_file(src)?;
    }
    Ok(())
}

pub fn reject(db: &Db, id: i64, reason: &str) -> Result<ReviewItem> {
    db.decide_review(id, ReviewStatus::Rejected, Some(reason), None)?;
    db.review_item(id)?.context("review item not found")
}

pub fn send_back(db: &Db, id: i64, feedback: &str) -> Result<ReviewItem> {
    db.decide_review(id, ReviewStatus::SentBack, Some(feedback), None)?;
    db.review_item(id)?.context("review item not found")
}

/// Turn injected into the owning agent's loop on "Send Back for Improvement".
pub fn feedback_prompt(item: &ReviewItem, feedback: &str) -> String {
    format!(
        "TIER-2 REVIEW: SENT BACK FOR IMPROVEMENT\n\
         Asset: `{path}` (kind {kind:?}, manifest id {asset}, revision {rev})\n\
         Human reviewer feedback:\n> {fb}\n\n\
         Automated gate report at submission:\n```json\n{report}\n```\n\
         Revise the asset in place under _Staging (same path), re-run the relevant checks, and call \
         submit_for_review again. Do not touch other assets unless the feedback asks you to.",
        path = item.path,
        kind = item.kind,
        asset = item.asset_id.as_deref().unwrap_or("-"),
        rev = item.revision,
        fb = feedback.replace('\n', "\n> "),
        report = serde_json::to_string_pretty(&item.auto_report).unwrap_or_default(),
    )
}

pub fn rejection_prompt(item: &ReviewItem, reason: &str) -> String {
    format!(
        "TIER-2 REVIEW: REJECTED\nAsset `{}` was rejected by the human reviewer: {reason}\n\
         Do not resubmit it. Record the reason in your MEMORY.md with memory_append if it reveals a reusable \
         convention, then finish with a summary.",
        item.path
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::Role;

    #[test]
    fn accept_moves_and_commits() {
        let repo = crate::worktree::tests::init_repo();
        let wt = repo.path();
        let idea = "idea-0003-crate";
        let staged = format!("_Staging/{idea}/models/props/crate.glb");
        std::fs::create_dir_all(wt.join(format!("_Staging/{idea}/models/props"))).unwrap();
        std::fs::write(wt.join(&staged), b"glb").unwrap();
        std::fs::write(wt.join(format!("_Staging/{idea}/models/props/crate_albedo.png")), b"png").unwrap();
        let db = Db::open_in_memory().unwrap();
        let sha = sha256_file(&wt.join(&staged)).unwrap();
        let id = db
            .insert_review_item(idea, Some("crate"), AssetKind::Model, Role::Modeling3d, wt, &staged, &serde_json::json!({"triangles": 900}), true, "", &[], &sha)
            .unwrap();
        let (item, dest) = accept(&db, id).unwrap();
        assert_eq!(dest, "Assets/_Project/Art/Models/idea-0003-crate/props/crate.glb");
        assert_eq!(item.status, ReviewStatus::Imported);
        assert!(wt.join(&dest).is_file());
        assert!(wt.join("Assets/_Project/Art/Models/idea-0003-crate/props/crate_albedo.png").is_file());
        assert!(wt.join(format!("{dest}.meta")).is_file(), "deterministic meta written");
        let log = crate::worktree::git(wt, &["log", "--oneline", "-1"]).unwrap();
        assert!(log.contains("Accept"));
        assert!(db.accepted_assets(idea).unwrap().contains("crate"));
        assert!(accept(&db, id).is_err(), "double accept rejected");
        assert!(feedback_prompt(&item, "less shiny").contains("less shiny"));
    }

    #[test]
    fn destination_rejects_escapes() {
        assert!(destination_for(AssetKind::Audio, "i", "_Staging/i/audio/../x.wav").is_err());
        assert!(destination_for(AssetKind::Audio, "i", "_Staging/j/audio/x.wav").is_err());
        assert_eq!(destination_for(AssetKind::Audio, "i", "_Staging/i/audio/x.wav").unwrap(), "Assets/_Project/Audio/i/x.wav");
    }
}
