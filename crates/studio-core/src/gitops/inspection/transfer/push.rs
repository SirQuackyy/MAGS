//! Read only configuration, without resolving a URL or invoking a transport.
//! A tracking ref is evidence for a comparison, never a verified push target.
use git2::{Config, ErrorCode, Repository};
use sha2::{Digest, Sha256};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushNotice {
    Mirror,
    CustomRefs,
    Matching,
    MultipleDestinations,
    DifferentRemote,
    PushUrl,
    Rewrite,
    DifferentBranch,
    Local,
    FollowTags,
    NoDefault,
    Unknown,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PushScope {
    pub notices: Vec<PushNotice>,
    // Bind comparisons to the exact settings without retaining credentials.
    binding: [u8; 32],
}

impl fmt::Debug for PushScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushScope")
            .field("notices", &self.notices)
            .finish_non_exhaustive()
    }
}

fn setting(cfg: &Config, key: &str) -> Option<Option<String>> {
    match cfg.get_string(key) {
        Ok(s) if !s.is_empty() && s.len() <= 4096 => Some(Some(s)),
        Err(e) if e.code() == ErrorCode::NotFound => Some(None),
        _ => None,
    }
}

pub(crate) fn push_scope(repo: &Repository, branch: &str) -> Option<PushScope> {
    let cfg = repo.config().ok()?.snapshot().ok()?;
    scan(&cfg, branch)
}

