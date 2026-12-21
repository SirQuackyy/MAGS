//! Patch timing tokens, adding a duration only after a reviewed first trim.
//! Keep TOML comments, Markdown prose, precision and clip notation intact.
use super::*;
use crate::app::cutscenes::animator::timing::Guide;
use anyhow::{bail, ensure, Context as _, Result};
use serde::Deserialize;
use std::{
    fs,
    io::{Read, Seek, Write},
    ops::Range,
};
use toml::Spanned;

const LIMIT: u64 = 2 * 1024 * 1024;
pub(super) const STALE: &str = "Script changed on disk. Cancel to reload before editing.";
const MISSING: &str = "This cue needs an explicit at value in the script.";
const AMBIGUOUS: &str = "Repeated cue identity. Edit in the script.";

fn path(root: &Path, rel: &str) -> Result<PathBuf> {
    let file = root.join(rel);
    ensure!(
        file.parent()
            .is_some_and(|d| d == root.join("Design/cutscenes"))
            && file.extension().is_some_and(|e| e == "toml" || e == "md")
            && file.canonicalize()? == file
            && file.is_file(),
        "Only local, unlinked storyboard scripts can be edited."
    );
    Ok(file)
}

pub(in crate::app::cutscenes) fn read(root: &Path, rel: &str) -> Result<Arc<str>> {
    let mut text = String::new();
    fs::File::open(path(root, rel)?)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= LIMIT,
        "Open scripts over 2 MiB in the text editor."
    );
    Ok(text.into())
}

// Windows mandatory locks also block a second handle in the same process.
// Read through the owning handle and check that the path still denotes that file.
struct ScriptLock(fs::File);

impl Drop for ScriptLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl ScriptLock {
    fn check(&mut self, root: &Path, rel: &str, base: &str, original: &fs::Metadata) -> Result<()> {
        let current = path(root, rel)?.metadata()?;
        ensure!(
            current.len() == base.len() as u64 && current.permissions() == original.permissions(),
            STALE
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                current.dev() == original.dev()
                    && current.ino() == original.ino()
                    && current.nlink() == 1,
                STALE
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                current.creation_time() == original.creation_time()
                    && current.last_write_time() == original.last_write_time(),
                STALE
            );
        }
        self.0.rewind()?;
        let mut bytes = String::new();
        (&mut self.0).take(LIMIT + 1).read_to_string(&mut bytes)?;
        ensure!(bytes == base, STALE);
        Ok(())
    }
}

pub(in crate::app::cutscenes) fn save(
    root: &Path,
    rel: &str,
    base: &str,
    text: &str,
) -> Result<()> {
    ensure!(
        text.len() as u64 <= LIMIT,
        "Script exceeds the editing limit."
    );
    let dest = path(root, rel)?;
    let lock = fs::File::open(&dest)?;
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("Script busy. Retry after the other save."))?;
    let mut lock = ScriptLock(lock);
    let metadata = lock.0.metadata()?;
    ensure!(!metadata.permissions().readonly(), "Read-only script.");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(metadata.nlink() == 1, "Linked scripts are read-only.");
    }
    lock.check(root, rel, base, &metadata)?;
    let mut staged = tempfile::NamedTempFile::new_in(dest.parent().unwrap())?;
    staged.write_all(text.as_bytes())?;
    staged.as_file().set_permissions(metadata.permissions())?;
    staged.as_file().sync_all()?;
    // Readers see one complete version. Check bytes again just before rename
    // to catch a writer that didn't participate in the advisory lock.
    lock.check(root, rel, base, &metadata)?;
    staged.persist(&dest)?;
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Script {
    shot: Vec<Shot>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Shot {
    dialogue: Vec<Cue>,
    signals: Vec<Cue>,
    triggers: Vec<Cue>,
    animations: Vec<Cue>,
}
#[derive(Deserialize)]
struct Cue {
    at: Option<Spanned<f64>>,
    duration: Option<Spanned<f64>>,
}

// Source identity never contains a sorted track index or a mutable time.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Line(String),
    Motion(String, String),
    Signal(String),
    Trigger(String, String),
}
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Key {
    pub(super) shot: String,
    kind: Kind,
    lane: Lane,
}
impl Key {
    pub fn for_event(p: &CutscenePlan, m: &tracks::Marker) -> Option<Self> {
        let (shot, kind) = match m.lane {
            Lane::Camera => return None,
            Lane::Voice => {
                let a = p.audio.get(m.index)?;
                (&a.shot, Kind::Line(a.line.clone()))
            }
            Lane::Animation => {
                let a = p.animations.get(m.index)?;
                (&a.shot, Kind::Motion(a.target.clone(), a.clip.clone()))
            }
            Lane::Dialogue | Lane::Signal => {
                let s = p.signals.get(m.index)?;
                (
                    &s.shot,
                    match s.kind.as_str() {
                        "line" => Kind::Line(s.name.strip_prefix("Line.")?.into()),
                        "trigger" => Kind::Trigger(s.target.clone()?, s.trigger.clone()?),
                        "signal" => Kind::Signal(s.name.clone()),
                        _ => return None,
                    },
                )
            }
        };
        Some(Self {
            shot: shot.clone(),
            kind,
            lane: m.lane,
        })
    }

