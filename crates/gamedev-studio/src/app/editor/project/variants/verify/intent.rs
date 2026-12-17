//! A painted verification control belongs to a specific Forge visit, selection
//! and local approval. Even reselecting the same take retires its old control.
use std::sync::{Arc, Weak};
use studio_core::review::ImportReceipt;

#[derive(Clone)]
pub(in super::super) struct Intent {
    controls: Weak<()>,
    visit: Weak<()>,
    epoch: String,
    receipt: ImportReceipt,
    fix: Option<String>,
}

impl Intent {
    pub(in super::super) fn new(
        controls: &Arc<()>,
        visit: &Arc<()>,
        epoch: &str,
        receipt: &ImportReceipt,
        fix: Option<String>,
    ) -> Self {
        Self {
            controls: Arc::downgrade(controls),
            visit: Arc::downgrade(visit),
            epoch: epoch.to_owned(),
            receipt: receipt.clone(),
            fix,
        }
    }

    pub(super) fn matches(
        &self,
        controls: &Arc<()>,
        visit: &Arc<()>,
        epoch: &str,
        receipt: &ImportReceipt,
        fix: Option<&str>,
    ) -> bool {
        self.controls.ptr_eq(&Arc::downgrade(controls))
            && self.visit.ptr_eq(&Arc::downgrade(visit))
            && self.epoch == epoch
            && &self.receipt == receipt
            && self.fix.as_deref() == fix
    }

    pub(super) fn repair(&self) -> bool {
        self.fix.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt() -> ImportReceipt {
        ImportReceipt {
            id: 48,
            revision: 7,
            sha256: "3".repeat(64),
            branch: "art".into(),
            parent: "a".repeat(40),
            commit: "b".repeat(40),
            destination: "Assets/_Project/Art/forge/flag.png".into(),
            files: 1,
            replaced: 0,
            recorded_ms: 42,
        }
    }

    #[test]
    fn identical_bytes_on_a_new_visit_revision_or_commit_do_not_authorize_reimport() {
        let (controls, visit) = (Arc::new(()), Arc::new(()));
        let r = receipt();
        let input = Intent::new(&controls, &visit, "editor", &r, None);
        assert!(input.matches(&controls, &visit, "editor", &r, None));
        assert!(!input.matches(&Arc::new(()), &visit, "editor", &r, None));
        assert!(!input.matches(&controls, &Arc::new(()), "editor", &r, None));
        assert!(!input.matches(&controls, &visit, "reconnected", &r, None));
        for other in [
            ImportReceipt {
                id: r.id + 1,
                ..r.clone()
            },
            ImportReceipt {
                revision: r.revision + 1,
                ..r.clone()
            },
            ImportReceipt {
                commit: "c".repeat(40),
                ..r.clone()
            },
            ImportReceipt {
                destination: "Assets/other.png".into(),
                ..r.clone()
            },
        ] {
            assert!(!input.matches(&controls, &visit, "editor", &other, None));
        }
    }

    #[test]
    fn a_repair_cannot_be_retargeted_or_downgraded_to_an_ordinary_reimport() {
        let (controls, visit) = (Arc::new(()), Arc::new(()));
        let r = receipt();
        let before = "f".repeat(64);
        let fix = Intent::new(&controls, &visit, "epoch", &r, Some(before.clone()));
        assert!(fix.repair());
        assert!(fix.matches(&controls, &visit, "epoch", &r, Some(&before)));
        assert!(!fix.matches(&controls, &visit, "epoch", &r, None));
        assert!(!fix.matches(&controls, &visit, "epoch", &r, Some(&"0".repeat(64))));
        let verify = Intent::new(&controls, &visit, "epoch", &r, None);
        assert!(!verify.repair());
        assert!(!verify.matches(&controls, &visit, "epoch", &r, Some(&before)));
    }
}
