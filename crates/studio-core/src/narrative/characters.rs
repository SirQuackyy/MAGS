//! Character bibles: `Design/characters/<slug>.md` — a small front matter (`name`, `voiceId`,
//! optional `voiceModel`, `aliases`) followed by free markdown with **Voice**, **Vocabulary**
//! and **Goals** sections. The writer agent reads them before writing lines; voice
//! generation maps speakers to ElevenLabs voices through `voiceId`.

use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

pub const CHARACTERS_DIR: &str = "Design/characters";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Character {
    pub name: String,
    /// Project-relative path of the bible.
    pub path: String,
    pub voice_id: Option<String>,
    pub voice_model: Option<String>,
    pub aliases: Vec<String>,
    /// The markdown after the front matter.
    pub body: String,
}

impl Character {
    /// Does `speaker` (from `#speaker:` or a `Name:` prefix) mean this character?
    pub fn is(&self, speaker: &str) -> bool {
        self.name.eq_ignore_ascii_case(speaker.trim()) || self.aliases.iter().any(|a| a.eq_ignore_ascii_case(speaker.trim()))
    }
}

/// Parse one bible. Without front matter the first `# Heading` is the name.
pub fn parse(path: &str, text: &str) -> Character {
    let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md").to_owned();
    let mut c = Character { name: String::new(), path: path.to_owned(), ..Default::default() };
    let text = text.replace("\r\n", "\n");
    let body = if let Some(rest) = text.strip_prefix("---\n") {
        match rest.find("\n---") {
            Some(end) => {
                for line in rest[..end].lines() {
                    let Some((k, v)) = line.split_once(':') else { continue };
                    let v = v.trim().trim_matches('"').trim_matches('\'').to_owned();
                    match k.trim().to_ascii_lowercase().as_str() {
                        "name" => c.name = v,
                        "voiceid" | "voice_id" | "voice" => c.voice_id = Some(v).filter(|v| !v.is_empty()),
                        "voicemodel" | "voice_model" | "model" => c.voice_model = Some(v).filter(|v| !v.is_empty()),
                        "aliases" => c.aliases = v.trim_matches(['[', ']']).split(',').map(|a| a.trim().trim_matches('"').to_owned()).filter(|a| !a.is_empty()).collect(),
                        _ => {}
                    }
                }
                rest[end + 4..].trim_start_matches(['-', '\n']).to_owned()
            }
            None => text.clone(),
        }
    } else {
        text.clone()
    };
    if c.name.is_empty() {
        c.name = body.lines().find_map(|l| l.strip_prefix("# ")).map(|h| h.trim().to_owned()).unwrap_or(stem);
    }
    c.body = body.trim().to_owned();
    c
}

/// All bibles under `Design/characters/` (sorted by name).
pub fn load(root: &Path) -> Vec<Character> {
    let dir = root.join(CHARACTERS_DIR);
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(&dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&p) {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("x.md");
            out.push(parse(&format!("{CHARACTERS_DIR}/{name}"), &text));
        }
    }
    out.sort_by_key(|c| c.name.to_lowercase());
    out
}

/// Names + aliases (for `Name:` speaker prefixes).
pub fn known_names(chars: &[Character]) -> BTreeSet<String> {
    chars.iter().flat_map(|c| std::iter::once(c.name.clone()).chain(c.aliases.iter().cloned())).filter(|n| !n.is_empty()).collect()
}

/// File slug for a new bible (`"Old Tom"` → `old-tom`).
pub fn slug(name: &str) -> Result<String> {
    let s: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() || s.len() > 48 {
        bail!("character name `{name}` needs 1-48 letters/digits");
    }
    Ok(s)
}

/// A new bible from the template.
pub fn template(name: &str) -> String {
    format!(
        "---\nname: {name}\nvoiceId: \nvoiceModel: \naliases: []\n---\n# {name}\n\n\
         One line: who they are and what they want in this story.\n\n\
         ## Voice\n- Tone (warm / clipped / sardonic …), sentence length, formality.\n- Verbal tics, catchphrases; what they never say.\n\n\
         ## Vocabulary\n- Words and slang they use.\n- Words they avoid.\n\n\
         ## Goals\n- What they want from the player.\n- What they hide.\n\n\
         ## Relationships\n- \n"
    )
}

/// Create `Design/characters/<slug>.md` (fails if it exists). Returns the project-relative path.
pub fn create(root: &Path, name: &str) -> Result<String> {
    let rel = format!("{CHARACTERS_DIR}/{}.md", slug(name)?);
    let p = root.join(&rel);
    if p.exists() {
        bail!("{rel} already exists");
    }
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, template(name.trim()))?;
    Ok(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_matter_and_fallbacks() {
        let c = parse("Design/characters/ann.md", "---\nname: Ann\nvoiceId: JBFqnCBsd6RMkjVDRZzb\naliases: [Annie, \"The Captain\"]\n---\n# Ann\n## Voice\nWarm.\n");
        assert_eq!(c.name, "Ann");
        assert_eq!(c.voice_id.as_deref(), Some("JBFqnCBsd6RMkjVDRZzb"));
        assert_eq!(c.aliases, vec!["Annie", "The Captain"]);
        assert!(c.is("the captain") && c.is("ANN") && !c.is("Bob"));
        assert!(c.body.starts_with("# Ann"));
        let d = parse("Design/characters/old-tom.md", "# Old Tom\nGrumpy.");
        assert_eq!(d.name, "Old Tom");
        assert_eq!(d.voice_id, None);
        let e = parse("Design/characters/x.md", "no heading");
        assert_eq!(e.name, "x");
        // the template round-trips with an empty voice id
        let t = parse("Design/characters/ann.md", &template("Ann"));
        assert_eq!((t.name.as_str(), t.voice_id.clone()), ("Ann", None));
    }

    #[test]
    fn create_and_load() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(create(d.path(), "Old Tom").unwrap(), "Design/characters/old-tom.md");
        assert!(create(d.path(), "Old Tom").is_err());
        assert!(slug("!!!").is_err());
        create(d.path(), "ann").unwrap();
        let all = load(d.path());
        assert_eq!(all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["ann", "Old Tom"]);
        assert!(known_names(&all).contains("Old Tom"));
    }
}
