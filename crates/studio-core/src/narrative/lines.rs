//! Spoken-line extraction (`dialogue_lines`) and stable line ids.
//!
//! Every line of content gets a stable id tag (`#id:intro_3fa2c1`) the game, the voice clips
//! (`<id>.wav`) and the subtitle table (`Dialogue` collection, key = id) share. The speaker
//! comes from a `#speaker:Name` tag, or a `Name: text` prefix when `Name` is a known character
//! (Design/characters). Tags on the line(s) right above a line belong to it (ink semantics).
//!
//! Adding ids is idempotent: lines that already carry `#id:` are never touched, generated ids
//! are unique across all files, and the tag goes at the end of the line — or, for a line that
//! ends in a divert (where a trailing tag would swallow the divert), on its own line above.

use super::ink::{brace_regions, parse_diverts, without_tags, Item, ItemKind, Story};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    /// Narration or dialogue that the game prints/speaks.
    Line,
    /// Choice text the player picks (not voiced by default).
    Choice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogueLine {
    pub id: Option<String>,
    pub file: String,
    pub line: usize,
    /// Knot / stitch path (`(root)` for top-level content).
    pub section: String,
    pub kind: LineKind,
    pub speaker: Option<String>,
    /// `tag` (`#speaker:`) or `prefix` (`Name: …`).
    pub speaker_source: Option<String>,
    /// What is spoken: tags, diverts, glue and the speaker prefix removed.
    pub text: String,
    /// Contains inline logic / alternatives (`{…}`) — the spoken text varies at run time.
    pub dynamic: bool,
    pub tags: Vec<String>,
}

fn tag_value<'a>(tags: &'a [String], key: &str) -> Option<&'a str> {
    tags.iter().find_map(|t| {
        let (k, v) = t.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(key)).then(|| v.trim()).filter(|v| !v.is_empty())
    })
}

/// Visible text of an item: no tags, diverts, glue, labels; choice `[…]` handling per `kind`.
fn visible(item: &Item, choice_display: bool) -> (String, bool) {
    let mut s = without_tags(&item.content).to_owned();
    // branch prefixes inside multi-line conditionals: `- cond: text` / `- else: text`
    if item.in_block {
        if let Some(rest) = s.trim_start().strip_prefix('-') {
            s = rest.to_owned();
            if !item.in_sequence {
                if let Some((cond, text)) = s.split_once(':') {
                    let c = cond.trim();
                    let looks_like_condition = c == "else" || c.contains(['<', '>', '=', '!', '(', ')', '&', '|']) || (!c.is_empty() && !c.contains(' ') && c.chars().all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '.'));
                    if looks_like_condition {
                        s = text.to_owned();
                    }
                }
            }
        }
        if s.trim() == "}" || (s.trim().ends_with(':') && s.trim_start().starts_with('{')) {
            return (String::new(), false);
        }
    }
    // leading choice conditions `{flag}`
    if matches!(item.kind, ItemKind::Choice { .. }) {
        let mut t = s.trim_start();
        while t.starts_with('{') {
            match t.find('}') {
                Some(e) => t = t[e + 1..].trim_start(),
                None => break,
            }
        }
        s = t.to_owned();
        // `before [inside] after`: display = before+inside, output = before+after
        if let (Some(a), Some(b)) = (s.find('['), s.find(']')) {
            if a < b {
                s = if choice_display { format!("{}{}", &s[..a], &s[a + 1..b]) } else { format!("{}{}", &s[..a], &s[b + 1..]) };
            }
        }
    }
    // cut diverts / threads
    let mut cut = s.len();
    for pat in ["->", "<-"] {
        if let Some(i) = s.find(pat) {
            if !s[..i].ends_with('\\') {
                cut = cut.min(i);
            }
        }
    }
    let mut s = s[..cut].replace("<>", " ");
    let dynamic = !brace_regions(&s).is_empty() || s.contains('{');
    let mut stripped = s.clone();
    for r in brace_regions(&s) {
        stripped = stripped.replacen(&format!("{{{r}}}"), "", 1);
    }
    // an unclosed `{` opens a multi-line block (`{ x > 1:`) — not text
    if let Some(open) = stripped.find('{') {
        stripped.truncate(open);
    }
    if stripped.trim().is_empty() {
        s.clear();
    }
    let s = s.replace("\\#", "#").replace("\\/", "/").replace("\\{", "{").replace("\\}", "}");
    (s.split_whitespace().collect::<Vec<_>>().join(" "), dynamic)
}

