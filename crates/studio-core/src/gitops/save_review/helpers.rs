//! Never run repository-provided filters to render a preview. The scratch
//! repository has its own Git config, no hooks, and a private LFS cache.
use super::{Candidate, Change, Failure, Result, MAX_OUTPUT};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::Command,
};

fn program(tool: studio_proc::Tool, root: &Path) -> Option<PathBuf> {
    let path = tool.resolve(None)?.canonicalize().ok()?;
    (!path.starts_with(root) && path.is_file()).then_some(path)
}

pub(super) fn git(root: &Path) -> Result<Command> {
    let path = program(studio_proc::Tool::Git, root).ok_or(Failure::Helper)?;
    let mut cmd = studio_proc::std_command(path);
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_ATTR_SOURCE",
        "GIT_EXEC_PATH",
        "GIT_EXTERNAL_DIFF",
        "GIT_NAMESPACE",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .arg("--literal-pathspecs")
        .args([
            "-c",
            "core.splitIndex=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "status.submoduleSummary=false",
        ]);
    Ok(cmd)
}

impl Candidate<'_> {
    pub(super) fn audit(&self) -> Result<Vec<String>> {
        let mut cmd = self.command()?;
        // Config inspection itself does not dispatch a helper. Include inherited
        // settings and the effective gitdir, including the detached commit.
        cmd.args(["config", "--includes", "--null", "--get-regexp",
            r"^(core\.(repositoryformatversion|autocrlf|eol|safecrlf|filemode|ignorecase|precomposeunicode|excludesfile|attributesfile|symlinks|checkstat|trustctime)|filter\..*|lfs\.(extension\..*|storage))$"]);
        let settings =
            String::from_utf8(super::output(cmd, MAX_OUTPUT)?).map_err(|_| Failure::Helper)?;
        let mut plain = Vec::new();
        for row in settings.split_terminator('\0') {
            let (k, v) = row.split_once('\n').unwrap_or((row, "true"));
            match (k, v) {
                ("filter.lfs.clean", "git-lfs clean -- %f")
                | ("filter.lfs.smudge", "git-lfs smudge -- %f" | "git-lfs smudge --skip -- %f")
                | (
                    "filter.lfs.process",
                    "git-lfs filter-process" | "git-lfs filter-process --skip",
                )
                | ("filter.lfs.required", "true") => (),
                ("core.repositoryformatversion", "0" | "1") => (),
                _ if k.starts_with("core.") => plain.push(format!("{k}={v}")),
                _ => return Err(Failure::Helper),
            }
        }
        // LFS may read additional project-specific configuration on its own.
        if !matches!(self.root.join(".lfsconfig").symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound)
        {
            return Err(Failure::Helper);
        }
        Ok(plain)
    }

    pub(super) fn init_scratch(&self, head: &str) -> Result<()> {
        let dir = self.temp.path();
        for name in ["info", "hooks", "objects", "refs"] {
            fs::create_dir(dir.join(name)).map_err(|_| Failure::Git)?;
        }
        fs::write(dir.join("HEAD"), format!("{head}\n")).map_err(|_| Failure::Git)?;
        for name in ["info/exclude", "info/attributes"] {
            let source = self
                .objects
                .parent()
                .ok_or(Failure::Unsupported)?
                .join(name);
            match source.symlink_metadata() {
                Ok(m)
                    if m.is_file()
                        && m.len() <= MAX_OUTPUT as u64
                        && source.canonicalize().ok().as_ref() == Some(&source) =>
                {
                    fs::copy(source, dir.join(name)).map_err(|_| Failure::Git)?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(Failure::Helper),
            }
        }
        Ok(())
    }

    pub(super) fn isolate(&self, cmd: &mut Command) -> Result<()> {
        let dir = self.temp.path();
        cmd.env("GIT_DIR", dir)
            .env_remove("GIT_COMMON_DIR")
            .env("GIT_WORK_TREE", self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .arg("-c")
            .arg(format!("core.hooksPath={}", dir.join("hooks").display()));
        if self.private {
            let objects =
                std::env::join_paths([&self.objects]).map_err(|_| Failure::Unsupported)?;
            cmd.env("GIT_OBJECT_DIRECTORY", dir.join("objects"))
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects);
        } else {
            cmd.env("GIT_OBJECT_DIRECTORY", &self.objects);
        }
        for option in &self.settings {
            cmd.arg("-c").arg(option);
        }
        Ok(())
    }

    pub(super) fn pin_lfs(&self, cmd: &mut Command) -> Result<()> {
        // Never inherit process, smudge, command strings, or external paths
        // from a checkout. A missing binary must not add raw files by accident.
        let (clean, process) = if let Some(path) = &self.lfs {
            let path = path.to_str().ok_or(Failure::Helper)?;
            if path.contains(['\'', '\n', '\r']) {
                return Err(Failure::Helper);
            }
            let path = path.replace('\\', "/");
            (
                format!("'{path}' clean -- %f"),
                format!("'{path}' filter-process --skip"),
            )
        } else {
            (String::new(), String::new())
        };
        cmd.args(["-c", "filter.lfs.smudge=", "-c", "filter.lfs.required=true"])
            .arg("-c")
            .arg(format!("filter.lfs.process={process}"))
            .arg("-c")
            .arg(format!("filter.lfs.clean={clean}"))
            .arg("-c")
            .arg(format!(
                "lfs.storage={}",
                self.temp.path().join("lfs").display()
            ));
        Ok(())
    }

    pub(super) fn lfs_program(root: &Path) -> Option<PathBuf> {
        program(studio_proc::Tool::GitLfs, root)
    }

    pub(super) fn attributes<'a>(&self, files: &'a [Change]) -> Result<Vec<&'a Change>> {
        let mut lfs = Vec::new();
        for chunk in files.chunks(16) {
            let mut args = vec!["check-attr", "-z", "filter", "--"];
            args.extend(chunk.iter().map(|f| f.path.as_str()));
            let attrs = self.text(&args)?;
            let mut fields = attrs.split_terminator('\0');
            for file in chunk {
                if fields.next() != Some(file.path.as_str()) || fields.next() != Some("filter") {
                    return Err(Failure::Changed);
                }
                match fields.next() {
                    Some("unset" | "unspecified") => (),
                    Some("lfs") if file.bytes.is_none() => (),
                    Some("lfs") if self.lfs.is_some() => lfs.push(file),
                    _ => return Err(Failure::Helper),
                }
            }
            if fields.next().is_some() {
                return Err(Failure::Changed);
            }
        }
        Ok(lfs)
    }

    pub(super) fn check_lfs(&self, files: &[&Change], install: bool) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let index = git2::Index::open(&self.index()).map_err(|_| Failure::Git)?;
        for file in files {
            let entry = index
                .get_path(Path::new(&file.path), 0)
                .ok_or(Failure::Changed)?;
            let blob = self.run(&["cat-file", "blob", &entry.id.to_string()], 1024)?;
            let (oid, size) =
                super::super::inspection::lfs_pointer(&blob).ok_or(Failure::Helper)?;
            if file.sha256.as_deref() != Some(oid) || file.bytes != Some(size) {
                return Err(Failure::Changed);
            }
            if install {
                let git = self.objects.parent().ok_or(Failure::Unsupported)?;
                store(git, &self.root.join(&file.path), oid, size)?;
            }
        }
        Ok(())
    }
}