    pub fn select(&self, p: &CutscenePlan, tracks: &Tracks) -> Result<usize> {
        unique(&tracks.events, |m| {
            Self::for_event(p, m).as_ref() == Some(self)
        })
    }
}

fn unique<T>(v: &[T], f: impl Fn(&T) -> bool) -> Result<usize> {
    let mut found = v.iter().enumerate().filter(|(_, x)| f(x));
    let (index, _) = found.next().context("Cue missing from the script.")?;
    ensure!(found.next().is_none(), AMBIGUOUS);
    Ok(index)
}

struct Token {
    range: Range<usize>,
    value: f64,
}
pub(super) struct Source {
    pub base: Arc<str>,
    pub key: Key,
    pub(super) guide: Option<Guide>,
    pub(super) original: f64,
    pub unity: cutscene::CueSource,
    name: String,
    start: Token,
    duration: Option<Token>,
    pub(super) shot_length: f64,
}

impl Source {
    pub fn open(base: Arc<str>, p: &CutscenePlan, m: &tracks::Marker) -> Result<Self> {
        let key = Key::for_event(p, m).context("Select an event marker to edit a cue.")?;
        let unity = match m.lane {
            Lane::Camera => bail!("Select a timing cue."),
            Lane::Animation => cutscene::CueSource::Animation(m.index),
            Lane::Signal | Lane::Dialogue => cutscene::CueSource::Signal(m.index),
            Lane::Voice => {
                let voice = p.audio.get(m.index).context(STALE)?;
                let name = format!("Line.{}", voice.line);
                cutscene::CueSource::Signal(unique(&p.signals, |s| {
                    s.shot == voice.shot && s.name == name && s.kind == "line"
                })?)
            }
        };
        let sc = cutscene::parse(&base)?;
        ensure!(&cutscene::plan(&sc, &p.name)? == p, STALE);
        let i = unique(&sc.shots, |s| s.id == key.shot)?;
        let shot = &sc.shots[i];
        let mut body = &*base;
        let mut skip = 0;
        if let Some((_, tail)) = base.split_once("```toml") {
            let tail = tail
                .strip_prefix("\r\n")
                .or_else(|| tail.strip_prefix('\n'))
                .unwrap_or(tail);
            skip = base.len() - tail.len();
            body = tail.split_once("```").context("Unclosed TOML block.")?.0;
        }
        let doc: Script =
            toml::from_str(body).context("Use the text editor for this TOML form.")?;
        let spans = doc.shot.get(i).context(STALE)?;
        let (cue, start, length) = match &key.kind {
            Kind::Line(line) => {
                let j = unique(&shot.dialogue, |d| &d.line == line)?;
                (spans.dialogue.get(j), shot.dialogue[j].at, None)
            }
            Kind::Motion(target, clip) => {
                let j = unique(&shot.animations, |a| &a.target == target && &a.clip == clip)?;
                let a = &shot.animations[j];
                (spans.animations.get(j), a.at, a.duration)
            }
            Kind::Signal(name) => {
                let j = unique(&shot.signals, |s| &s.name == name)?;
                (spans.signals.get(j), shot.signals[j].at, None)
            }
            Kind::Trigger(target, name) => {
                let j = unique(&shot.triggers, |s| {
                    &s.target == target && &s.trigger == name
                })?;
                (spans.triggers.get(j), shot.triggers[j].at, None)
            }
        };
        let token = |number: &Spanned<f64>, value: f64| -> Result<Token> {
            let r = number.span();
            let range = skip + r.start..skip + r.end;
            ensure!(
                number.get_ref() == &value && base.get(range.clone()).is_some(),
                STALE
            );
            Ok(Token { range, value })
        };
        let cue = cue.context(STALE)?;
        let start = token(cue.at.as_ref().context(MISSING)?, start)?;
        let duration = length
            .map(|d| token(cue.duration.as_ref().context(STALE)?, d))
            .transpose()?;
        Ok(Self {
            base,
            key,
            guide: Guide::for_plan(&sc, p, i).ok(),
            original: m.time,
            unity,
            start,
            duration,
            name: p.name.clone(),
            shot_length: shot.duration,
        })
    }
    pub fn times(&self, delta: [i32; 2]) -> (f64, Option<f64>) {
        self.times_from(delta, [None; 2], None)
    }

