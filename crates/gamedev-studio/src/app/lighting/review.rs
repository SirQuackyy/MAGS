//! The previous RenderSettings live only in the Editor that applied the
//! preset. A late callback or an old bridge never supplies writable settings.
use super::*;
use anyhow::{ensure, Context as _};
use studio_core::editor_session::EditorSession;

const APPLY: &str = "lighting_apply_reviewed";
const RESTORE: &str = "lighting_restore_reviewed";

#[derive(Clone, Debug)]
pub(super) struct Review {
    epoch: String,
    scene: String,
    ticket: String,
    settings: Value,
}

fn ticket(v: &Value) -> Result<String> {
    let t = v.as_str().context("No lighting receipt returned.")?;
    ensure!(
        t.len() == 32
            && t.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Invalid lighting receipt."
    );
    Ok(t.to_owned())
}

impl Review {
    fn start(epoch: &str, v: &Value) -> Result<Self> {
        let scene = v["scene"].as_str().context("No matching scene.")?;
        ensure!(
            !epoch.is_empty()
                && v["epoch"] == epoch
                && v["settings"].is_object()
                && v["settings"]["ambientMode"].is_string()
                && v["settings"]["fog"].is_boolean()
                && v["settings"]["reflectionIntensity"].is_number()
                && scene.starts_with("Assets/")
                && scene.ends_with(".unity")
                && !scene.contains(['\\', ':'])
                && scene.split('/').all(|p| !matches!(p, "" | "." | "..")),
            "Scene changed. Inspect Unity before applying the preset."
        );
        Ok(Self {
            epoch: epoch.into(),
            scene: scene.into(),
            ticket: ticket(&v["ticket"])?,
            settings: v["settings"].clone(),
        })
    }

    fn matches(&self, v: &Value) -> bool {
        v["epoch"] == self.epoch && v["scene"] == self.scene && v["ticket"] == self.ticket
    }

    fn applied(self, v: &Value) -> Result<Self> {
        ensure!(
            self.matches(v) && v["saved"] == true,
            "Save unconfirmed. Check Unity before continuing."
        );
        let next = ticket(&v["restoreTicket"])?;
        ensure!(next != self.ticket, "The restore receipt is missing.");
        Ok(Self {
            ticket: next,
            ..self
        })
    }

    fn restored(&self, v: &Value) -> Result<()> {
        ensure!(
            self.matches(v)
                && v["saved"] == false
                && v["restored"] == true
                && self.settings == v["settings"],
            "Restore unconfirmed. Check the scene in Unity."
        );
        Ok(())
    }

    pub(super) async fn restore(self, root: PathBuf) -> Result<()> {
        let editor = EditorSession::attach(&root).await?;
        ensure!(
            editor.supports(RESTORE) && editor.epoch.as_ref() == Some(&self.epoch),
            "The Editor changed. Inspect the open scene in Unity."
        );
        let v = editor
            .request(RESTORE, json!({"ticket": self.ticket}))
            .await?;
        self.restored(&v)
    }
}

pub(super) struct Output {
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub result: Value,
    pub restore: Option<Review>,
}

pub(super) async fn apply(root: &Path, mut plan: Value) -> Result<Output> {
    let editor = EditorSession::attach(root).await?;
    plan["save"] = json!(true);
    let review = if editor.supports(APPLY) || editor.supports(RESTORE) {
        ensure!(
            editor.supports(APPLY) && editor.supports(RESTORE),
            "Incomplete lighting bridge. Refresh Unity."
        );
        let epoch = editor
            .epoch
            .as_deref()
            .context("Reconnect Unity before applying.")?;
        let v = editor
            .request("lighting_snapshot", json!({"reviewPlan":plan}))
            .await?;
        Some(Review::start(epoch, &v)?)
    } else {
        None
    };
    let snap = |label: &'static str| {
        let e = &editor;
        async move {
            e.request(
                "lighting_snapshot",
                json!({"views":1,"size":960,"label":label}),
            )
            .await
            .ok()
        }
    };
    let before = snap("before").await;
    let (result, restore) = if let Some(review) = review {
        if let Some(image) = &before {
            ensure!(
                image["scene"] == review.scene,
                "The active scene changed before Apply."
            );
        }
        let reply = editor
            .request(APPLY, json!({"ticket":review.ticket}))
            .await?;
        let rollback = review.applied(&reply)?;
        (reply, Some(rollback))
    } else {
        // Protocol-1 peers keep their explicit full apply. A raw previous
        // settings blob is never accepted as a restore capability.
        let reply = editor.request("lighting_apply", plan).await?;
        ensure!(
            reply["saved"] == true,
            "Scene save unconfirmed. Check Unity before continuing."
        );
        (reply, None)
    };
    // A screenshot failure after a successful save must not lose the restore ticket.
    let after = snap("after").await;
    let matching = |v: &Value| result["scene"].is_string() && v["scene"] == result["scene"];
    Ok(Output {
        before: before.filter(matching),
        after: after.filter(matching),
        result,
        restore,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_binds_the_originating_epoch_scene_and_two_distinct_receipts() {
        let mut v = json!({"epoch":"e","scene":"Assets/Level.unity","ticket":"a".repeat(32),
            "restoreTicket":"b".repeat(32),"saved":true,
            "settings":{"ambientMode":"Trilight","fog":true,"reflectionIntensity":0.1234567}});
        let review = Review::start("e", &v).unwrap();
        assert!(Review::start("another", &v).is_err());
        let restore = review.clone().applied(&v).unwrap();
        for (field, value) in [
            ("ticket", json!("b".repeat(32))),
            ("scene", json!("Assets/Other.unity")),
            ("epoch", json!("other")),
            ("saved", json!(false)),
            ("restoreTicket", json!("a".repeat(32))),
            ("restoreTicket", Value::Null),
        ] {
            let mut changed = v.clone();
            changed[field] = value;
            assert!(review.clone().applied(&changed).is_err());
        }
        v["restored"] = json!(true);
        v["saved"] = json!(false);
        assert!(restore.restored(&v).is_err());
        v["ticket"] = v["restoreTicket"].clone();
        restore.restored(&v).unwrap();
        v["settings"]["reflectionIntensity"] = json!(0.1235);
        assert!(restore.restored(&v).is_err());
        v["settings"]["reflectionIntensity"] = json!(0.1234567);
        v["saved"] = json!(true);
        assert!(restore.restored(&v).is_err());
    }
}
