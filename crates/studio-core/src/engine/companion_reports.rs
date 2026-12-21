//! Project-scoped, read-only information for paired Studio tools. Never copy
//! the SQLite file, credentials, raw crash logs, thread identifiers, absolute
//! build paths or saved account settings into the workspace.
pub(super) mod checkpoints;
use super::*;
use crate::db::Db;
use crate::{crashes, jam, perf, release, usage};

fn bounded(value: Value, limit: usize) -> Value {
    if serde_json::to_vec(&value).is_ok_and(|b| b.len() <= limit) {
        value
    } else {
        Value::Null
    }
}
fn usage_rows(db: &Db) -> Result<Value> {
    let mut rows = usage::threads(db, None)?;
    let total = rows.len();
    rows.sort_by(|a, b| {
        b.updated_ms
            .cmp(&a.updated_ms)
            .then_with(|| a.thread_id.cmp(&b.thread_id))
    });
    let records: Vec<_> = rows
        .into_iter()
        .take(2500)
        .map(|r| {
            json!({
                "role":r.role,"idea":r.idea_id,"task":r.task_id,"at":r.updated_ms,"tokens":r.tokens
            })
        })
        .collect();
    Ok(json!({"total":total,"rows":records}))
}
fn performance(db: &Db) -> Result<Value> {
    let runs = perf::perf_history(db, 50)?;
    let builds = perf::build_history(db, 50)?;
    let runs: Vec<_> = runs
        .into_iter()
        .map(|(scene, items)| json!({"scene":scene,"runs":items}))
        .collect();
    let builds: Vec<_> = builds
        .into_iter()
        .map(|(target, mut items)| {
            for build in &mut items {
                build.output = None;
            }
            json!({"target":target,"builds":items})
        })
        .collect();
    let alerts: Vec<_> = perf::recent_alerts(db, 10)?
        .into_iter()
        .map(|(at, text)| json!({"atMs":at,"alert":text}))
        .collect();
    Ok(json!({"profilerRuns":runs,"builds":builds,"alerts":alerts}))
}
fn crash_reports(db: &Db) -> Result<Value> {
    let groups = crashes::groups(db, None)?;
    let count = groups.len();
    let rows:Vec<_>=groups.into_iter().take(200).map(|g|{
        // No raw message, stack text, external module or source machine paths.
        let frames:Vec<_>=g.frames.into_iter().filter(|f|f.in_project).take(5).map(|f|{
            let path=f.file.filter(|v|v.starts_with("Assets/")&&!v.contains("..")&&!v.contains('\\'));
            json!({"method":f.method,"path":path,"line":f.line})
        }).collect();
        json!({"signature":g.signature,"kind":g.kind,"exception":g.exception,"title":g.title,
          "count":g.count,"hits":g.hits,"platforms":g.platforms,"firstMs":g.first_ms,"lastMs":g.last_ms,
          "engine":g.engine,"buildCommit":g.build_commit,"buildVersion":g.build_version,"buildMatch":g.build_match,
          "suggestedRole":g.suggested_role.dir(),"backlogId":g.backlog_id,"status":g.status,"topFrames":frames})
    }).collect();
    Ok(json!({"total":count,"groups":rows}))
}
fn jam_report(db: &Db) -> Result<Value> {
    let Some(raw) = db.meta_get("jam:current")? else {
        return Ok(json!({"active":false}));
    };
    let state: jam::JamState = serde_json::from_str(&raw)?;
    state.settings.validate()?;
    let milestones: Vec<_> = state
        .settings
        .milestones
        .iter()
        .map(|m| json!({"name":m.name,"deadlineMs":state.deadline(m.pct)}))
        .collect();
    Ok(
        json!({"active":state.finished_ms.is_none(),"theme":state.settings.theme,
        "constraints":state.settings.constraints,"platforms":state.settings.platforms,"startedMs":state.started_ms,
        "endsMs":state.ends_ms,"milestones":milestones}),
    )
}
fn sessions(root: &std::path::Path) -> Result<Value> {
    use crate::yaml_merge::git;
    let mut sessions = git::list_sessions(root)?;
    sessions.sort_by(|a, b| {
        b.created_ms
            .cmp(&a.created_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    let rows: Vec<_> = sessions
        .iter()
        .map(|s| {
            json!({"id":s.id,"branch":s.branch,"createdMs":s.created_ms,"stale":git::is_stale(s),
        "files":s.files.iter().map(|f|&f.path).collect::<Vec<_>>() })
        })
        .collect();
    Ok(json!({"waitingForUser":rows.len(),"sessions":rows}))
}
fn checklist(root: &std::path::Path, db: &Db) -> Value {
    let version = release::read_player_version(root).bundle_version;
    let current = release::evaluate(
        &release::checks::gather(root, db, version.clone()),
        &release::ReleaseSettings::load(root),
    );
    let rows:Vec<_>=current.items.iter().map(|r|json!({"id":r.id,"title":r.title,"status":r.status,"tab":r.tab,"atMs":r.at_ms,"refresh":r.run_now})).collect();
    json!({"version":version,"verdict":current.verdict,"items":rows})
}
impl Studio {
    /// The same bounded, read-only project checks used by the full report.
    /// Desktop review polls do not need to rebuild release, usage or crash history.
    pub fn companion_merge_project(&self) -> Value {
        let root = &self.paths.root;
        let editor = UnityBridge::new(root, self.config().unity.editor_path.clone());
        json!({"mergeChecks":bounded(json!(self.companion_merge_checks()),64000),
               "bundleCommitted":crate::bootstrap::bundle_committed(root),
               "bridgeOnline":editor.is_online(),
               "initialized":root.join(".gamedev-studio/studio.db").is_file()})
    }

    pub fn companion_reports(&self) -> Value {
        let root = &self.paths.root;
        let db = &self.db;
        let summary = |v: Result<Value>, max| bounded(v.unwrap_or(Value::Null), max);
        let mut project = self.companion_merge_project();
        project["agentCheckpoints"] = summary(checkpoints::report(self), 32000);
        json!({"v":1,
            "usage":summary(usage_rows(db),560000),"performance":summary(performance(db),320000),
            "crashes":summary(crash_reports(db),250000),"jam":summary(jam_report(db),12000),
            "sessions":summary(sessions(root),64000),"release":bounded(checklist(root,db),48000),
            "project":project
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn project_summary_excludes_private_identifiers_locations_and_raw_logs() {
        let root = crate::worktree::tests::init_repo();
        let (tx, _) = crate::events::channel();
        let studio = Studio::open(root.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        let db = &studio.db;
        db.meta_set("some-private-value", "never-export-my-credentials")
            .unwrap();
        db.with(|c| c.execute("INSERT INTO token_usage(thread_id,role,updated_ms,input,cached_input,output,reasoning,total) VALUES('private-thread-identity','qa-telemetry',111,780,33,21,8,801)",[])).unwrap();
        let build = root.path().join("local-only-build-name");
        std::fs::create_dir(&build).unwrap();
        std::fs::write(build.join("player"), b"sample bytes").unwrap();
        perf::record_build(db, None, "macos", Some(&build), 33.0, true).unwrap();
        let data = studio.companion_reports();
        assert_eq!(data["usage"]["rows"][0]["tokens"]["total"], 801);
        assert_eq!(
            data["performance"]["builds"][0]["builds"][0]["sizeBytes"],
            12
        );
        assert_eq!(data["jam"]["active"], false);
        assert_eq!(data["sessions"]["waitingForUser"], 0);
        assert!(data["release"]["items"].as_array().unwrap().len() >= 4);
        let raw = data.to_string();
        for marker in [
            "private-thread-identity",
            "local-only-build-name",
            "never-export-my-credentials",
            root.path().to_str().unwrap(),
        ] {
            assert!(!raw.contains(marker));
        }
        assert_eq!(
            data,
            studio.companion_reports(),
            "identical input should not churn Git history"
        );
    }
}
