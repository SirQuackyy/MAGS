//! Preserve the public role-scoped tool name. Versioned internal commands
//! prevent queued requests being silently accepted by a downgraded bridge.
use super::{BridgeResponse, UnityBridge};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) fn command<'a>(original: &'a str, args: &Value) -> Result<&'a str> {
    let mapped = match original {
        "cutscene_build" | "cutscene_build_curves" | "cutscene_build_verified" => {
            "cutscene_build_verified"
        }
        "cutscene_preview" | "cutscene_preview_verified" => "cutscene_preview_verified",
        _ => return Ok(original),
    };
    if args.get("planSha256").is_none() && original != mapped {
        return Ok(original);
    }
    let digest = args["planSha256"]
        .as_str()
        .context("Missing Timeline plan digest")?;
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid Timeline plan digest"
    );
    if mapped == "cutscene_build_verified" {
        let body = args
            .get("plan")
            .filter(|p| p.is_object())
            .context("Missing reviewed Timeline plan")?;
        ensure!(
            digest == format!("{:x}", Sha256::digest(serde_json::to_vec(body)?)),
            "Reviewed Timeline plan changed before dispatch."
        );
    } else {
        ensure!(
            args["timelinePath"]
                .as_str()
                .is_some_and(|p| p.starts_with("Assets/")
                    && p.ends_with(".playable")
                    && !p.contains('\\')
                    && p.split('/').all(|s| !matches!(s, "" | "." | ".."))),
            "Missing generated Timeline path"
        );
    }
    Ok(mapped)
}

pub(super) fn verified(name: &str) -> bool {
    matches!(
        name,
        "cutscene_build_verified" | "cutscene_preview_verified"
    )
}

pub(super) fn verify_reply(command: &str, args: &Value, reply: &BridgeResponse) -> Result<()> {
    if reply.ok && verified(command) {
        ensure!(reply.result["planVerified"]==true && reply.result["planSha256"]==args["planSha256"],
            "Unity did not verify this Timeline revision. Inspect the result in Unity before issuing another request.");
    }
    Ok(())
}

impl UnityBridge {
    pub(super) fn require_timeline_proof(&self) -> Result<()> {
        let h = self.heartbeat().context(
            "Connect the correct Unity Editor before building or previewing a Timeline.",
        )?;
        ensure!(h.cutscene_provenance == Some(1),"Update AgentBridge in the attached project to protect edited Timeline tracks and verify preview frames.");
        self.require_ready_timeline(&h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unity::CallOptions;
    use serde_json::json;
    use std::{fs, time::Duration};

    #[test]
    fn guarded_wire_commands_bind_the_plan_and_require_the_matching_receipt() {
        let plan = json!({"shots":[{"id":"lamp"}]});
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&plan).unwrap()));
        let mut args = json!({"plan":plan,"planSha256":digest});
        let build = command("cutscene_build", &args).unwrap();
        assert_eq!(build, "cutscene_build_verified");
        let mut resp: BridgeResponse = serde_json::from_value(
            json!({"id":"a","ok":true,"result":{"planSha256":digest,"planVerified":true}}),
        )
        .unwrap();
        verify_reply(build, &args, &resp).unwrap();
        resp.result["planVerified"] = json!(false);
        assert!(verify_reply(build, &args, &resp).is_err());
        resp.result["planVerified"] = json!(true);
        resp.result["planSha256"] = json!("f".repeat(64));
        assert!(verify_reply(build, &args, &resp).is_err());
        args["plan"]["shots"][0]["id"] = json!("changed");
        assert!(command("cutscene_build", &args).is_err());
        assert!(command("cutscene_preview", &args).is_err());
        args["timelinePath"] = json!("Assets/Cutscenes/lamp.playable");
        assert_eq!(
            command("cutscene_preview", &args).unwrap(),
            "cutscene_preview_verified"
        );
        assert_eq!(
            command("cutscene_preview", &json!({})).unwrap(),
            "cutscene_preview"
        );
        assert!(command("cutscene_preview_verified", &json!({})).is_err());
    }

    #[tokio::test]
    async fn legacy_editor_and_post_wait_source_race_publish_no_message() {
        let temp = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(temp.path(), None);
        let mb = b.mailbox();
        fs::create_dir_all(&mb).unwrap();
        let args = json!({"timelinePath":"Assets/Test.playable","planSha256":"a".repeat(64)});
        let mut hb =
            json!({"projectPath":temp.path(),"utcMs":crate::db::now_ms(),"pid":88,"protocol":1});
        let opts = CallOptions {
            timeout: Duration::from_millis(150),
            allow_batch: false,
            ..Default::default()
        };
        fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
        let err = b
            .call_live("cutscene_preview", args.clone(), &opts)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("AgentBridge"));
        hb["cutsceneProvenance"] = json!(1);
        fs::write(mb.join("heartbeat.json"), hb.to_string()).unwrap();
        let err = b
            .call_live_checked("cutscene_preview", args, &opts, || {
                anyhow::bail!("source changed")
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("source changed"));
        assert_eq!(fs::read_dir(mb.join("inbox")).unwrap().count(), 0);
    }
}
