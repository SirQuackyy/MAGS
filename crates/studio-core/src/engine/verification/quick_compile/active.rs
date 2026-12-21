//! Native desktop lab only. Keeping the original Studio alive matters because
//! the checked inputs include the exact executable, not merely its version.
//! No caller can pass in an existing project, workflow or checked target.
use super::*;
use crate::{golden::sha256_hex, review_diff::ReviewDiff};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    format: String,
    nonce: String,
    decision: String,
    seal: String,
    desktop: String,
}

fn private(path: &Path, directory: bool) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(path.is_absolute() && path.canonicalize()? == path);
    ensure!(if directory {
        m.is_dir()
    } else {
        m.is_file() && m.len() <= 2048
    });
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0);
        ensure!(directory || m.nlink() == 1);
    }
    Ok(())
}

fn issue(lab: &Path, name: &str, digest: &str) -> Result<()> {
    let mut file = fs::File::create_new(lab.join("Library").join(name))?;
    file.write_all(digest.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn ticket(lab: &Path, digest: &str) -> Result<Ticket> {
    ensure!(cfg!(all(target_os = "macos", target_arch = "aarch64")));
    for (key, expected) in [
        ("MAGS_EDITOR", "1"),
        ("MAGS_CHECK_DRAW", "1"),
        ("MAGS_DISABLE_STREAM", "1"),
        ("MAGS_CHECK_INPUT", "merge-recheck"),
        ("MAGS_REVIEW_SCENARIO", "active-quick"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_ALLOW_PROTOCOL", ""),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.hooksPath"),
        ("GIT_CONFIG_VALUE_0", "/dev/null"),
        ("MAGS_QUICK_ACTIVE_TICKET", digest),
    ] {
        ensure!(
            std::env::var(key).as_deref() == Ok(expected),
            "Unsafe active review environment"
        );
    }
    ensure!(std::env::vars_os().all(|(var, _)| {
        let key = var.to_string_lossy();
        !key.starts_with("GIT_")
            || matches!(
                key.as_ref(),
                "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_NOSYSTEM"
                    | "GIT_ALLOW_PROTOCOL"
                    | "GIT_TERMINAL_PROMPT"
                    | "GIT_CONFIG_COUNT"
                    | "GIT_CONFIG_KEY_0"
                    | "GIT_CONFIG_VALUE_0"
                    | "GIT_AUTHOR_NAME"
                    | "GIT_AUTHOR_EMAIL"
                    | "GIT_COMMITTER_NAME"
                    | "GIT_COMMITTER_EMAIL"
            )
    }));
    ensure!(
        lab.ends_with("Lab")
            && std::env::var_os("MAGS_EDITOR_LAB").as_deref() == Some(lab.as_os_str())
            && crate::config::studio_config_dir()
                == Some(lab.join("Library/Preferences/gamedev-studio"))
    );
    for parent in lab.ancestors() {
        ensure!(
            !parent.join(".git").try_exists()? && !parent.join("ProjectSettings").try_exists()?
        );
    }
    private(lab, true)?;
    private(&lab.join("Library"), true)?;
    let marker = lab.join(".mags-disposable");
    private(&marker, false)?;
    ensure!(fs::metadata(marker)?.len() == 0);
    let input = lab.join("Library/QuickActive.json");
    private(&input, false)?;
    let bytes = fs::read(input)?;
    ensure!(sha256_hex(&bytes) == digest);
    let t: Ticket = serde_json::from_slice(&bytes)?;
    ensure!(
        t.format == "mags-active-quick-v1"
            && t.nonce.len() == 64
            && t.nonce.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
            && matches!(t.decision.as_str(), "Apply" | "Discard")
            && t.seal == std::env::var("MAGS_QUICK_UNITY_SEAL")?
            && t.desktop == review::sha256_file(&std::env::current_exe()?)?
    );
    Ok(t)
}

pub struct ActiveQuickReview {
    pub studio: Arc<Studio>,
    pub id: String,
    pub target: CheckedMerge,
    pub previous: QuickCompileHistory,
    pub diff: ReviewDiff,
    pub lab: PathBuf,
    pub digest: String,
    pub discard: bool,
    owner: same_file::Handle,
    repo: same_file::Handle,
}

impl ActiveQuickReview {
    /// Assertions only. The only decision path is the ordinary review button.
    pub fn verify_ready(&self) -> Result<()> {
        let root = &self.studio.paths.root;
        let t = ticket(&self.lab, &self.digest)?;
        let claim = self.lab.join("Library/QuickActive.claimed");
        private(&claim, false)?;
        ensure!(
            fs::read(claim)? == self.digest.as_bytes()
                && !self.lab.join("Library/QuickActive.spent").try_exists()?
                && (t.decision == "Discard") == self.discard
                && self.owner == same_file::Handle::from_path(&self.lab)?
                && self.repo == same_file::Handle::from_path(root)?
                && root.parent() == Some(&self.lab)
                && root.canonicalize()? == *root
                && root.join(".git").symlink_metadata()?.is_dir()
                && fs::read_to_string(root.join(MARKER))? == TAG
                && fs::read_to_string(root.join(SOURCE))? == "class A {}\n"
                && self.studio.is_quick_edit(&self.id)
                && self.studio.checked_merge_review(&self.id)?
                    == (self.target.clone(), Some(self.previous.clone()))
                && self.studio.review_diff(&self.id)? == self.diff
                && self
                    .studio
                    .db
                    .meta_get(&format!("discarded:{}", self.id))?
                    .is_none()
                && self.studio.main_merge_commit(&self.id).is_none()
        );
        let repo = Repository::open(root)?;
        ensure!(
            repo.remotes()?.is_empty()
                && repo.head()?.target() == Some(self.target.base.parse()?)
                && self.target.branch == "main"
                && self.diff.base == self.target.base
                && self.diff.head == self.target.head
                && self.diff.files.len() == 1
                && self.diff.files[0].path == SOURCE
                && self.diff.files[0].old_oid.is_some()
                && self.diff.files[0].new_oid.is_some()
        );
        for leaf in ["candidate", "integration"] {
            ensure!(
                repo.refname_to_id(&format!("refs/heads/studio/{}/{leaf}", self.id))?
                    == self.target.head.parse::<git2::Oid>()?
            );
        }
        Ok(())
    }

    pub fn spend_once(&self) -> Result<()> {
        self.verify_ready()?;
        issue(&self.lab, "QuickActive.spent", &self.digest)
    }
}

pub(super) struct Builder {
    lab: PathBuf,
    digest: String,
    owner: same_file::Handle,
    discard: bool,
    ready: Option<ActiveQuickReview>,
}

impl Builder {
    pub(super) fn project(&self) -> Result<tempfile::TempDir> {
        ensure!(self.owner == same_file::Handle::from_path(&self.lab)?);
        let mut project = tempfile::Builder::new()
            .prefix("active-")
            .tempdir_in(&self.lab)?;
        // This single-use ticket has already been claimed. Keep the private
        // DB and sealed logs on error too. The original guard rejects any
        // subsequent run with an existing project or claim.
        project.disable_cleanup(true);
        let root = project.path();
        worktree::git(root, &["init", "--template=", "-q", "-b", "main"])?;
        worktree::git(root, &["config", "core.autocrlf", "false"])?;
        fs::write(
            root.join(".gitignore"),
            "/worktrees/\n/Library/\n/_Staging/\n",
        )?;
        fs::create_dir_all(root.join("Assets/_Project/Scripts"))?;
        fs::write(root.join(SOURCE), "class A {}\n")?;
        worktree::commit_all(root, "init")?;
        Ok(project)
    }

    pub(super) fn ready(
        &mut self,
        project: tempfile::TempDir,
        studio: Arc<Studio>,
        id: String,
        target: CheckedMerge,
        previous: QuickCompileHistory,
        diff: ReviewDiff,
    ) -> Result<()> {
        let active = ActiveQuickReview {
            studio,
            id,
            target,
            previous,
            diff,
            lab: self.lab.clone(),
            digest: self.digest.clone(),
            discard: self.discard,
            owner: same_file::Handle::from_path(&self.lab)?,
            repo: same_file::Handle::from_path(project.path())?,
        };
        ensure!(self.owner == active.owner && self.ready.is_none());
        active.verify_ready()?;
        let _ = project.keep();
        self.ready = Some(active);
        Ok(())
    }
}

// Keep raw compiler output, paths, DB diagnostics and any service details
// out of the shared trace. Only this fixed vocabulary leaves the producer.
fn failure_kind(error: &anyhow::Error) -> &'static str {
    let text = format!("{error:#}");
    for (anchor, code) in [
        ("Unity generated untracked input", "new-import"),
        ("Unity rewrote", "changed-import"),
        ("still changing", "unstable-log"),
        ("no stable verification log", "missing-log"),
        ("Compile failed (", "editor-exit"),
        ("Compiler failure or missing log", "compiler-diagnostic"),
        ("No Assembly-CSharp compilation", "missing-assembly"),
        ("Unexpected compiler identity", "compiler-identity"),
        ("Unexpected prompt", "scripted-prompt"),
        ("Required executable checks", "verification"),
        ("Could not verify revisions", "revisions"),
        ("Could not publish", "publish"),
        ("Unity candidate was refused", "candidate-refused"),
        ("No clean DLL", "roslyn-output"),
        ("Input changed or compiler failed", "roslyn-input"),
        ("Elapsed", "timeout"),
    ] {
        if text.contains(anchor) {
            return code;
        }
    }
    if error.downcast_ref::<std::io::Error>().is_some() {
        "local-io"
    } else {
        "other"
    }
}

pub(super) fn stage(name: &'static str) {
    eprintln!("MAGS_QUICK_STAGE {name}");
}

/// Must run on a fresh blocking thread, before installing the Studio in GPUI.
/// An import, compiler failure, approval guard, timeout or lost response stops
/// the sequence permanently for this specific lab and ticket.
pub fn start_active_quick_review() -> Result<ActiveQuickReview> {
    let lab = PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB").context("No lab")?);
    let digest = std::env::var("MAGS_QUICK_ACTIVE_TICKET")?;
    let t = ticket(&lab, &digest)?;
    ensure!(fs::read_dir(&lab)?.all(|entry| entry.is_ok_and(|entry| {
        matches!(
            entry.file_name().to_str(),
            Some(".mags-disposable" | "Assets" | "Library")
        )
    })));
    let seed = native::Seed::load()?;
    let mut builder = Builder {
        owner: same_file::Handle::from_path(&lab)?,
        lab,
        digest,
        discard: t.decision == "Discard",
        ready: None,
    };
    issue(&builder.lab, "QuickActive.claimed", &builder.digest)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    stage("produce");
    let result = rt.block_on(async {
        timeout(Duration::from_secs(1200), run(&mut builder, Some(&seed))).await?
    });
    if let Err(error) = result {
        eprintln!("MAGS_QUICK_STOP {}", failure_kind(&error));
        return Err(error);
    }
    stage("revalidate");
    native::Seed::load()?;
    let active = builder.ready.context("No completed Quick Edit")?;
    stage("ready");
    Ok(active)
}