fn scan(cfg: &Config, branch: &str) -> Option<PushScope> {
    use PushNotice::*;
    if branch.is_empty() || branch.len() > 1024 {
        return None;
    }
    let local = format!("branch.{branch}.");
    let tracking = setting(cfg, &format!("{local}remote"))?;
    let merge = setting(cfg, &format!("{local}merge"))?;
    let selected = setting(cfg, &format!("{local}pushremote"))?
        .or(setting(cfg, "remote.pushdefault")?)
        .or_else(|| tracking.clone());
    // Without a configured remote Git may infer the only remote or origin.
    // Never present such a guess as a destination.
    let active = selected.as_deref().map(|s| format!("remote.{s}."));
    let source = tracking.as_deref().map(|s| format!("remote.{s}."));
    let mut hash = Sha256::new();
    let mut urls = 0;
    let mut push_urls = 0;
    let mut custom = false;
    let mut rewrite = false;
    let mut entries = cfg.entries(None).ok()?;
    let mut count = 0;
    while let Some(entry) = entries.next() {
        count += 1;
        let entry = entry.ok()?;
        let name = entry.name_bytes();
        if count > 4096 || name.len() > 8192 {
            return None;
        }
        let key = std::str::from_utf8(name).ok()?;
        let rule = key.starts_with("url.")
            && (key.ends_with(".insteadof") || key.ends_with(".pushinsteadof"));
        let suffix = active
            .as_deref()
            .and_then(|prefix| key.strip_prefix(prefix));
        let fetch = source
            .as_deref()
            .and_then(|prefix| key.strip_prefix(prefix));
        if !rule
            && !matches!(suffix, Some("pushurl" | "url" | "push" | "mirror"))
            && !matches!(fetch, Some("fetch" | "url"))
            && !matches!(
                key,
                "push.default" | "push.followtags" | "remote.pushdefault"
            )
            && !matches!(
                key.strip_prefix(&local),
                Some("remote" | "merge" | "pushremote")
            )
        {
            continue;
        }
        let value = if entry.has_value() {
            entry.value_bytes()
        } else {
            &[]
        };
        if value.len() > 8192 {
            return None;
        }
        hash.update(name);
        hash.update([0, u8::from(entry.has_value())]);
        hash.update(value);
        hash.update([0]);
        rewrite |= rule;
        match suffix {
            Some("url") => urls += 1,
            Some("pushurl") => push_urls += 1,
            Some("push") => custom = true,
            _ => {}
        }
    }
    let enabled = |key: &str| match cfg.get_bool(key) {
        Ok(v) => Some(v),
        Err(e) if e.code() == ErrorCode::NotFound => Some(false),
        _ => None,
    };
    let mirror = if let Some(prefix) = &active {
        enabled(&format!("{prefix}mirror"))?
    } else {
        false
    };
    let mut notices = Vec::new();
    let mode = setting(cfg, "push.default")?
        .unwrap_or_else(|| "simple".into())
        .to_ascii_lowercase();
    let no_rule = !custom && !mirror;
    let flags = [
        (mirror, Mirror),
        (custom, CustomRefs),
        (no_rule && mode == "matching", Matching),
        (
            push_urls > 1 || (push_urls == 0 && urls > 1),
            MultipleDestinations,
        ),
        (selected.is_some() && selected != tracking, DifferentRemote),
        (push_urls > 0, PushUrl),
        (rewrite, Rewrite),
        (
            merge.is_some_and(|s| s != format!("refs/heads/{branch}")),
            DifferentBranch,
        ),
        (selected.as_deref() == Some("."), Local),
        (enabled("push.followtags")?, FollowTags),
        (no_rule && mode == "nothing", NoDefault),
        (
            selected.is_none()
                || (urls == 0 && push_urls == 0)
                || !matches!(
                    mode.as_str(),
                    "nothing" | "matching" | "simple" | "current" | "upstream" | "tracking"
                ),
            Unknown,
        ),
    ];
    for (condition, notice) in flags {
        if condition {
            notices.push(notice);
        }
    }
    Some(PushScope {
        notices,
        binding: hash.finalize().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use PushNotice::*;

    fn inspect(extra: &str) -> Option<PushScope> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let bytes = format!(
            r#"[branch "level"]
    remote = studio
    merge = refs/heads/level
[remote "studio"]
    url = https://user:token@example.invalid/secret.git
    fetch = +refs/heads/*:refs/remotes/studio/*
{extra}"#
        );
        std::fs::write(&path, &bytes).unwrap();
        let config = Config::open(&path).unwrap();
        let result = scan(&config, "level");
        assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
        if let Some(scope) = &result {
            let printed = format!("{scope:?}");
            for private in [
                "user",
                "token",
                "secret",
                "example.invalid",
                "private",
                "binding",
            ] {
                assert!(!printed.contains(private));
            }
        }
        result
    }

    #[test]
    fn rechecks_a_configured_destination_without_a_cached_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        // No remote is ever opened. Use a unique name so a global Git
        // default cannot provide the target under test.
        let mut cfg = repo.config().unwrap();
        cfg.set_str("branch.feat.pushremote", "mags-offline-target")
            .unwrap();
        let key = "remote.mags-offline-target.url";
        cfg.set_str(key, "file:///offline.git").unwrap();
        let first = push_scope(&repo, "feat").unwrap();
        assert!(first.notices.contains(&DifferentRemote));
        cfg.set_str(key, "file:///other.git").unwrap();
        let second = push_scope(&repo, "feat").unwrap();
        assert_ne!(first, second);
        assert_eq!(first.notices, second.notices);
        assert!(repo.head().is_err());
        assert!(!repo.path().join("FETCH_HEAD").exists());
    }

    #[test]
    fn destination_changes_invalidate_equal_visible_warnings() {
        let clean = inspect("").unwrap();
        assert!(clean.notices.is_empty());
        let first = inspect("pushurl = file:///private/one").unwrap();
        let second = inspect("pushurl = file:///private/two").unwrap();
        assert_eq!(first.notices, vec![PushUrl]);
        assert_eq!(first.notices, second.notices);
        assert_ne!(first, second);
        assert_ne!(clean, first);
        assert_eq!(clean, inspect("[user]\nname = unrelated").unwrap());
    }

    #[test]
    fn branch_push_remote_takes_precedence_over_repository_default() {
        let config = r#"[remote]
    pushDefault = other
[remote "other"]
    url = file:///private
    mirror
"#;
        assert_eq!(
            inspect(config).unwrap().notices,
            vec![Mirror, DifferentRemote]
        );
        assert!(
            inspect(&format!("{config}[branch \"level\"]\npushRemote = studio"))
                .unwrap()
                .notices
                .is_empty()
        );
    }

    #[test]
    fn multiple_destinations_refspecs_and_tags_are_independent() {
        let a=inspect("url = file:///private\npush = +refs/heads/*:refs/heads/*\n[push]\nfollowTags = true\ndefault = matching").unwrap();
        assert_eq!(
            a.notices,
            vec![CustomRefs, MultipleDestinations, FollowTags]
        );
        let b = inspect("pushurl = file:///private/a\npushurl = file:///private/b").unwrap();
        assert_eq!(b.notices, vec![MultipleDestinations, PushUrl]);
        let c = inspect("url = file:///private\npushurl = file:///private/out").unwrap();
        assert_eq!(c.notices, vec![PushUrl]);
        let d = inspect("[push]\ndefault = matching").unwrap();
        assert_eq!(d.notices, vec![Matching]);
    }

    #[test]
    fn conservative_on_rewrite_local_tracking_invalid_boolean_and_absent_settings() {
        assert_eq!(
            inspect("[url \"file:///private/\"]\npushInsteadOf = git://")
                .unwrap()
                .notices,
            vec![Rewrite]
        );
        assert_eq!(
            inspect("[push]\ndefault = nothing").unwrap().notices,
            vec![NoDefault]
        );
        let diff = inspect("[branch \"level\"]\nmerge = refs/heads/main").unwrap();
        assert!(diff.notices.contains(&DifferentBranch));
        assert!(inspect("mirror = maybe").is_none());
        assert_eq!(
            scan(&Config::new().unwrap(), "feature").unwrap().notices,
            vec![Unknown]
        );
    }
}
