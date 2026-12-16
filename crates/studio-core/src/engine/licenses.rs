//! Licenses panel backend + the warn-only license merge gate: after the role branches merge
//! into the integration branch, third-party items the feature *added* with an unknown, copyleft
//! or non-commercial license (or no license file) are logged and kept for the feature card.
//! Nothing blocks the merge; the user decides.

use super::*;
use crate::licenses::{self, Audit, LicenseSettings};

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

    /// Write Docs/LICENSES.md, Docs/CREDITS.md and the credits screen JSON (explicit action).
    pub fn license_write_outputs(&self, audit: &Audit) -> Result<Vec<String>> {
        let s = self.license_settings();
        let game = crate::game_ci::detect(&self.paths.root, "").product_name.unwrap_or_else(|| "Credits".into());
        let written = licenses::write_outputs(&self.paths.root, audit, &game, s.credit_cc0, &crate::knowledge::today())?;
        self.log(Level::Info, "licenses", format!("wrote {} ({})", written.join(", "), audit.summary()));
        Ok(written)
    }

    /// Last license-gate result for a feature (shown on its card).
    pub fn license_gate_result(&self, idea: &str) -> Option<licenses::GateResult> {
        self.db.meta_get(&format!("license-gate:{idea}")).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
    }

    pub(super) fn license_gate(&self, idea: &str, base: &str) -> Option<usize> {
        let Ok(integ) = self.worktrees.ensure_integration(idea) else { return None };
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
