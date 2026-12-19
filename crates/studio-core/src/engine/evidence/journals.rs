//! Project publications may reconcile a strictly additive role journal.
//! Preserve local bullets in the working tree. Phone approvals additionally
//! pin the private snapshot before any write.
use super::*;
const CONFLICT: &str =
    "Overlapping local edits in a role journal. Check both copies on the desktop.";
#[derive(Serialize)]
pub(super) struct Append {
    pub(super) name: String,
    before: String,
    pub(super) suffix: String,
}

pub(super) fn plan(root: &Path, base: Oid, head: Oid) -> Result<Vec<Append>> {
    let mut notes = Vec::new();
    gitops::inspect_worktree(root, base, head, |name| {
        notes.push(read_append(root, base, head, name)?);
        Ok(())
    })?;
    notes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(notes)
}

pub(super) fn read_append(root: &Path, base: Oid, head: Oid, name: &str) -> Result<Append> {
    ensure!(
        crate::roles::ALL_ROLES
            .iter()
            .any(|r| name == format!(".gamedev-agent/{}/MEMORY.md", r.dir())),
        "Overlapping local edits"
    );
    let repo = Repository::open(root)?;
    let read = |id| -> Result<String> {
        let entry = repo.find_commit(id)?.tree()?.get_path(Path::new(name))?;
        ensure!(
            entry.filemode() == 0o100644 && entry.name()? == "MEMORY.md",
            CONFLICT
        );
        let blob = repo.find_blob(entry.id())?;
        ensure!(blob.size() <= LIMIT, CONFLICT);
        Ok(std::str::from_utf8(blob.content())?.to_owned())
    };
    let (old, next) = (read(base)?, read(head)?);
    let (_, before) = snapshot(root, name, false)?;
    let suffix = addition(&old, &before, &next).context(CONFLICT)?.to_owned();
    Ok(Append {
        name: name.to_owned(),
        before,
        suffix,
    })
}

const LIMIT: usize = 1024 * 1024;
fn addition<'a>(old: &str, local: &str, next: &'a str) -> Option<&'a str> {
    if [old, local, next]
        .iter()
        .any(|s| !s.ends_with('\n') || s.contains(['\0', '\r']))
    {
        return None;
    }
    let extra = next.strip_prefix(old)?;
    let bullet = |s: &str| s.strip_prefix("- ").is_some_and(|b| !b.trim().is_empty());
    if !extra.lines().any(bullet)
        || extra
            .lines()
            .any(|s| !(s.is_empty() || bullet(s) || s.starts_with("## ")))
    {
        return None;
    }
    // A previous install can have appended the incoming text before Git
    // refused an index or ref race. Never write that suffix a second time.
    let (body, pending) = match local.strip_suffix(extra) {
        Some(prefix) if prefix.len() >= old.len() => (prefix, ""),
        _ => (local, extra),
    };
    // Earlier publications can leave the user's extra bullets before the
    // last committed entry. Every original line must still be present in
    // order. Reject edits, removals, duplicate text and local headings.
    let mut original = old.lines().peekable();
    let committed: std::collections::HashSet<_> = next.lines().collect();
    for line in body.lines() {
        if original.peek() == Some(&line) {
            original.next();
        } else if !bullet(line) || committed.contains(line) {
            return None;
        }
    }
    (original.next().is_none() && local.len() + pending.len() <= LIMIT).then_some(pending)
}

// Resolve each component relative to an already opened directory. A changed
// symlink, hard link, FIFO, or executable is never a writable journal.
#[cfg(unix)]
fn snapshot(root: &Path, name: &str, append: bool) -> Result<(File, String)> {
    use std::io::Read;
    use std::os::unix::{
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    };
    let mut file = File::open(root)?;
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        let part = std::ffi::CString::new(part)?;
        let flags = if parts.peek().is_some() {
            libc::O_DIRECTORY | libc::O_RDONLY
        } else if append {
            libc::O_RDWR | libc::O_APPEND
        } else {
            libc::O_RDONLY
        };
        // SAFETY: the parent and CString remain live through openat. Each
        // successful call transfers its new descriptor to exactly one File.
        let fd = unsafe {
            libc::openat(
                file.as_raw_fd(),
                part.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error()).context(CONFLICT);
        }
        file = unsafe { File::from_raw_fd(fd) };
    }
    let m = file.metadata()?;
    ensure!(
        m.is_file() && m.nlink() == 1 && m.mode() & 0o7111 == 0 && m.len() <= LIMIT as u64,
        CONFLICT
    );
    let mut text = String::new();
    (&file).take(LIMIT as u64 + 1).read_to_string(&mut text)?;
    ensure!(text.len() == m.len() as usize, CONFLICT);
    Ok((file, text))
}

#[cfg(not(unix))]
fn snapshot(_: &Path, _: &str, _: bool) -> Result<(File, String)> {
    anyhow::bail!(CONFLICT)
}