    pub fn times_from(
        &self,
        delta: [i32; 2],
        anchor: [Option<f64>; 2],
        imported: Option<&cutscene::CueValues>,
    ) -> (f64, Option<f64>) {
        let start = imported
            .filter(|v| v.time != v.original)
            .map_or(self.start.value, |v| v.offset);
        let duration = imported.and_then(|v| v.clip_duration);
        (
            anchor[0].unwrap_or(start) + f64::from(delta[0]) / RATE,
            anchor[1]
                .or(duration)
                .or_else(|| self.duration.as_ref().map(|d| d.value))
                .map(|n| n + f64::from(delta[1]) / RATE),
        )
    }

    pub fn render(&self, delta: [i32; 2]) -> Result<(String, CutscenePlan)> {
        self.render_from(delta, [None; 2], None)
    }

    // Insert next to the exact, already-verified "at" number. Never search
    // for the clip or key name in comments, Markdown, or neighboring tables.
    fn first_duration(&self, seconds: &str) -> Result<(Range<usize>, String)> {
        let end = self.start.range.end;
        let tail = self.base[end..].trim_start_matches([' ', '\t']);
        if tail.starts_with([',', '}']) {
            return Ok((end..end, format!(", duration = {seconds}")));
        }
        let begin = self.base[..self.start.range.start]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        let line = &self.base[begin..self.start.range.start];
        let prefix = line.trim_start_matches([' ', '\t']);
        let field = prefix.trim_end().strip_suffix('=').map(str::trim_end);
        ensure!(
            matches!(field, Some("at" | "\"at\"" | "'at'")),
            "Add an explicit duration in the script before importing this clip."
        );
        let space = &line[..line.len() - prefix.len()];
        let newline = if self.base[..begin].ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        Ok((
            begin..begin,
            format!("{space}duration = {seconds}{newline}"),
        ))
    }

    pub fn render_from(
        &self,
        delta: [i32; 2],
        anchor: [Option<f64>; 2],
        imported: Option<&cutscene::CueValues>,
    ) -> Result<(String, CutscenePlan)> {
        let (at, length) = self.times_from(delta, anchor, imported);
        ensure!(
            at >= -1e-10 && at <= self.shot_length + 1e-10,
            "Cue must stay inside this shot."
        );
        let number = |seconds: f64| {
            // Recalculate from the original offset, never a rounded preview.
            format!("{seconds:.9}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_owned()
        };
        let mut edits = vec![];
        if anchor[0].is_some() || delta[0] != 0 || imported.is_some_and(|v| v.original != v.time) {
            edits.push((
                self.start.range.clone(),
                if anchor[0].is_some() && delta[0] == 0 {
                    at.clamp(0., self.shot_length).to_string()
                } else {
                    number(at.clamp(0., self.shot_length))
                },
            ));
        }
        if anchor[1].is_some()
            || delta[1] != 0
            || imported.is_some_and(|v| v.clip_duration.is_some())
        {
            let seconds = length.context("Clip length comes from the asset.")?;
            ensure!(seconds > 1e-9, "Duration must stay positive.");
            if imported.is_some_and(|v| v.clip_duration.is_some()) {
                ensure!(
                    seconds >= 0.05 && seconds + at <= self.shot_length + 1e-9,
                    "Keep the imported trim at least 50 ms long and inside the shot."
                );
            }
            if let Some(d) = &self.duration {
                ensure!(
                    seconds + at <= self.shot_length.max(d.value + self.start.value) + 1e-9,
                    "Trim would run past the shot."
                );
                edits.push((d.range.clone(), number(seconds)));
            } else {
                let original = imported.and_then(|v| v.source_duration).context(STALE)?;
                ensure!(
                    matches!(self.key.kind, Kind::Motion(_, _))
                        && original.is_finite()
                        && seconds <= original,
                    "Keep the trim within the original animation length."
                );
                edits.push(self.first_duration(&number(seconds))?);
            }
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let mut text = self.base.to_string();
        for (range, value) in edits {
            text.replace_range(range, &value);
        }
        let plan = cutscene::plan(&cutscene::parse(&text)?, &self.name)?;
        if anchor != [None; 2] && matches!(self.key.kind, Kind::Motion(..)) {
            let tracks = Tracks::from_plan(&plan);
            let event = tracks.events[self.key.select(&plan, &tracks)?];
            align::validate_motion(
                &plan,
                event.index,
                event.time,
                plan.animations[event.index].duration.context(STALE)?,
                at,
                self.shot_length,
            )?;
        }
        Ok((text, plan))
    }
}