// Copy only bytes whose content and Git pointer have both been verified. Never
// overwrite or repair a pre-existing cache file, even on explicit confirmation.
fn store(git: &Path, source: &Path, oid: &str, size: u64) -> Result<()> {
    let mut dir = git.to_path_buf();
    for part in ["lfs", "objects", &oid[..2], &oid[2..4]] {
        dir.push(part);
        match fs::create_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(Failure::Git),
        }
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            || dir.canonicalize().ok().as_ref() != Some(&dir)
        {
            return Err(Failure::Helper);
        }
    }
    let target = dir.join(oid);
    let matches = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size)
            && crate::review::sha256_file(path).ok().as_deref() == Some(oid)
    };
    if matches!(target.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound) {
        let mut candidate = tempfile::NamedTempFile::new_in(&dir).map_err(|_| Failure::Git)?;
        let input = File::open(source).map_err(|_| Failure::Changed)?;
        io::copy(
            &mut io::Read::take(input, size + 1),
            candidate.as_file_mut(),
        )
        .and_then(|_| candidate.as_file().sync_all())
        .map_err(|_| Failure::Git)?;
        if !matches(candidate.path()) {
            return Err(Failure::Changed);
        }
        match candidate.persist_noclobber(&target) {
            Ok(_) => (),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(Failure::Git),
        }
    }
    if !matches(&target) {
        return Err(Failure::Changed);
    }
    Ok(())
}
