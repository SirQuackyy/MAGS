//! A timeline link identifies one submitted revision without carrying a file
//! path, task arguments, or authority to approve it.
use super::*;
use crate::Role;
use anyhow::ensure;
use serde_json::Value;

const PREFIX: &str = "studio-review-submission: ";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SubmissionLink {
    id: i64,
    revision: i64,
    sha256: String,
}

impl SubmissionLink {
    pub fn from_item(item: &ReviewItem) -> Self {
        Self {
            id: item.id,
            revision: item.revision,
            sha256: item.sha256.clone(),
        }
    }

    pub fn from_result(tool: &str, payload: &Value) -> Option<Self> {
        let review = match tool {
            "submit_for_review" => payload,
            "model_from_image" | "extmodels_import" => payload.get("review")?,
            _ => return None,
        };
        if review["queued"] != true {
            return None;
        }
        let link = Self::parse(review.get("submissionReceipt")?.clone())?;
        (review["reviewItemId"].as_i64() == Some(link.id)).then_some(link)
    }

    fn parse(value: Value) -> Option<Self> {
        let link: Self = serde_json::from_value(value).ok()?;
        (link.id > 0
            && link.revision > 0
            && link.sha256.len() == 64
            && link.sha256.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(link)
    }

    pub fn event_line(&self) -> Option<String> {
        Some(format!("{PREFIX}{}\n", serde_json::to_string(self).ok()?))
    }

    pub fn in_event(body: &str) -> Option<Self> {
        let data = body.lines().next()?.strip_prefix(PREFIX)?;
        if data.len() > 256 {
            return None;
        }
        Self::parse(serde_json::from_str(data).ok()?)
    }

    fn matches(&self, item: &ReviewItem, idea: &str, role: Role, worktree: &Path) -> bool {
        self == &Self::from_item(item)
            && item.status != ReviewStatus::Superseded
            && item.idea_id == idea
            && item.role == role
            && item.worktree.is_absolute()
            && crate::guard::dunce_canonical(&item.worktree) == worktree
    }

    /// The selected managed thread supplies the workflow, role and checkout.
    /// Verify pending files before offering decisions. A closed decision can
    /// still be inspected when its original file is missing. The preview
    /// independently checks the recorded digest before decoding any bytes.
    pub fn resolve(&self, db: &Db, idea: &str, role: Role, worktree: &Path) -> Result<ReviewItem> {
        ensure!(worktree.is_absolute(), "Missing role checkout");
        let worktree = crate::guard::dunce_canonical(worktree);
        let row = db.review_item(self.id)?.context("Submission unavailable")?;
        ensure!(
            self.matches(&row, idea, role, &worktree),
            "Submission belongs to a different or superseded review"
        );
        let destination = destination_for(row.kind, idea, &row.path)?;
        if row.status == ReviewStatus::Imported {
            ensure!(row.destination.as_deref() == Some(destination.as_str()), "Invalid imported destination");
            ImportReceipt::read(db, &row)?;
        }
        if row.status != ReviewStatus::Pending {
            return Ok(row);
        }
        let (row, _, _) = verified_pending(db, self.id)?;
        ensure!(row.status == ReviewStatus::Pending, "Submission changed while being opened");
        ensure!(
            self.matches(&row, idea, role, &worktree),
            "Submission changed while being opened"
        );
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn closed_decisions_reopen_with_their_own_metadata_and_import_receipt() -> Result<()> {
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().canonicalize()?;
        let path = "_Staging/fixture/sprites/Icon.png";
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap())?;
        let db = Db::open_in_memory()?;
        let role = Role::UiDesign2d;
        let submit = || -> Result<i64> {
            std::fs::write(&file, b"fixture pixels")?;
            db.insert_review_item("fixture", None, AssetKind::Sprite, role, &root, path,
                &json!({}), true, "", &[], &sha256_file(&file)?)
        };

        let first = submit()?;
        let sent = send_back(&db, first, "Adjust the warm tones")?;
        let link = SubmissionLink::from_item(&sent);
        std::fs::remove_file(&file)?;
        let shown = link.resolve(&db, "fixture", role, &root)?;
        assert_eq!(shown.status, ReviewStatus::SentBack);
        assert_eq!(shown.feedback.as_deref(), Some("Adjust the warm tones"));

        let next = submit()?;
        let (imported, destination) = accept(&db, next)?;
        let accepted = SubmissionLink::from_item(&imported);
        let reopened = accepted.resolve(&db, "fixture", role, &root)?;
        let receipt = ImportReceipt::read(&db, &reopened)?.unwrap();
        assert_eq!(receipt.destination, destination);
        assert_eq!(receipt.commit, crate::worktree::git(&root, &["rev-parse", "HEAD"])?.trim());
        assert!(link.resolve(&db, "fixture", role, &root).is_err());
        assert!(accepted.resolve(&db, "other", role, &root).is_err());
        Ok(())
    }

    #[test]
    fn resolves_only_the_owned_pending_revision_and_matching_bytes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let path = "_Staging/fixture/sprites/Icon.png";
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, b"original fixture pixels")?;
        let sha = sha256_file(&file)?;
        let db = Db::open_in_memory()?;
        let role = Role::UiDesign2d;
        let submit = || {
            db.insert_review_item(
                "fixture",
                None,
                AssetKind::Sprite,
                role,
                &root,
                path,
                &json!({}),
                true,
                "",
                &[],
                &sha,
            )
        };
        let id = submit()?;
        let link = SubmissionLink::from_item(&db.review_item(id)?.unwrap());
        assert_eq!(link.resolve(&db, "fixture", role, &root)?.id, id);
        assert!(link.resolve(&db, "other", role, &root).is_err());
        assert!(link
            .resolve(&db, "fixture", Role::Modeling3d, &root)
            .is_err());
        assert!(link
            .resolve(&db, "fixture", role, root.parent().unwrap())
            .is_err());

        std::fs::write(&file, b"replacement bytes")?;
        assert!(link.resolve(&db, "fixture", role, &root).is_err());
        std::fs::write(&file, b"original fixture pixels")?;
        let next = submit()?;
        assert_ne!(id, next);
        assert!(link.resolve(&db, "fixture", role, &root).is_err());
        assert_eq!(db.review_item(next)?.unwrap().status, ReviewStatus::Pending);
        Ok(())
    }
}