impl Append {
    pub(super) fn append(&self, root: &Path) -> Result<()> {
        use std::io::Write;
        let (mut file, current) = snapshot(root, &self.name, true)?;
        ensure!(current == self.before, CONFLICT);
        if !self.suffix.is_empty() {
            ensure!(
                file.write(self.suffix.as_bytes())? == self.suffix.len(),
                CONFLICT
            );
            file.sync_data()?;
        }
        let (_, after) = snapshot(root, &self.name, false)?;
        ensure!(
            after.strip_prefix(&self.before) == Some(self.suffix.as_str()),
            CONFLICT
        );
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;
    const NOTE: &str = ".gamedev-agent/2d-ui-design/MEMORY.md";
    const OLD: &str = "## Notes\n- Initial\n";
    const LOCAL: &str = "- Local one\n- Local two\n";
    const REMOTE: &str = "- Catalogue\n\n## Concept references\n- Rulers\n";

    fn fixture(add_file: bool) -> Result<(tempfile::TempDir, String, String)> {
        let dir = init_repo();
        let root = dir.path();
        let path = root.join(NOTE);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, OLD)?;
        let base = commit_all(root, "base")?.unwrap();
        git(root, &["checkout", "-qb", "candidate"])?;
        fs::write(&path, format!("{OLD}{REMOTE}"))?;
        if add_file {
            fs::write(root.join("New.txt"), "included")?;
        }
        let tip = commit_all(root, "incoming")?.unwrap();
        git(root, &["checkout", "-q", "main"])?;
        fs::write(&path, format!("{OLD}{LOCAL}"))?;
        Ok((dir, base, tip))
    }

    #[test]
    fn project_apply_preserves_unstaged_notes_and_the_verified_tree() -> Result<()> {
        for added in [false, true] {
            let (dir, base, tip) = fixture(added)?;
            let root = dir.path();
            let note = root.join(NOTE);
            let other = root.join("Assets/_Project/Scripts/A.cs");
            fs::write(&other, "unrelated")?;
            assert!(advance(root, "main", &base, &tip).is_err());
            assert!(check_checkout(root, &base, &tip).is_err());
            project_ready(root, base.parse()?, tip.parse()?)?;
            advance_project(root, "main", &base, &tip)?;
            assert_eq!(fs::read_to_string(&note)?, format!("{OLD}{LOCAL}{REMOTE}"));
            assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), tip);
            assert_eq!(
                git(root, &["show", &format!("HEAD:{NOTE}")])?,
                format!("{OLD}{REMOTE}")
            );
            assert_eq!(git(root, &["diff", "--cached", "--name-only"])?, "");
            assert_eq!(fs::read_to_string(&other)?, "unrelated");
            assert_eq!(root.join("New.txt").exists(), added);
        }
        Ok(())
    }

    #[test]
    fn detects_local_changes_links_staging_and_editor_race() -> Result<()> {
        let (dir, base, tip) = fixture(true)?;
        let root = dir.path();
        let file = root.join(NOTE);
        let ready = || project_ready(root, base.parse()?, tip.parse()?);
        git(root, &["add", NOTE])?;
        assert!(ready().is_err());
        git(root, &["restore", "--staged", NOTE])?;
        let link = root.join("copy");
        fs::hard_link(&file, &link)?;
        assert!(ready().is_err());
        fs::remove_file(&file)?;
        std::os::unix::fs::symlink(&link, &file)?;
        assert!(ready().is_err());
        fs::remove_file(&file)?;
        fs::rename(&link, &file)?;
        ready()?;
        BEFORE_INSTALL.set(Some(|r| {
            fs::write(r.join(NOTE), "new editor content").unwrap()
        }));
        assert!(advance_project(root, "main", &base, &tip).is_err());
        assert_eq!(fs::read_to_string(file)?, "new editor content");
        assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), base);
        assert_eq!(git(root, &["diff", "--cached", "--name-only"])?, "");
        assert!(!root.join("New.txt").exists());
        assert!(ready().is_err());
        Ok(())
    }

    #[test]
    fn accepts_only_extra_bullets_and_unambiguous_suffixes() {
        let local = format!("{OLD}{LOCAL}");
        let next = format!("{OLD}{REMOTE}");
        for changed in [
            "",
            "## Edited\n- Initial\n",
            "## Notes\n",
            &format!("{OLD}## Local\n"),
            &format!("{OLD}- Catalogue\n"),
            &format!("{OLD}bad\n"),
        ] {
            assert_eq!(addition(OLD, changed, &next), None);
        }
        assert_eq!(addition(OLD, &local, "- Different\n"), None);
        assert_eq!(addition(OLD, &local, &next), Some(REMOTE));
        let already = format!("{local}{REMOTE}");
        assert_eq!(addition(OLD, &already, &next), Some(""));
        assert_eq!(
            addition(&next, &already, &format!("{next}- More\n")),
            Some("- More\n")
        );
    }
}
