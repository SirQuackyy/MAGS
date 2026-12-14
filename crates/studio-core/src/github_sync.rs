//! GitHub Issues / Projects sync through the `gh` CLI, using **your own** `gh auth login`
//! (the studio stores no GitHub token).
//!
//! Per-project opt-in in `.gamedev-agent/project.toml` (`[github] repo, sync_issues = false,
//! label = "studio"`). Reading (importing labelled issues into the backlog) happens on an
//! explicit "Import issues" click. Writes to GitHub — progress comments (blueprint approved,
//! PR opened, merged), closing the issue on merge and Projects v2 status updates — happen
//! **only while `sync_issues` is enabled**, and "Create issue from backlog item" is an explicit
//! button. State (issue ↔ backlog item ↔ idea, which comments were posted) lives in the
//! project's local studio db.

use crate::forge::{parse_gh_issues, Issue};
use crate::project_settings::{GithubProject, GithubSettings};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_BODY: usize = 8000;

/// A `gh` invocation target: program (resolved `gh` or a test double), repo and working dir.
#[derive(Debug, Clone)]
pub struct Gh {
    pub program: PathBuf,
    pub repo: String,
    pub cwd: PathBuf,
}

/// Progress stages commented on a synced issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "stage")]
pub enum Stage {
    Approved { title: String },
    PrOpened { url: String },
    Merged { commit: String },
}

impl Stage {
    pub fn key(&self) -> &'static str {
        match self {
            Stage::Approved { .. } => "approved",
            Stage::PrOpened { .. } => "pr_opened",
            Stage::Merged { .. } => "merged",
        }
    }

    pub fn comment(&self) -> String {
        match self {
            Stage::Approved { title } => format!("🛠️ **MAGS**: blueprint approved — agents are working on *{}*.", title.trim()),
            Stage::PrOpened { url } => format!("🔀 **MAGS**: pull request opened: {url}"),
            Stage::Merged { commit } => format!("✅ **MAGS**: merged into the project ({}). Closing this issue.", &commit[..commit.len().min(10)]),
        }
    }
}

