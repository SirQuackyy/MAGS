//! Licenses panel backend + the warn-only license merge gate: after the role branches merge
//! into the integration branch, third-party items the feature *added* with an unknown, copyleft
//! or non-commercial license (or no license file) are logged and kept for the feature card.
//! Nothing blocks the merge; the user decides.

use super::*;
use crate::licenses::{self, Audit, CreditReview, LicenseSettings};

impl Studio {
    pub fn license_settings(&self) -> LicenseSettings {
        LicenseSettings::load(&self.paths.root)
    }

    pub fn license_save(&self, s: &LicenseSettings) -> Result<()> {
        s.save(&self.paths.root)
    }

    pub fn license_audit(&self) -> Audit {
        licenses::audit(&self.paths.root, &self.license_settings())
    }

    pub fn license_review(&self, audit: &Audit, settings: &LicenseSettings) -> Result<CreditReview> {
        let game = crate::game_ci::detect(&self.paths.root, "").product_name.unwrap_or_else(|| "Credits".into());
        CreditReview::read(&self.paths.root, audit, &game, settings.credit_cc0, &crate::knowledge::today())
    }

    /// Re-scan current inputs and verify the complete proposal before touching an output file.
    pub fn license_apply_review(&self, review: &CreditReview) -> Result<Vec<String>> {
        let settings = self.license_settings();
        let audit = licenses::audit(&self.paths.root, &settings);
        anyhow::ensure!(
            self.license_review(&audit, &settings)? == *review,
            "The license inputs or credits files changed after preview. Scan again before writing."
        );
        let written = review.apply(&self.paths.root)?;
        if !written.is_empty() {
            self.log(Level::Info, "licenses", format!("wrote {} ({})", written.join(", "), audit.summary()));
        }
        Ok(written)
    }

    /// Last license-gate result for a feature (shown on its card).
    pub fn license_gate_result(&self, idea: &str) -> Option<licenses::GateResult> {
        self.db.meta_get(&format!("license-gate:{idea}")).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
    }

    pub(super) fn license_gate(&self, idea: &str, base: &str, integ:&crate::worktree::WorktreeInfo) -> Option<usize> {
        match licenses::gate_check(&integ.path, base) {
            Ok(g) => {
                let _ = self.db.meta_set(&format!("license-gate:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if !g.problems.is_empty() {
                    self.log(Level::Warn, "licenses", format!("{idea}: {} — review them in the Licenses tab before shipping", g.summary()));
                }
                Some(g.problems.len())
            }
            Err(e) => {
                self.log(Level::Warn, "licenses", format!("{idea}: license check skipped: {e:#}"));
                None
            }
        }
    }
}
