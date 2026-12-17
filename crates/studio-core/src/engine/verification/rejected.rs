//! A previous verifier rejection is review context only. It never enters a
//! Verified record or authorizes merging, discarding, retrying or restoring.
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

const MAX_LOG: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickCompileHistory {
    Rejected {
        head: String,
        diagnostic: String,
        log_sha256: String,
    },
    Unavailable,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    idea: String,
    at: i64,
    head: String,
    editor: String,
    archive: String,
    log: String,
}

pub(super) fn key(idea: &str) -> String {
    format!("quick-compile-failure-v1:{idea}")
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn run_name(s: &str) -> bool {
    s.strip_prefix("run-").is_some_and(|name| {
        (1..=64).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_alphanumeric())
    })
}

// Show only a structured C# code from the exact bytes rejected by the
// verifier. Compiler lines can contain source, private paths and arguments.
fn diagnostic(text: &str) -> Option<String> {
    text.match_indices("error CS").find_map(|(i, prefix)| {
        if text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            return None;
        }
        let rest = &text[i + prefix.len()..];
        let digits = rest.get(..4)?;
        if digits.bytes().all(|b| b.is_ascii_digit())
            && rest[4..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '"'))
        {
            Some(format!("CS{digits}"))
        } else {
            None
        }
    })
}

pub(super) fn capture(
    idea: &str,
    at: i64,
    head: &str,
    editor: &str,
    archive: &str,
    text: &str,
) -> Option<String> {
    if idea.is_empty()
        || idea.len() > 128
        || at <= 0
        || !hex(head, 40)
        || !hex(editor, 64)
        || !run_name(archive)
        || text.len() as u64 > MAX_LOG
    {
        return None;
    }
    diagnostic(text)?;
    serde_json::to_string(&Failure {
        idea: idea.to_owned(),
        at,
        head: head.to_owned(),
        editor: editor.to_owned(),
        archive: archive.to_owned(),
        log: crate::golden::sha256_hex(text.as_bytes()),
    })
    .ok()
}

impl Failure {
    fn read_code(&self, studio: &Path) -> Option<String> {
        let mut path = studio.to_owned();
        if !fs::symlink_metadata(&path).ok()?.is_dir() {
            return None;
        }
        for part in ["verification", self.head.as_str(), self.archive.as_str()] {
            path.push(part);
            if !fs::symlink_metadata(&path).ok()?.is_dir() {
                return None;
            }
        }
        path.push("Compile.log");
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_LOG {
            return None;
        }
        let file = fs::File::open(&path).ok()?;
        let mut bytes = vec![];
        (&file).take(MAX_LOG + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != meta.len()
            || crate::golden::sha256_hex(&bytes) != self.log
            || !fs::symlink_metadata(&path).ok()?.is_file()
            || same_file::Handle::from_file(file).ok()?
                != same_file::Handle::from_path(&path).ok()?
        {
            return None;
        }
        diagnostic(std::str::from_utf8(&bytes).ok()?)
    }
}

pub(super) struct Current<'a> {
    pub idea: &'a str,
    pub checked_ms: i64,
    pub base: &'a str,
    pub head: &'a str,
    pub editor: &'a str,
    pub log: &'a str,
}

