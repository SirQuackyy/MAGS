//! Render only public review text. Never edit the verified files. The relay
//! still independently checks every field before uploading anything.
use super::*;
use regex::Regex;
use std::sync::OnceLock;

fn paths() -> &'static Regex {
    static PATH: OnceLock<Regex> = OnceLock::new();
    PATH.get_or_init(|| {
        Regex::new(r"(?i)(?:/users/|/home/|[a-z]:\\|/private/var/)[^\r\n]*").unwrap()
    })
}

fn public(text: &str) -> Result<()> {
    static PROTECTED: OnceLock<Regex> = OnceLock::new();
    let filter = PROTECTED.get_or_init(|| Regex::new(
        r#"(?i)[\u202a-\u202e\u2066-\u2069]|-----BEGIN [^-\n]*PRIVATE KEY-----|\b(?:Bearer\s+\S+|(?:github_pat_|gh[opusr]_|sk-)[A-Za-z0-9_-]{12,}|(?:AKIA|ASIA)[A-Z0-9]{16})|(?:password|api[_ -]?key|access[_ -]?token|refresh[_ -]?token|client[_ -]?secret)["']?\s*[:=]\s*[^\s,;}]+"#
    ).unwrap());
    ensure!(!filter.is_match(text), "Restricted review text");
    Ok(())
}

pub(super) fn label(text: &str) -> Result<()> {
    public(text)?;
    ensure!(
        !paths().is_match(text) && preview_text(text) == text,
        "Restricted review text"
    );
    Ok(())
}

pub(super) fn path(name: &str) -> Result<()> {
    label(name)?;
    ensure!(
        matches!(
            name.split_once('/').map(|(root, _)| root),
            Some("Assets" | "Packages" | "ProjectSettings" | "Docs" | "Design" | "Art" | "Tests")
        ),
        "Restricted project file"
    );
    Ok(())
}

pub(super) fn render(text: &str, prose: bool) -> Result<String> {
    // Do not mask a private-key header and accidentally expose its body.
    public(text)?;
    let text = preview_text(text);
    if !paths().is_match(&text) {
        return Ok(text.into_owned());
    }
    ensure!(prose, "Restricted source path");
    // A local directory can contain whitespace. Hide the rest of that line
    // and preserve the hunk, diff prefixes and following lines.
    Ok(paths()
        .replace_all(&text, "[local path hidden]")
        .into_owned())
}

pub(super) fn prose(path: &str) -> bool {
    (path.starts_with("Docs/") || path.starts_with("Design/"))
        && path.to_ascii_lowercase().ends_with(".md")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_paths_stay_local_and_unrelated_lines_remain_visible() -> Result<()> {
        for root in [
            "/Users/test/",
            "/home/test/",
            "/private/var/tmp/",
            r"C:\Users\test\",
        ] {
            let raw = format!("+- Producer checkout — {root}Private Files/crew\r\n+Keep this ✓\n");
            assert_eq!(
                render(&raw, true)?,
                "+- Producer checkout — [local path hidden]\r\n+Keep this ✓\n"
            );
            assert!(render(&raw, false).is_err());
            assert!(label(&raw).is_err());
        }
        assert!(prose("Design/characters/HJB-17/draw-crew.md"));
        assert!(!prose("Assets/Code.cs"));
        assert!(path("_Staging/audio.wav").is_err());
        assert!(render("/home/test/ -----BEGIN PRIVATE KEY-----\nvalue", true).is_err());
        assert!(render("test\u{202e}", true).is_err());
        assert!(render("password = confidential", true).is_err());
        assert!(render("token = some.long.variable;", false)?.contains("hidden"));
        Ok(())
    }
}