/// `Name: text` → (Name, text) when Name is a known character (case-insensitive).
fn speaker_prefix<'a>(text: &'a str, known: &BTreeSet<String>) -> Option<(String, &'a str)> {
    let (name, rest) = text.split_once(':')?;
    let n = name.trim();
    if n.is_empty() || n.len() > 40 || rest.trim().is_empty() {
        return None;
    }
    let hit = known.iter().find(|k| k.eq_ignore_ascii_case(n))?;
    Some((hit.clone(), rest.trim_start()))
}

/// Every spoken line and choice in a story, in file order. `known` = character names.
pub fn extract(story: &Story, known: &BTreeSet<String>) -> Vec<DialogueLine> {
    let mut out = vec![];
    for s in &story.sections {
        let mut above: Vec<String> = vec![];
        for it in &s.items {
            match it.kind {
                ItemKind::Tag => {
                    above.extend(it.tags.iter().cloned());
                    continue;
                }
                ItemKind::Logic => {
                    above.clear();
                    continue;
                }
                _ => {}
            }
            let kind = if matches!(it.kind, ItemKind::Choice { .. }) { LineKind::Choice } else { LineKind::Line };
            let (text, dynamic) = visible(it, kind == LineKind::Choice);
            if text.is_empty() {
                above.clear();
                continue;
            }
            let mut tags = std::mem::take(&mut above);
            tags.extend(it.tags.iter().cloned());
            let mut speaker = tag_value(&tags, "speaker").map(str::to_owned);
            let mut source = speaker.as_ref().map(|_| "tag".to_owned());
            let mut spoken = text.clone();
            if let Some((name, rest)) = speaker_prefix(&text, known) {
                if speaker.is_none() || speaker.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&name)) {
                    if speaker.is_none() {
                        source = Some("prefix".into());
                    }
                    speaker = Some(speaker.unwrap_or(name));
                    spoken = rest.to_owned();
                }
            }
            out.push(DialogueLine {
                id: tag_value(&tags, "id").map(str::to_owned),
                file: it.file.clone(),
                line: it.line,
                section: super::check::node_id(s),
                kind,
                speaker,
                speaker_source: source,
                text: spoken,
                dynamic,
                tags,
            });
        }
    }
    out
}

/// One `#id:` insertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdInsertion {
    pub file: String,
    /// 1-based line of the content line (before the edit).
    pub line: usize,
    pub id: String,
    /// `endOfLine` or `lineAbove`.
    pub mode: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdEdit {
    pub inserted: Vec<IdInsertion>,
    /// Lines that need an id by hand (choices, gathers with diverts, block comments).
    pub manual: Vec<(String, usize, String)>,
    /// New file texts (only files that changed).
    pub files: BTreeMap<String, String>,
}