fn clip(s: &str) -> String {
    if s.len() <= MAX_BODY {
        return s.to_owned();
    }
    let mut end = MAX_BODY;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

impl Gh {
    pub fn new(program: PathBuf, repo: &str, cwd: &Path) -> Self {
        Self { program, repo: repo.to_owned(), cwd: cwd.to_path_buf() }
    }

    /// The user's `gh` from PATH for the configured repo.
    pub fn from_settings(s: &GithubSettings, cwd: &Path) -> Result<Self> {
        if s.repo.trim().is_empty() {
            bail!("set [github] repo = \"owner/name\" in .gamedev-agent/project.toml (or in the Ship tab) first");
        }
        let program = studio_proc::Tool::Gh.resolve(None).context("GitHub CLI `gh` not found — install it from Setup and run `gh auth login`")?;
        Ok(Self::new(program, s.repo.trim(), cwd))
    }

    pub fn run(&self, args: &[String]) -> Result<String> {
        // A freshly installed CLI can be busy before exec. Retry only a failed
        // spawn, never a command that may already have posted an issue or comment.
        let mut cmd = studio_proc::std_command(&self.program);
        cmd.args(args)
            .current_dir(&self.cwd)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let out = studio_proc::spawn_std(&mut cmd)
            .and_then(|child| child.wait_with_output())
            .with_context(|| format!("running {}", self.program.display()))?;
        if !out.status.success() {
            bail!("gh {} failed: {}", args.first().map(String::as_str).unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn list_args(&self, label: &str) -> Vec<String> {
        let mut a: Vec<String> = ["issue", "list", "--repo", &self.repo, "--state", "open", "--limit", "100", "--json", "number,title,body,labels,url"].map(String::from).to_vec();
        if !label.trim().is_empty() {
            a.extend(["--label".to_owned(), label.trim().to_owned()]);
        }
        a
    }

    /// Open issues carrying `label`.
    pub fn list_labelled(&self, label: &str) -> Result<Vec<Issue>> {
        parse_gh_issues(&self.run(&self.list_args(label))?)
    }

    pub fn comment_args(&self, number: u64, body: &str) -> Vec<String> {
        vec!["issue".into(), "comment".into(), number.to_string(), "--repo".into(), self.repo.clone(), "--body".into(), clip(body)]
    }

    pub fn comment(&self, number: u64, body: &str) -> Result<()> {
        self.run(&self.comment_args(number, body)).map(|_| ())
    }

    pub fn close_args(&self, number: u64, comment: &str) -> Vec<String> {
        vec!["issue".into(), "close".into(), number.to_string(), "--repo".into(), self.repo.clone(), "--comment".into(), clip(comment)]
    }

    pub fn close(&self, number: u64, comment: &str) -> Result<()> {
        self.run(&self.close_args(number, comment)).map(|_| ())
    }

    pub fn create_args(&self, title: &str, body: &str, label: &str) -> Vec<String> {
        let mut a = vec!["issue".into(), "create".into(), "--repo".into(), self.repo.clone(), "--title".into(), title.trim().chars().take(240).collect(), "--body".into(), clip(body)];
        if !label.trim().is_empty() {
            a.extend(["--label".into(), label.trim().to_owned()]);
        }
        a
    }

    /// `gh issue create` → (number, url).
    pub fn create_issue(&self, title: &str, body: &str, label: &str) -> Result<(u64, String)> {
        let out = self.run(&self.create_args(title, body, label))?;
        parse_issue_url(&out).with_context(|| format!("gh issue create printed no issue URL: {}", out.trim()))
    }

    /// Projects v2: add the issue to the project (idempotent) and set its status field.
    pub fn project_set_status(&self, p: &GithubProject, issue_url: &str, option_id: &str) -> Result<()> {
        let add = vec![
            "project".to_owned(),
            "item-add".into(),
            p.number.to_string(),
            "--owner".into(),
            p.owner.clone(),
            "--url".into(),
            issue_url.to_owned(),
            "--format".into(),
            "json".into(),
        ];
        let out = self.run(&add)?;
        let item: serde_json::Value = serde_json::from_str(out.trim()).context("gh project item-add returned no JSON")?;
        let id = item["id"].as_str().context("gh project item-add returned no item id")?;
        let edit = vec![
            "project".to_owned(),
            "item-edit".into(),
            "--id".into(),
            id.to_owned(),
            "--project-id".into(),
            p.project_id.clone(),
            "--field-id".into(),
            p.status_field_id.clone(),
            "--single-select-option-id".into(),
            option_id.to_owned(),
        ];
        self.run(&edit).map(|_| ())
    }
}

/// `https://github.com/o/r/issues/42` → (42, url).
pub fn parse_issue_url(out: &str) -> Option<(u64, String)> {
    out.lines().rev().map(str::trim).find_map(|l| {
        let (_, n) = l.rsplit_once("/issues/")?;
        Some((n.trim_end_matches('/').parse().ok()?, l.to_owned()))
    })
}

/// Backlog prompt for an imported issue (the issue reference lets agents cite it).
pub fn issue_prompt(i: &Issue) -> String {
    let body = i.body.trim();
    if body.is_empty() {
        format!("{}\n\n(GitHub issue #{})", i.title.trim(), i.number)
    } else {
        format!("{}\n\n{}\n\n(GitHub issue #{})", i.title.trim(), clip(body), i.number)
    }
}

/// Issues not imported yet (`known`: issue numbers already linked to backlog items).
pub fn new_issues<'a>(issues: &'a [Issue], known: &std::collections::BTreeSet<u64>) -> Vec<&'a Issue> {
    issues.iter().filter(|i| !known.contains(&i.number)).collect()
}

/// Title + body for "Create issue from backlog item".
pub fn issue_from_prompt(prompt: &str) -> (String, String) {
    let p = crate::router::strip_quick_prefix(prompt).unwrap_or_else(|| prompt.to_owned());
    let p = p.trim();
    let first = p.lines().next().unwrap_or("").trim();
    let title: String = if first.chars().count() > 80 { format!("{}…", first.chars().take(79).collect::<String>()) } else { first.to_owned() };
    let body = format!("{p}\n\n_Created from the MAGS backlog._");
    (if title.is_empty() { "Backlog item".into() } else { title }, body)
}

/// Post one progress stage: a comment (approved / PR opened), or close-with-comment on merge,
/// plus the optional Projects v2 status for that stage. Callers check `sync_issues` first.
pub fn post_progress(gh: &Gh, s: &GithubSettings, link: &IssueLink, stage: &Stage) -> Result<()> {
    match stage {
        Stage::Merged { .. } => gh.close(link.number, &stage.comment())?,
        _ => gh.comment(link.number, &stage.comment())?,
    }
    if let Some(p) = &s.project {
        if let Some(opt) = p.status_options.get(stage.key()).filter(|o| !o.is_empty()) {
            let url = if link.url.is_empty() { format!("https://github.com/{}/issues/{}", gh.repo, link.number) } else { link.url.clone() };
            gh.project_set_status(p, &url, opt)?;
        }
    }
    Ok(())
}

/// Link record stored in the db (`gh-backlog:<id>` / `gh-idea:<idea>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueLink {
    pub number: u64,
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(parse_issue_url("Creating issue in o/r\n\nhttps://github.com/o/r/issues/42\n"), Some((42, "https://github.com/o/r/issues/42".into())));
        assert_eq!(parse_issue_url("nothing"), None);
        let i = Issue { number: 7, title: "Grapple hook".into(), body: "swing".into(), labels: vec!["studio".into()], url: String::new() };
        assert_eq!(issue_prompt(&i), "Grapple hook\n\nswing\n\n(GitHub issue #7)");
        let known = [7u64].into_iter().collect();
        assert!(new_issues(std::slice::from_ref(&i), &known).is_empty());
        let (t, b) = issue_from_prompt("quick: make the jump higher\nmore detail");
        assert_eq!(t, "make the jump higher");
        assert!(b.starts_with("make the jump higher\nmore detail"));
        assert_eq!(issue_from_prompt(&"x".repeat(200)).0.chars().count(), 80);
        assert_eq!(Stage::Merged { commit: "0123456789abcdef".into() }.key(), "merged");
        assert!(Stage::Merged { commit: "0123456789abcdef".into() }.comment().contains("0123456789)"));
        assert!(clip(&"é".repeat(MAX_BODY)).len() <= MAX_BODY + 3);
    }

    #[cfg(unix)]
    fn fake_gh(dir: &Path, script_body: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let rec = dir.join("argv.log");
        let p = dir.join("gh");
        // one line per call, arguments separated by a unit separator so spaces survive
        std::fs::write(&p, format!("#!/bin/sh\nfirst=1\nfor a in \"$@\"; do if [ $first = 1 ]; then first=0; else printf '\\037' >> '{rec}'; fi; printf '%s' \"$a\" >> '{rec}'; done\nprintf '\\n' >> '{rec}'\n{script_body}\n", rec = rec.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        (p, rec)
    }

    #[cfg(unix)]
    fn calls(rec: &Path) -> Vec<Vec<String>> {
        std::fs::read_to_string(rec).unwrap_or_default().lines().map(|l| l.split('\u{1f}').map(String::from).collect()).collect()
    }

    #[cfg(unix)]
    #[test]
    fn fake_gh_records_argv() {
        let t = tempfile::tempdir().unwrap();
        let (prog, rec) = fake_gh(
            t.path(),
            r#"case "$1 $2" in
  "issue list") echo '[{"number":3,"title":"Fix save","body":"b","labels":[{"name":"studio"}],"url":"https://github.com/o/r/issues/3"}]' ;;
  "issue create") echo "https://github.com/o/r/issues/9" ;;
  "project item-add") echo '{"id":"PVTI_1","type":"ISSUE"}' ;;
esac"#,
        );
        let gh = Gh::new(prog, "o/r", t.path());
        let issues = gh.list_labelled("studio").unwrap();
        assert_eq!(issues[0].number, 3);
        gh.comment(3, "hello world").unwrap();
        gh.close(3, "done").unwrap();
        assert_eq!(gh.create_issue("Title here", "Body text", "studio").unwrap(), (9, "https://github.com/o/r/issues/9".into()));
        let proj = GithubProject {
            owner: "o".into(),
            number: 2,
            project_id: "PVT_x".into(),
            status_field_id: "PVTSSF_y".into(),
            status_options: Default::default(),
        };
        gh.project_set_status(&proj, "https://github.com/o/r/issues/9", "opt1").unwrap();
        let c = calls(&rec);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(c[0], s(&["issue", "list", "--repo", "o/r", "--state", "open", "--limit", "100", "--json", "number,title,body,labels,url", "--label", "studio"]));
        assert_eq!(c[1], s(&["issue", "comment", "3", "--repo", "o/r", "--body", "hello world"]));
        assert_eq!(c[2], s(&["issue", "close", "3", "--repo", "o/r", "--comment", "done"]));
        assert_eq!(c[3], s(&["issue", "create", "--repo", "o/r", "--title", "Title here", "--body", "Body text", "--label", "studio"]));
        assert_eq!(c[4], s(&["project", "item-add", "2", "--owner", "o", "--url", "https://github.com/o/r/issues/9", "--format", "json"]));
        assert_eq!(c[5], s(&["project", "item-edit", "--id", "PVTI_1", "--project-id", "PVT_x", "--field-id", "PVTSSF_y", "--single-select-option-id", "opt1"]));
        assert_eq!(c.len(), 6);
    }

    #[cfg(unix)]
    #[test]
    fn progress_comments_closes_and_moves_project_status() {
        let t = tempfile::tempdir().unwrap();
        let (prog, rec) = fake_gh(t.path(), r#"[ "$1 $2" = "project item-add" ] && echo '{"id":"PVTI_7"}'; exit 0"#);
        let gh = Gh::new(prog, "o/r", t.path());
        let mut s = GithubSettings { repo: "o/r".into(), sync_issues: true, ..Default::default() };
        let link = IssueLink { number: 12, url: String::new() };
        post_progress(&gh, &s, &link, &Stage::Approved { title: "Grapple".into() }).unwrap();
        s.project = Some(GithubProject {
            owner: "o".into(),
            number: 1,
            project_id: "PVT_p".into(),
            status_field_id: "PVTSSF_f".into(),
            status_options: [("merged".to_string(), "done-opt".to_string())].into(),
        });
        post_progress(&gh, &s, &link, &Stage::PrOpened { url: "https://github.com/o/r/pull/3".into() }).unwrap();
        post_progress(&gh, &s, &link, &Stage::Merged { commit: "abcdef1234567".into() }).unwrap();
        let c = calls(&rec);
        assert_eq!(c.len(), 5, "{c:?}");
        assert_eq!(&c[0][..3], ["issue", "comment", "12"]);
        assert!(c[0][6].contains("blueprint approved"));
        assert!(c[1][6].contains("https://github.com/o/r/pull/3"), "PR opened: no status option configured → comment only");
        assert_eq!(&c[2][..3], ["issue", "close", "12"]);
        assert!(c[2][6].contains("abcdef1234"));
        assert_eq!(c[3][..2], ["project", "item-add"]);
        assert!(c[3].contains(&"https://github.com/o/r/issues/12".to_string()));
        assert_eq!(c[4][c[4].len() - 1], "done-opt");
    }

    #[cfg(unix)]
    #[test]
    fn gh_failures_surface_stderr() {
        let t = tempfile::tempdir().unwrap();
        let (prog, rec) = fake_gh(t.path(), "echo 'HTTP 401: Bad credentials' >&2; exit 1");
        let e = Gh::new(prog, "o/r", t.path()).comment(1, "x").unwrap_err();
        assert!(format!("{e:#}").contains("Bad credentials"), "{e:#}");
        assert_eq!(calls(&rec).len(), 1, "a CLI failure must never repeat a write");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn busy_gh_script_runs_once_after_writer_closes() {
        let t = tempfile::tempdir().unwrap();
        let (prog, rec) = fake_gh(t.path(), "echo ready");
        let writer = std::fs::OpenOptions::new().write(true).open(&prog).unwrap();
        let err = std::process::Command::new(&prog).output().unwrap_err();
        assert_eq!(err.raw_os_error(), Some(26));
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            drop(writer);
        });
        let result = Gh::new(prog, "o/r", t.path()).run(&["probe".to_string()]);
        release.join().unwrap();
        assert_eq!(result.unwrap().trim(), "ready");
        assert_eq!(calls(&rec), vec![vec!["probe".to_string()]]);
    }
}