impl Current<'_> {
    pub(super) fn prior(&self, studio: &Path, raw: &str) -> Option<QuickCompileHistory> {
        if raw.len() > 2048 {
            return None;
        }
        let failed = serde_json::from_str::<Failure>(raw).ok()?;
        if failed.idea != self.idea
            || failed.at <= 0
            || failed.at >= self.checked_ms
            || failed.head == self.head
            || failed.head == self.base
            || !hex(&failed.head, 40)
            || failed.editor != self.editor
            || !hex(&failed.editor, 64)
            || !hex(&failed.log, 64)
            || failed.log == self.log
            || !run_name(&failed.archive)
        {
            return None;
        }
        Some(match failed.read_code(studio) {
            Some(diagnostic) => QuickCompileHistory::Rejected {
                head: failed.head,
                diagnostic,
                log_sha256: failed.log,
            },
            None => QuickCompileHistory::Unavailable,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::golden::sha256_hex;
    const BAD: &str = "0123456789012345678901234567890123456789";
    const EDITOR: &str = "1305d5a239aa39348630413e68f202a602e8e520a825675951249391f3b5a8fd";
    const LOG: &str = "Assets/Private.cs(3,7): error CS0103: 'private symbol' not found\n";

    fn checked() -> Current<'static> {
        Current {
            idea: "quick-A",
            checked_ms: 101,
            base: "old",
            head: "corrected",
            editor: EDITOR,
            log: "passed",
        }
    }

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("verification").join(BAD).join("run-a7bc01");
        fs::create_dir_all(&run).unwrap();
        let log = run.join("Compile.log");
        fs::write(&log, LOG).unwrap();
        let record = capture("quick-A", 100, BAD, EDITOR, "run-a7bc01", LOG).unwrap();
        (dir, log, record)
    }

    #[test]
    fn previous_failure_uses_exact_bytes_and_exports_no_log_text() {
        let (dir, _, raw) = fixture();
        let prior = checked().prior(dir.path(), &raw).unwrap();
        assert_eq!(
            prior,
            QuickCompileHistory::Rejected {
                head: BAD.into(),
                diagnostic: "CS0103".into(),
                log_sha256: sha256_hex(LOG.as_bytes())
            }
        );
        for private in ["Private.cs", "private symbol", "Assets/", "error CS0103:"] {
            assert!(!raw.contains(private));
            assert!(!format!("{prior:?}").contains(private));
        }
        assert_ne!(key("quick-A"), key("quick-B"));
    }

    #[test]
    fn only_accept_precise_diagnostic_tokens() {
        for text in [
            "error CS010",
            "error CS12345",
            "terror CS1234",
            "warning CS1234",
            "error CS１２３４",
            "error CS0001x",
            "error CS0💡7",
            "compilation unavailable",
        ] {
            assert!(diagnostic(text).is_none(), "{text}");
        }
        assert_eq!(
            diagnostic("error CS12, error CS1234: next").as_deref(),
            Some("CS1234")
        );
        assert_eq!(
            diagnostic(r#"{"diagnostic":"error CS0103"}"#).as_deref(),
            Some("CS0103")
        );
    }

    #[test]
    fn reject_stale_current_foreign_or_malformed_history() {
        let (dir, _, raw) = fixture();
        for other in [
            Current {
                idea: "quick-B",
                ..checked()
            },
            Current {
                checked_ms: 100,
                ..checked()
            },
            Current {
                checked_ms: 99,
                ..checked()
            },
            Current {
                base: BAD,
                ..checked()
            },
            Current {
                head: BAD,
                ..checked()
            },
            Current {
                editor: "other",
                ..checked()
            },
            Current {
                log: &sha256_hex(LOG.as_bytes()),
                ..checked()
            },
        ] {
            assert_eq!(other.prior(dir.path(), &raw), None);
        }
        for value in [
            "",
            "run-",
            "run-../../elsewhere",
            "run-dir\\..",
            "run-untrusted.pid",
            "run-\n",
        ] {
            assert!(capture("quick-A", 100, BAD, EDITOR, value, LOG).is_none());
            assert!(checked()
                .prior(dir.path(), &raw.replace("run-a7bc01", value))
                .is_none());
        }
        assert!(checked()
            .prior(dir.path(), &raw.replace(BAD, "../"))
            .is_none());
        assert!(checked().prior(dir.path(), &"0".repeat(2049)).is_none());
    }

    #[test]
    fn missing_modified_or_oversized_log_has_no_diagnostic_or_sha() {
        let (dir, path, raw) = fixture();
        let unavailable = || {
            assert_eq!(
                checked().prior(dir.path(), &raw),
                Some(QuickCompileHistory::Unavailable)
            )
        };
        fs::write(&path, LOG.replace("CS0103", "CS9999")).unwrap();
        unavailable();
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_LOG + 1)
            .unwrap();
        unavailable();
        fs::remove_file(&path).unwrap();
        unavailable();
    }

    #[cfg(unix)]
    #[test]
    fn reject_file_and_directory_links_even_to_original_bytes() {
        use std::os::unix::fs::symlink;
        let (dir, path, raw) = fixture();
        let original = dir.path().join("real.log");
        fs::rename(&path, &original).unwrap();
        symlink(&original, &path).unwrap();
        let unavailable = || {
            assert_eq!(
                checked().prior(dir.path(), &raw),
                Some(QuickCompileHistory::Unavailable)
            )
        };
        unavailable();
        fs::remove_file(&path).unwrap();
        fs::rename(&original, &path).unwrap();
        let run = path.parent().unwrap();
        let elsewhere = dir.path().join("other");
        fs::rename(run, &elsewhere).unwrap();
        symlink(&elsewhere, run).unwrap();
        unavailable();
    }
}