fn scope_slug(section: &str, file: &str) -> String {
    let base = if section == "(root)" { file.rsplit('/').next().unwrap_or(file).trim_end_matches(".ink").to_owned() } else { section.replace('.', "_") };
    let mut s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_');
    let s: String = s.chars().take(32).collect();
    if s.is_empty() {
        "line".into()
    } else {
        s
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Generate a unique id for `line` (stable for the same file/section/text/occurrence).
fn make_id(l: &DialogueLine, occurrence: usize, taken: &BTreeSet<String>) -> String {
    let scope = scope_slug(&l.section, &l.file);
    let h = hex(&Sha256::digest(format!("{}\0{}\0{}\0{occurrence}", l.file, l.section, l.text).as_bytes()));
    for len in [6, 8, 10, 12] {
        let id = format!("{scope}_{}", &h[..len]);
        if !taken.contains(&id) {
            return id;
        }
    }
    let mut n = 2;
    loop {
        let id = format!("{scope}_{}_{n}", &h[..12]);
        if !taken.contains(&id) {
            return id;
        }
        n += 1;
    }
}

/// Byte offset of a `//` comment start (not escaped) in a raw source line.
fn comment_start(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == b'/' && b[i + 1] == b'/' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Add `#id:` tags to every spoken line (kind `Line`) that has none. `sources` are the raw file
/// texts keyed by the same paths the story was parsed from.
pub fn add_missing_ids(stories: &[Story], sources: &BTreeMap<String, String>, known: &BTreeSet<String>) -> IdEdit {
    let mut all: Vec<DialogueLine> = stories.iter().flat_map(|s| extract(s, known)).collect();
    // a file included by two stories would appear twice
    let mut seen_pos = BTreeSet::new();
    all.retain(|l| seen_pos.insert((l.file.clone(), l.line)));
    let mut taken: BTreeSet<String> = all.iter().filter_map(|l| l.id.clone()).collect();
    let mut occurrences: BTreeMap<(String, String, String), usize> = BTreeMap::new();
    let mut edit = IdEdit::default();
    // (file → [(line, id, above)])
    let mut plan: BTreeMap<String, Vec<(usize, String, bool)>> = BTreeMap::new();
    for l in &all {
        if l.kind != LineKind::Line || l.id.is_some() {
            continue;
        }
        let Some(src) = sources.get(&l.file) else { continue };
        let raw_line = src.split('\n').nth(l.line - 1).unwrap_or("").trim_end_matches('\r');
        let code = &raw_line[..comment_start(raw_line).unwrap_or(raw_line.len())];
        let trimmed = code.trim_start();
        let is_gather = trimmed.starts_with('-') && !trimmed.starts_with("->");
        let has_divert = !parse_diverts(code, false).is_empty() || code.contains("->") || code.contains("<-");
        if code.contains("/*") || code.contains("*/") || (is_gather && has_divert) {
            edit.manual.push((l.file.clone(), l.line, l.text.clone()));
            continue;
        }
        let key = (l.file.clone(), l.section.clone(), l.text.clone());
        let occ = occurrences.entry(key).or_default();
        let id = make_id(l, *occ, &taken);
        *occ += 1;
        taken.insert(id.clone());
        // a tag after a divert would swallow it (tags run to the end of the line) → own line above;
        // a gather's first line is its own weave point, so it keeps the tag at the end
        let above = has_divert;
        plan.entry(l.file.clone()).or_default().push((l.line, id.clone(), above));
        edit.inserted.push(IdInsertion { file: l.file.clone(), line: l.line, id, mode: if above { "lineAbove".into() } else { "endOfLine".into() } });
    }
    for (file, mut items) in plan {
        let src = &sources[&file];
        let crlf = src.contains("\r\n");
        let mut lines: Vec<String> = src.split('\n').map(|l| l.trim_end_matches('\r').to_owned()).collect();
        items.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (line, id, above) in items {
            let ix = line - 1;
            if ix >= lines.len() {
                continue;
            }
            let cur = lines[ix].clone();
            if above {
                let indent: String = cur.chars().take_while(|c| c.is_whitespace()).collect();
                lines.insert(ix, format!("{indent}#id:{id}"));
            } else {
                let cut = comment_start(&cur).unwrap_or(cur.len());
                let (code, comment) = cur.split_at(cut);
                let code = code.trim_end();
                lines[ix] = if comment.is_empty() { format!("{code} #id:{id}") } else { format!("{code} #id:{id} {comment}") };
            }
        }
        let text = lines.join(if crlf { "\r\n" } else { "\n" });
        edit.files.insert(file, text);
    }
    edit
}

#[cfg(test)]
mod tests {
    use super::super::ink::parse_stories;
    use super::*;

    fn known() -> BTreeSet<String> {
        ["Ann".to_string(), "Bob".into()].into()
    }

    const SRC: &str = "-> meet\n=== meet ===\n# speaker:Ann\nHello there! // greeting\nBob: Hi Ann. -> chat\n= chat\n* [Ask about {weather}] Ann: Nice day? #speaker:Ann\n* Leave -> END\n- You have {gold} coins.\n{ gold > 0:\n  - rich: Rich!\n  - else: Poor.\n}\nDone. #id:meet_done\n-> END\n";

    #[test]
    fn extracts_speakers_text_and_dynamic() {
        let st = parse_stories(&[("N/main.ink".into(), SRC.into())]);
        let lines = extract(&st[0], &known());
        let t: Vec<(&str, Option<&str>, LineKind)> = lines.iter().map(|l| (l.text.as_str(), l.speaker.as_deref(), l.kind)).collect();
        assert_eq!(t[0], ("Hello there!", Some("Ann"), LineKind::Line), "{lines:#?}");
        assert_eq!(lines[0].speaker_source.as_deref(), Some("tag"));
        assert_eq!(t[1], ("Hi Ann.", Some("Bob"), LineKind::Line));
        assert_eq!(lines[1].speaker_source.as_deref(), Some("prefix"));
        // choice display text includes the [bracket] part
        assert_eq!(t[2].0, "Ask about {weather}");
        assert_eq!(t[2].2, LineKind::Choice);
        assert!(lines[2].dynamic);
        assert_eq!(t[3], ("Leave", None, LineKind::Choice));
        assert_eq!(t[4].0, "You have {gold} coins.");
        assert!(lines[4].dynamic);
        assert_eq!(t[5].0, "Rich!");
        assert_eq!(t[6].0, "Poor.");
        assert_eq!(lines[7].id.as_deref(), Some("meet_done"));
        assert_eq!(lines.len(), 8, "the `{{ gold > 0:` opener, `}}` and pure diverts are not lines");
    }

    #[test]
    fn id_insertion_is_idempotent_and_keeps_diverts() {
        let path = "N/main.ink".to_string();
        let sources: BTreeMap<String, String> = [(path.clone(), SRC.to_string())].into();
        let st = parse_stories(&[(path.clone(), SRC.into())]);
        let edit = add_missing_ids(&st, &sources, &known());
        let text = &edit.files[&path];
        // end-of-line tag keeps the comment after it
        assert!(text.contains("Hello there! #id:meet_"), "{text}");
        assert!(text.contains(" // greeting"));
        // a divert line gets its id on a line above
        let lines: Vec<&str> = text.lines().collect();
        let bob = lines.iter().position(|l| l.starts_with("Bob: Hi Ann. -> chat")).unwrap();
        assert!(lines[bob - 1].starts_with("#id:meet_"), "{text}");
        // existing ids untouched, choices not tagged automatically
        assert_eq!(text.matches("#id:meet_done").count(), 1);
        assert!(!lines.iter().any(|l| l.starts_with('*') && l.contains("#id:")));
        // ids unique
        let ids: Vec<&String> = edit.inserted.iter().map(|i| &i.id).collect();
        let uniq: BTreeSet<&String> = ids.iter().copied().collect();
        assert_eq!(ids.len(), uniq.len());
        // second run on the edited text adds nothing and yields the same line list
        let sources2: BTreeMap<String, String> = [(path.clone(), text.clone())].into();
        let st2 = parse_stories(&[(path.clone(), text.clone())]);
        let again = add_missing_ids(&st2, &sources2, &known());
        assert!(again.inserted.is_empty() && again.files.is_empty(), "{again:#?}");
        let l2 = extract(&st2[0], &known());
        assert!(l2.iter().filter(|l| l.kind == LineKind::Line).all(|l| l.id.is_some()), "{l2:#?}");
        assert_eq!(l2.iter().filter(|l| l.kind == LineKind::Line).count(), 6);
        // the edited story still parses to the same diverts
        let f = super::super::check::check_story(&st2[0]);
        assert!(!f.iter().any(|x| x.kind == "unknown-target" || x.kind == "loose-end"), "{f:#?}");
    }

    #[test]
    fn ids_are_stable_for_the_same_input_and_crlf_is_kept() {
        let src = "Hi.\r\nHi.\r\n-> END\r\n";
        let path = "a.ink".to_string();
        let sources: BTreeMap<String, String> = [(path.clone(), src.to_string())].into();
        let st = parse_stories(&[(path.clone(), src.into())]);
        let a = add_missing_ids(&st, &sources, &BTreeSet::new());
        let b = add_missing_ids(&st, &sources, &BTreeSet::new());
        assert_eq!(a, b);
        assert_eq!(a.inserted.len(), 2);
        assert_ne!(a.inserted[0].id, a.inserted[1].id, "same text twice → different occurrences");
        assert!(a.inserted[0].id.starts_with("a_"));
        assert!(a.files[&path].contains("\r\n"));
    }
}
