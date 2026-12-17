//! Visual diff review of a feature before it is merged into your project.
//!
//! * [`review_diff`] — per-file hunks (old/new line numbers) with intra-line word
//!   diffs, rename/binary/LFS detection and blob ids for both sides.
//! * [`file_kind`] — C#, UXML/USS, scenes, prefabs, materials, models, textures, audio…
//! * [`summarize_unity_yaml`] — semantic summary of Unity YAML (scenes, prefabs,
//!   materials, ScriptableObjects, `.meta` importer settings): objects added/removed and
//!   property changes such as `Player › Transform m_LocalPosition: {x: 0…} → {x: 2…}`.
//! * [`revert_paths`] — restore single files on the integration branch (a new commit).
//!
//! Reads go through git2; the revert writes through the git CLI so LFS and the
//! UnityYAMLMerge driver apply (same split as [`crate::gitops`]).

use crate::gitops::DiffSummary;
use crate::worktree::{self, git};
use anyhow::{bail, Context, Result};
use git2::{DiffLineType, DiffOptions, Oid, Repository};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// Lines of hunk text kept per file / per review (the rest is marked truncated).
const MAX_FILE_LINES: usize = 6_000;
const MAX_TOTAL_LINES: usize = 60_000;
/// Unity YAML larger than this (per side) is not summarised.
const MAX_YAML_BYTES: usize = 48 << 20;
/// Property changes kept per file.
const MAX_YAML_CHANGES: usize = 800;
/// Word diff is skipped when tokens(old) × tokens(new) exceeds this.
const MAX_WORD_CELLS: usize = 250_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    CSharp,
    Uxml,
    Uss,
    Scene,
    Prefab,
    Material,
    /// Other Unity YAML assets: ScriptableObjects, animations, controllers, settings…
    UnityAsset,
    Meta,
    Shader,
    Model,
    Texture,
    Audio,
    Json,
    Text,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            FileKind::CSharp => "C#",
            FileKind::Uxml => "UXML",
            FileKind::Uss => "USS",
            FileKind::Scene => "Scene",
            FileKind::Prefab => "Prefab",
            FileKind::Material => "Material",
            FileKind::UnityAsset => "Unity asset",
            FileKind::Meta => "Import settings",
            FileKind::Shader => "Shader",
            FileKind::Model => "Model",
            FileKind::Texture => "Texture",
            FileKind::Audio => "Audio",
            FileKind::Json => "JSON",
            FileKind::Text => "Text",
        }
    }

    /// Unity's serialized YAML (`%YAML 1.1` + `--- !u!<class> &<fileID>` documents).
    pub fn is_unity_yaml(self) -> bool {
        matches!(self, FileKind::Scene | FileKind::Prefab | FileKind::Material | FileKind::UnityAsset | FileKind::Meta)
    }

    /// Previewed as media (image/model/audio panel) rather than as text.
    pub fn is_media(self) -> bool {
        matches!(self, FileKind::Model | FileKind::Texture | FileKind::Audio)
    }

    /// Filter group used by the review file list.
    pub fn group(self) -> KindGroup {
        match self {
            FileKind::CSharp | FileKind::Shader | FileKind::Uxml | FileKind::Uss | FileKind::Json => KindGroup::Code,
            FileKind::Scene | FileKind::Prefab => KindGroup::Scenes,
            FileKind::Material | FileKind::UnityAsset | FileKind::Model | FileKind::Texture | FileKind::Audio => KindGroup::Assets,
            FileKind::Meta | FileKind::Text => KindGroup::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KindGroup {
    Code,
    Scenes,
    Assets,
    Other,
}

impl KindGroup {
    pub const ALL: [KindGroup; 4] = [KindGroup::Code, KindGroup::Scenes, KindGroup::Assets, KindGroup::Other];
    pub fn label(self) -> &'static str {
        match self {
            KindGroup::Code => "Code",
            KindGroup::Scenes => "Scenes & prefabs",
            KindGroup::Assets => "Assets",
            KindGroup::Other => "Other",
        }
    }
}

/// Classify a repo-relative path by extension.
pub fn file_kind(path: &str) -> FileKind {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "cs" => FileKind::CSharp,
        "uxml" => FileKind::Uxml,
        "uss" | "tss" => FileKind::Uss,
        "unity" => FileKind::Scene,
        "prefab" => FileKind::Prefab,
        "mat" => FileKind::Material,
        "asset" | "anim" | "controller" | "overridecontroller" | "mask" | "physicmaterial" | "physicsmaterial2d" | "lighting"
        | "rendertexture" | "spriteatlas" | "spriteatlasv2" | "terrainlayer" | "mixer" | "playable" | "signal" | "flare"
        | "giparams" | "cubemap" | "guiskin" | "fontsettings" | "brush" | "preset" | "scenetemplate" => FileKind::UnityAsset,
        "meta" => FileKind::Meta,
        "shader" | "hlsl" | "cginc" | "glsl" | "compute" | "shadergraph" | "shadersubgraph" => FileKind::Shader,
        "fbx" | "obj" | "gltf" | "glb" | "blend" | "dae" | "3ds" => FileKind::Model,
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "gif" | "bmp" | "tif" | "tiff" | "exr" | "hdr" | "webp" => FileKind::Texture,
        "wav" | "ogg" | "mp3" | "flac" | "aif" | "aiff" => FileKind::Audio,
        "json" | "asmdef" | "asmref" | "inputactions" => FileKind::Json,
        _ => FileKind::Text,
    }
}

// ------------------------------------------------------------------ diff model

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// A run of a line's text; `changed` marks the words that differ from the paired line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub text: String,
    /// Intra-line word diff against the paired removed/added line; empty when unpaired.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// Text after the `@@ … @@` range (git's function context, e.g. `public class Player`).
    pub header: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// First line number of the hunk on each side (git reports `start` as the line
    /// *before* an empty range).
    fn begin(&self) -> (u32, u32) {
        let o = if self.old_lines == 0 { self.old_start + 1 } else { self.old_start };
        let n = if self.new_lines == 0 { self.new_start + 1 } else { self.new_start };
        (o.max(1), n.max(1))
    }

    fn end(&self) -> (u32, u32) {
        let (o, n) = self.begin();
        (o + self.old_lines, n + self.new_lines)
    }

    /// Rows for a side-by-side view: indices into `lines` for (left/old, right/new).
    /// Context lines sit on both sides; a removed run is paired row-by-row with the
    /// added run that follows it.
    pub fn side_by_side(&self) -> Vec<(Option<usize>, Option<usize>)> {
        let mut rows = vec![];
        let mut i = 0;
        let n = self.lines.len();
        while i < n {
            match self.lines[i].kind {
                LineKind::Context => {
                    rows.push((Some(i), Some(i)));
                    i += 1;
                }
                _ => {
                    let mut rem = vec![];
                    while i < n && self.lines[i].kind == LineKind::Removed {
                        rem.push(i);
                        i += 1;
                    }
                    let mut add = vec![];
                    while i < n && self.lines[i].kind == LineKind::Added {
                        add.push(i);
                        i += 1;
                    }
                    for k in 0..rem.len().max(add.len()) {
                        rows.push((rem.get(k).copied(), add.get(k).copied()));
                    }
                }
            }
        }
        rows
    }
}

/// Unchanged lines hidden between hunks (1-based line numbers, `len` lines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gap {
    pub old_start: u32,
    pub new_start: u32,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReview {
    pub path: String,
    /// Previous path for renames.
    pub old_path: Option<String>,
    /// `added` | `modified` | `deleted` | `renamed` | `other`
    pub status: String,
    pub kind: FileKind,
    pub binary: bool,
    /// Stored with Git LFS (the hunks would only show pointer files, so none are kept).
    pub lfs: bool,
    pub insertions: usize,
    pub deletions: usize,
    pub hunks: Vec<Hunk>,
    /// Hunk text was cut at the per-file / per-review line budget.
    pub truncated: bool,
    /// Blob ids at the merge base / at the head (None when the file does not exist there).
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
    pub old_size: Option<u64>,
    pub new_size: Option<u64>,
    /// Line count of the newest text version (for the trailing unchanged gap).
    pub new_line_count: Option<u32>,
    /// Semantic summary for Unity YAML files.
    pub yaml: Option<YamlSummary>,
}

impl FileReview {
    /// Unchanged region before hunk `idx` (`idx == hunks.len()` → after the last hunk).
    pub fn gap_before(&self, idx: usize) -> Option<Gap> {
        let (old_from, new_from) = match idx {
            0 => (1, 1),
            i => self.hunks.get(i - 1)?.end(),
        };
        let new_to = match self.hunks.get(idx) {
            Some(h) => h.begin().1,
            None if idx == self.hunks.len() && idx > 0 => self.new_line_count? + 1,
            None => return None,
        };
        (new_to > new_from).then(|| Gap { old_start: old_from, new_start: new_from, len: new_to - new_from })
    }

    pub fn display_path(&self) -> String {
        match &self.old_path {
            Some(o) if o != &self.path => format!("{o} → {}", self.path),
            _ => self.path.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDiff {
    /// Merge base (the "before" side).
    pub base: String,
    pub head: String,
    pub files: Vec<FileReview>,
    pub insertions: usize,
    pub deletions: usize,
}

impl ReviewDiff {
    pub fn headline(&self) -> String {
        format!("{} file(s) changed, +{} −{}", self.files.len(), self.insertions, self.deletions)
    }

    pub fn summary(&self) -> DiffSummary {
        DiffSummary {
            base: self.base.clone(),
            head: self.head.clone(),
            files: self
                .files
                .iter()
                .map(|f| crate::gitops::FileDiff { path: f.path.clone(), status: f.status.clone(), insertions: f.insertions, deletions: f.deletions, binary: f.binary })
                .collect(),
            insertions: self.insertions,
            deletions: self.deletions,
        }
    }

    pub fn count(&self, g: KindGroup) -> usize {
        self.files.iter().filter(|f| f.kind.group() == g).count()
    }

    /// "Changes at a glance" section for PR descriptions: files by kind plus the
    /// semantic scene/prefab/material changes reviewers cannot read from a YAML diff.
    pub fn markdown_overview(&self, max_items: usize) -> String {
        if self.files.is_empty() {
            return String::new();
        }
        let mut s = format!("\n## Changes at a glance\n{}\n\n", self.headline());
        let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.files {
            *by_kind.entry(f.kind.label()).or_default() += 1;
        }
        s += &by_kind.iter().map(|(k, n)| format!("{k}: {n}")).collect::<Vec<_>>().join(" · ");
        s += "\n";
        let mut budget = max_items;
        for f in self.files.iter().filter(|f| f.yaml.as_ref().is_some_and(|y| !y.is_empty()) && f.kind != FileKind::Meta) {
            if budget == 0 {
                s += "\n…\n";
                break;
            }
            let y = f.yaml.as_ref().expect("filtered");
            s += &format!("\n**{}** ({})\n", f.path, f.kind.label());
            for a in y.added.iter().take(budget) {
                s += &format!("- ➕ {a}\n");
                budget = budget.saturating_sub(1);
            }
            for r in y.removed.iter().take(budget) {
                s += &format!("- ➖ {r}\n");
                budget = budget.saturating_sub(1);
            }
            for c in y.changed.iter().take(budget) {
                s += &format!("- ✎ {} `{}`: `{}` → `{}`\n", c.object, c.property, c.old.as_deref().unwrap_or("∅"), c.new.as_deref().unwrap_or("∅"));
                budget = budget.saturating_sub(1);
            }
        }
        let media: Vec<&FileReview> = self.files.iter().filter(|f| f.kind.is_media()).collect();
        if !media.is_empty() {
            s += "\n**Media**\n";
            for f in media.iter().take(max_items) {
                let size = |b: Option<u64>| b.map(|b| format!("{:.1} KB", b as f64 / 1024.0)).unwrap_or_else(|| "—".into());
                s += &format!("- {} {} ({} → {})\n", f.status, f.path, size(f.old_size), size(f.new_size));
            }
        }
        s
    }
}

fn path_of(f: &git2::DiffFile) -> Option<String> {
    f.path().map(|p| p.to_string_lossy().replace('\\', "/"))
}

fn oid_opt(f: &git2::DiffFile) -> Option<String> {
    (!f.id().is_zero()).then(|| f.id().to_string())
}

fn trim_eol(b: &[u8]) -> String {
    let mut s = String::from_utf8_lossy(b).into_owned();
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    s
}

mod media;
mod rotation;
pub use media::{revision_media, REVIEW_MEDIA_LIMIT};

const LFS_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/";

fn is_lfs_pointer(b: &[u8]) -> bool {
    b.len() < 1024 && b.starts_with(LFS_PREFIX)
}

/// Content of a blob; LFS pointers are resolved from the local LFS object store
/// (`<git common dir>/lfs/objects/aa/bb/<oid>`). `None` when an LFS object is not
/// downloaded.
pub fn blob_bytes(root: &Path, oid: &str) -> Result<Option<Vec<u8>>> {
    let repo = Repository::open(root).with_context(|| format!("opening git repo {}", root.display()))?;
    media::read_blob(&repo, Oid::from_str(oid)?, REVIEW_MEDIA_LIMIT, None)
}

/// Text of a blob split into lines (lossy UTF-8).
pub fn blob_lines(root: &Path, oid: &str) -> Result<Vec<String>> {
    let b = blob_bytes(root, oid)?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&b).lines().map(|l| l.trim_end_matches('\r').to_owned()).collect())
}

/// Full review of `head_rev` against its merge base with `base_rev` (same range as
/// [`crate::gitops::diff_summary`]). `guids` resolves script/asset references in the
/// Unity YAML summaries (see [`GuidIndex::build`]).
pub fn review_diff(root: &Path, base_rev: &str, head_rev: &str, guids: &GuidIndex) -> Result<ReviewDiff> {
    let repo = Repository::open(root).with_context(|| format!("opening git repo {}", root.display()))?;
    let base = repo.revparse_single(base_rev)?.peel_to_commit()?;
    let head = repo.revparse_single(head_rev)?.peel_to_commit()?;
    let mb = repo.merge_base(base.id(), head.id()).unwrap_or(base.id());
    let mb_tree = repo.find_commit(mb)?.tree()?;
    let mut opts = DiffOptions::new();
    opts.context_lines(3).indent_heuristic(true).ignore_submodules(true);
    let mut diff = repo.diff_tree_to_tree(Some(&mb_tree), Some(&head.tree()?), Some(&mut opts))?;
    diff.find_similar(None)?;
    let mut out = ReviewDiff { base: mb.to_string(), head: head.id().to_string(), ..Default::default() };
    let mut total_lines = 0usize;
    let blob = |id: &Option<String>| -> Option<git2::Blob<'_>> { repo.find_blob(Oid::from_str(id.as_deref()?).ok()?).ok() };
    for i in 0..diff.deltas().len() {
        let Some(delta) = diff.get_delta(i) else { continue };
        let new_path = path_of(&delta.new_file());
        let old_path = path_of(&delta.old_file());
        let path = new_path.clone().or_else(|| old_path.clone()).unwrap_or_default();
        let status = match delta.status() {
            git2::Delta::Added => "added",
            git2::Delta::Deleted => "deleted",
            git2::Delta::Modified => "modified",
            git2::Delta::Renamed => "renamed",
            _ => "other",
        };
        let (old_oid, new_oid) = (oid_opt(&delta.old_file()), oid_opt(&delta.new_file()));
        let old_blob = blob(&old_oid);
        let new_blob = blob(&new_oid);
        let lfs = old_blob.as_ref().is_some_and(|b| is_lfs_pointer(b.content())) || new_blob.as_ref().is_some_and(|b| is_lfs_pointer(b.content()));
        let kind = file_kind(&path);
        let mut f = FileReview {
            path: path.clone(),
            old_path: (status == "renamed").then(|| old_path.clone()).flatten(),
            status: status.to_owned(),
            kind,
            binary: delta.flags().is_binary() || lfs,
            lfs,
            insertions: 0,
            deletions: 0,
            hunks: vec![],
            truncated: false,
            old_size: old_blob.as_ref().map(|b| b.size() as u64),
            new_size: new_blob.as_ref().map(|b| b.size() as u64),
            new_line_count: None,
            yaml: None,
            old_oid,
            new_oid,
        };
        if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, i) {
            f.binary |= patch.delta().flags().is_binary();
            if let Ok((_, a, d)) = patch.line_stats() {
                f.insertions = a;
                f.deletions = d;
            }
            if !f.binary {
                let mut kept = 0usize;
                'hunks: for h in 0..patch.num_hunks() {
                    let Ok((hunk, n)) = patch.hunk(h) else { continue };
                    let header = String::from_utf8_lossy(hunk.header());
                    let header = header.rsplit_once("@@").map(|(_, t)| t.trim().to_owned()).unwrap_or_default();
                    let mut hk = Hunk { old_start: hunk.old_start(), old_lines: hunk.old_lines(), new_start: hunk.new_start(), new_lines: hunk.new_lines(), header, lines: vec![] };
                    for l in 0..n {
                        if kept >= MAX_FILE_LINES || total_lines >= MAX_TOTAL_LINES {
                            f.truncated = true;
                            if !hk.lines.is_empty() {
                                f.hunks.push(hk);
                            }
                            break 'hunks;
                        }
                        let Ok(line) = patch.line_in_hunk(h, l) else { continue };
                        let kind = match line.origin_value() {
                            DiffLineType::Context => LineKind::Context,
                            DiffLineType::Addition => LineKind::Added,
                            DiffLineType::Deletion => LineKind::Removed,
                            _ => continue, // "\ No newline at end of file" markers
                        };
                        hk.lines.push(DiffLine { kind, old_no: line.old_lineno(), new_no: line.new_lineno(), text: trim_eol(line.content()), spans: vec![] });
                        kept += 1;
                        total_lines += 1;
                    }
                    pair_word_diffs(&mut hk);
                    f.hunks.push(hk);
                }
            }
        }
        if !f.binary {
            if let Some(b) = &new_blob {
                let c = b.content();
                let mut n = c.iter().filter(|&&x| x == b'\n').count() as u32;
                if !c.is_empty() && !c.ends_with(b"\n") {
                    n += 1;
                }
                f.new_line_count = Some(n);
            }
        }
        if kind.is_unity_yaml() && !lfs {
            let text = |b: &Option<git2::Blob<'_>>| -> Option<String> {
                let b = b.as_ref()?;
                (b.size() <= MAX_YAML_BYTES).then(|| String::from_utf8_lossy(b.content()).into_owned())
            };
            let (o, n) = (text(&old_blob), text(&new_blob));
            let too_big = old_blob.as_ref().is_some_and(|b| b.size() > MAX_YAML_BYTES) || new_blob.as_ref().is_some_and(|b| b.size() > MAX_YAML_BYTES);
            if !too_big && (o.is_some() || n.is_some()) {
                f.yaml = Some(summarize_unity_yaml(o.as_deref().unwrap_or(""), n.as_deref().unwrap_or(""), guids));
            }
        }
        out.insertions += f.insertions;
        out.deletions += f.deletions;
        out.files.push(f);
    }
    Ok(out)
}

// ------------------------------------------------------------------ word diff

fn tokenize(s: &str) -> Vec<&str> {
    #[derive(PartialEq, Clone, Copy)]
    enum C {
        Word,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            C::Word
        } else if c.is_whitespace() {
            C::Space
        } else {
            C::Other
        }
    };
    let mut out = vec![];
    let mut start = 0;
    let mut prev: Option<C> = None;
    for (i, c) in s.char_indices() {
        let k = class(c);
        if let Some(p) = prev {
            if p != k || k == C::Other {
                out.push(&s[start..i]);
                start = i;
            }
        }
        prev = Some(k);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn push_span(v: &mut Vec<Span>, text: &str, changed: bool) {
    if text.is_empty() {
        return;
    }
    match v.last_mut() {
        Some(last) if last.changed == changed => last.text.push_str(text),
        _ => v.push(Span { text: text.to_owned(), changed }),
    }
}

/// Word-level diff of two lines: spans for the old and the new line, with the
/// differing words marked. Lines that share almost nothing are marked changed whole.
pub fn word_diff(old: &str, new: &str) -> (Vec<Span>, Vec<Span>) {
    let whole = || (vec![Span { text: old.to_owned(), changed: true }], vec![Span { text: new.to_owned(), changed: true }]);
    let a = tokenize(old);
    let b = tokenize(new);
    if a.is_empty() || b.is_empty() || a.len() * b.len() > MAX_WORD_CELLS {
        return whole();
    }
    let (n, m) = (a.len(), b.len());
    // LCS table, suffix form: t[i][j] = LCS(a[i..], b[j..]).
    let w = m + 1;
    let mut t = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i * w + j] = if a[i] == b[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
        }
    }
    let (mut sa, mut sb) = (vec![], vec![]);
    let (mut i, mut j) = (0, 0);
    let mut common = 0usize;
    while i < n && j < m {
        if a[i] == b[j] {
            push_span(&mut sa, a[i], false);
            push_span(&mut sb, b[j], false);
            if !a[i].trim().is_empty() {
                common += a[i].len();
            }
            i += 1;
            j += 1;
        } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
            push_span(&mut sa, a[i], true);
            i += 1;
        } else {
            push_span(&mut sb, b[j], true);
            j += 1;
        }
    }
    for x in &a[i..] {
        push_span(&mut sa, x, true);
    }
    for x in &b[j..] {
        push_span(&mut sb, x, true);
    }
    let visible = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count().max(1);
    let shortest = visible(old).min(visible(new));
    if common * 4 < shortest {
        return whole();
    }
    (sa, sb)
}

/// Pair each run of removed lines with the run of added lines right after it and
/// fill their word-diff spans.
pub fn pair_word_diffs(h: &mut Hunk) {
    let n = h.lines.len();
    let mut i = 0;
    while i < n {
        if h.lines[i].kind != LineKind::Removed {
            i += 1;
            continue;
        }
        let r0 = i;
        while i < n && h.lines[i].kind == LineKind::Removed {
            i += 1;
        }
        let a0 = i;
        while i < n && h.lines[i].kind == LineKind::Added {
            i += 1;
        }
        for k in 0..(a0 - r0).min(i - a0) {
            let (so, sn) = word_diff(&h.lines[r0 + k].text, &h.lines[a0 + k].text);
            h.lines[r0 + k].spans = so;
            h.lines[a0 + k].spans = sn;
        }
    }
}

// ------------------------------------------------------------------ syntax

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tok {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Attribute,
}

const CS_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "base", "break", "case", "catch", "checked", "class", "const", "continue", "default",
    "delegate", "do", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "for", "foreach", "get", "goto",
    "if", "implicit", "in", "init", "interface", "internal", "is", "lock", "namespace", "new", "null", "operator", "out",
    "override", "params", "partial", "private", "protected", "public", "readonly", "record", "ref", "return", "sealed", "set",
    "sizeof", "stackalloc", "static", "struct", "switch", "this", "throw", "true", "try", "typeof", "unchecked", "unsafe",
    "using", "value", "var", "virtual", "void", "volatile", "when", "where", "while", "yield",
];
const CS_TYPES: &[&str] = &[
    "bool", "byte", "char", "decimal", "double", "float", "int", "long", "object", "sbyte", "short", "string", "uint", "ulong",
    "ushort", "Vector2", "Vector3", "Vector4", "Quaternion", "Transform", "GameObject", "MonoBehaviour", "ScriptableObject",
    "Rigidbody", "Rigidbody2D", "Collider", "Collider2D", "Color", "Mathf", "Time", "Debug", "Component", "IEnumerator", "Action",
    "Func", "List", "Dictionary", "Task", "UniTask",
];

/// Byte ranges of syntax classes in one line (C#/shader-ish lexing; line comments,
/// strings, numbers, keywords, well-known Unity types, `[Attributes]`). Stateless per
/// line, so block comments only colour lines that start inside `/*`.
pub fn syntax_tokens(kind: FileKind, line: &str) -> Vec<(std::ops::Range<usize>, Tok)> {
    let mut out = vec![];
    if !matches!(kind, FileKind::CSharp | FileKind::Shader | FileKind::Uss | FileKind::Json) {
        return out;
    }
    let b = line.as_bytes();
    let trimmed = line.trim_start();
    if trimmed.starts_with("/*") || trimmed.starts_with('*') && kind != FileKind::Json {
        out.push((0..line.len(), Tok::Comment));
        return out;
    }
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            out.push((i..b.len(), Tok::Comment));
            break;
        }
        if c == b'"' || c == b'\'' {
            let start = if i > 0 && (b[i - 1] == b'$' || b[i - 1] == b'@') { i - 1 } else { i };
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                if b[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(b.len());
            out.push((start..end, Tok::String));
            i = end;
            continue;
        }
        if c.is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') {
                j += 1;
            }
            out.push((i..j, Tok::Number));
            i = j;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let w = &line[i..j];
            if kind == FileKind::CSharp || kind == FileKind::Shader {
                if CS_KEYWORDS.contains(&w) {
                    out.push((i..j, Tok::Keyword));
                } else if CS_TYPES.contains(&w) {
                    out.push((i..j, Tok::Type));
                }
            }
            i = j;
            continue;
        }
        if c == b'[' && kind == FileKind::CSharp && trimmed.starts_with('[') {
            if let Some(end) = line[i..].find(']') {
                let end = i + end + 1;
                out.push((i..end, Tok::Attribute));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

// ------------------------------------------------------------------ Unity YAML

/// Minimal YAML tree for Unity's serializer output (block maps, block lists,
/// single-line flow values kept verbatim).
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Scalar(String),
    Map(Vec<(String, Node)>),
    List(Vec<Node>),
}

struct Ln {
    indent: usize,
    text: String,
}

fn is_dash(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

/// `key: value` / `key:` (keys are identifiers; flow values like `{fileID: 1}` are not keys).
fn split_key(t: &str) -> Option<(&str, &str)> {
    let colon = t.find(':')?;
    let key = &t[..colon];
    let first = key.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
        return None;
    }
    let rest = &t[colon + 1..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    Some((key, rest.trim()))
}

fn parse_block(lines: &mut [Ln], pos: &mut usize, indent: usize) -> Node {
    if *pos < lines.len() && lines[*pos].indent == indent && is_dash(&lines[*pos].text) {
        let mut items = vec![];
        while *pos < lines.len() && lines[*pos].indent == indent && is_dash(&lines[*pos].text) {
            let rest = lines[*pos].text.get(2..).unwrap_or("").trim().to_owned();
            if rest.is_empty() {
                *pos += 1;
                if *pos < lines.len() && lines[*pos].indent > indent {
                    let ind = lines[*pos].indent;
                    items.push(parse_block(lines, pos, ind));
                } else {
                    items.push(Node::Scalar(String::new()));
                }
            } else if split_key(&rest).is_some() {
                // `- key: v` starts a map whose next entries are indented by two.
                lines[*pos] = Ln { indent: indent + 2, text: rest };
                items.push(parse_block(lines, pos, indent + 2));
            } else {
                *pos += 1;
                items.push(Node::Scalar(continue_scalar(lines, pos, indent, rest)));
            }
        }
        return Node::List(items);
    }
    let mut entries = vec![];
    while *pos < lines.len() && lines[*pos].indent == indent && !is_dash(&lines[*pos].text) {
        let text = std::mem::take(&mut lines[*pos].text);
        *pos += 1;
        let Some((k, v)) = split_key(&text) else {
            // stray scalar line: keep it under an anonymous key
            entries.push((String::new(), Node::Scalar(text.trim().to_owned())));
            continue;
        };
        let k = k.to_owned();
        if !v.is_empty() {
            let v = v.to_owned();
            entries.push((k, Node::Scalar(continue_scalar(lines, pos, indent, v))));
        } else if *pos < lines.len() && (lines[*pos].indent > indent || (lines[*pos].indent == indent && is_dash(&lines[*pos].text))) {
            let ind = lines[*pos].indent;
            entries.push((k, parse_block(lines, pos, ind)));
        } else {
            entries.push((k, Node::Scalar(String::new())));
        }
    }
    // Lines indented deeper than expected without an owner (malformed): skip them.
    while *pos < lines.len() && lines[*pos].indent > indent && entries.is_empty() {
        *pos += 1;
    }
    Node::Map(entries)
}

/// Multi-line plain/quoted scalars continue on deeper-indented lines that are not keys.
fn continue_scalar(lines: &[Ln], pos: &mut usize, indent: usize, mut v: String) -> String {
    while *pos < lines.len() && lines[*pos].indent > indent && !is_dash(&lines[*pos].text) && (split_key(&lines[*pos].text).is_none() || v.starts_with('"') || v.starts_with('\'')) {
        v.push(' ');
        v.push_str(lines[*pos].text.trim());
        *pos += 1;
    }
    v
}

fn parse_yaml_body(body: &[&str]) -> Node {
    let mut lines: Vec<Ln> = body
        .iter()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .map(|l| {
            let l = l.trim_end_matches('\r');
            let indent = l.len() - l.trim_start_matches(' ').len();
            Ln { indent, text: l.trim().to_owned() }
        })
        .collect();
    let mut pos = 0;
    let mut entries = vec![];
    while pos < lines.len() {
        let ind = lines[pos].indent;
        let before = pos;
        match parse_block(&mut lines, &mut pos, ind) {
            Node::Map(e) => entries.extend(e),
            other => entries.push((String::new(), other)),
        }
        if pos == before {
            pos += 1;
        }
    }
    Node::Map(entries)
}

fn join(prefix: &str, k: &str) -> String {
    if prefix.is_empty() {
        k.to_owned()
    } else if k.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}.{k}")
    }
}

fn single_entry(n: &Node) -> Option<(&str, &Node)> {
    match n {
        Node::Map(e) if e.len() == 1 => Some((e[0].0.as_str(), &e[0].1)),
        _ => None,
    }
}

fn map_get<'a>(n: &'a Node, key: &str) -> Option<&'a Node> {
    match n {
        Node::Map(e) => e.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn scalar(n: &Node) -> Option<&str> {
    match n {
        Node::Scalar(s) => Some(s),
        _ => None,
    }
}

/// Flatten to `path → value` with list items keyed by identity where possible so an
/// insertion does not show up as every later item changing:
/// scalar lists and single-key lists with repeated keys (`m_Component`) collapse to one
/// `[a, b]` value; single-key maps with unique keys (material `m_Colors`) use the key;
/// prefab `m_Modifications` use `target:propertyPath`; everything else uses `[i]`.
fn flatten(n: &Node, prefix: &str, out: &mut BTreeMap<String, String>) {
    match n {
        Node::Scalar(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        Node::Map(e) => {
            for (k, v) in e {
                flatten(v, &join(prefix, k), out);
            }
        }
        Node::List(items) => {
            if items.is_empty() {
                out.insert(prefix.to_owned(), "[]".into());
                return;
            }
            if items.iter().all(|i| matches!(i, Node::Scalar(_))) {
                out.insert(prefix.to_owned(), format!("[{}]", items.iter().filter_map(scalar).collect::<Vec<_>>().join(", ")));
                return;
            }
            let singles: Option<Vec<(&str, &Node)>> = items.iter().map(single_entry).collect();
            if let Some(s) = &singles {
                let keys: BTreeSet<&str> = s.iter().map(|(k, _)| *k).collect();
                if keys.len() == s.len() {
                    for (k, v) in s {
                        flatten(v, &join(prefix, k), out);
                    }
                    return;
                }
                if s.iter().all(|(_, v)| matches!(v, Node::Scalar(_))) {
                    out.insert(prefix.to_owned(), format!("[{}]", s.iter().filter_map(|(_, v)| scalar(v)).collect::<Vec<_>>().join(", ")));
                    return;
                }
            }
            let mut seen: HashMap<String, usize> = HashMap::new();
            for (i, item) in items.iter().enumerate() {
                let id = match (map_get(item, "propertyPath").and_then(scalar), map_get(item, "target").and_then(scalar)) {
                    // A rotation may span several overrides. A short GUID could combine
                    // axes from unrelated child transforms into a plausible orientation.
                    (Some(p), Some(t)) if p.starts_with("m_LocalRotation.") => {
                        let id = field(t, "fileID").unwrap_or_default();
                        let guid = field(t, "guid").map(|g| format!("@{g}")).unwrap_or_default();
                        Some(format!("{id}{guid}:{p}"))
                    }
                    (Some(p), Some(t)) => Some(format!("{}:{p}", short_ref(t))),
                    (Some(p), None) => Some(p.to_owned()),
                    _ => None,
                };
                match id {
                    Some(id) => {
                        let c = seen.entry(id.clone()).or_default();
                        let key = if *c == 0 { format!("{prefix}[{id}]") } else { format!("{prefix}[{id}#{c}]") };
                        *c += 1;
                        if let Node::Map(e) = item {
                            for (k, v) in e.iter().filter(|(k, _)| k != "propertyPath" && k != "target") {
                                flatten(v, &join(&key, k), out);
                            }
                        }
                    }
                    None => flatten(item, &format!("{prefix}[{i}]"), out),
                }
            }
        }
    }
}

/// `{fileID: 123, guid: abc, type: 3}` → `123@abc` (identity part of a reference).
fn short_ref(t: &str) -> String {
    let f = field(t, "fileID").unwrap_or_default();
    match field(t, "guid") {
        Some(g) => format!("{f}@{}", g.chars().take(8).collect::<String>()),
        None => f,
    }
}

/// Value of `name:` inside a flow map string.
fn field(t: &str, name: &str) -> Option<String> {
    let t = t.trim().trim_start_matches('{').trim_end_matches('}');
    t.split(',').find_map(|p| p.trim().strip_prefix(name)?.trim_start().strip_prefix(':').map(|v| v.trim().to_owned()))
}

/// One Unity object (`--- !u!<classId> &<fileID>` document).
#[derive(Debug, Clone, PartialEq)]
pub struct UnityObject {
    pub class_id: i64,
    pub file_id: String,
    pub class: String,
    pub stripped: bool,
    pub props: BTreeMap<String, String>,
}

impl UnityObject {
    fn get(&self, k: &str) -> Option<&str> {
        self.props.get(k).map(String::as_str)
    }
}

/// Parse a Unity YAML file. Files without `--- !u!` headers (`.meta`) become one
/// object with class = the first top-level key (e.g. `TextureImporter`).
pub fn parse_unity_yaml(text: &str) -> Vec<UnityObject> {
    let mut docs: Vec<(Option<&str>, Vec<&str>)> = vec![];
    for line in text.lines() {
        if line.starts_with("--- ") || line == "---" {
            docs.push((Some(line), vec![]));
        } else if line.starts_with('%') && docs.is_empty() {
            continue;
        } else {
            if docs.is_empty() {
                docs.push((None, vec![]));
            }
            docs.last_mut().expect("pushed").1.push(line);
        }
    }
    let mut out = vec![];
    for (i, (header, body)) in docs.into_iter().enumerate() {
        let (mut class_id, mut file_id, mut stripped) = (0i64, format!("doc{i}"), false);
        if let Some(h) = header {
            for part in h.split_whitespace() {
                if let Some(c) = part.strip_prefix("!u!") {
                    class_id = c.parse().unwrap_or(0);
                } else if let Some(f) = part.strip_prefix('&') {
                    file_id = f.to_owned();
                } else if part == "stripped" {
                    stripped = true;
                }
            }
        }
        let root = parse_yaml_body(&body);
        let Node::Map(entries) = &root else { continue };
        if entries.is_empty() {
            continue;
        }
        let mut props = BTreeMap::new();
        let class = if header.is_none() {
            // .meta: keep top-level keys (fileFormatVersion, guid, TextureImporter…) flat.
            flatten(&root, "", &mut props);
            entries.iter().map(|(k, _)| k.as_str()).find(|k| k.ends_with("Importer")).unwrap_or("meta").to_owned()
        } else {
            let (class, body) = &entries[0];
            flatten(body, "", &mut props);
            class.clone()
        };
        props.retain(|k, _| !(k == "serializedVersion" || k.ends_with(".serializedVersion")));
        out.push(UnityObject { class_id, file_id, class, stripped, props });
    }
    out
}

/// `guid → asset path` from the project's `.meta` files (script names for
/// MonoBehaviours, readable material/prefab references).
#[derive(Debug, Default)]
pub struct GuidIndex {
    /// Project to scan on first lookup ([`GuidIndex::lazy`]).
    root: Option<std::path::PathBuf>,
    map: std::sync::OnceLock<HashMap<String, String>>,
}

impl GuidIndex {
    /// Scan now.
    pub fn build(root: &Path) -> Self {
        let map = std::sync::OnceLock::new();
        let _ = map.set(Self::scan(root));
        Self { root: None, map }
    }

    /// Scan on the first lookup (reviews without Unity YAML never walk the project).
    pub fn lazy(root: &Path) -> Self {
        Self { root: Some(root.to_path_buf()), map: std::sync::OnceLock::new() }
    }

    fn map(&self) -> &HashMap<String, String> {
        self.map.get_or_init(|| self.root.as_deref().map(Self::scan).unwrap_or_default())
    }

    fn scan(root: &Path) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for dir in ["Assets", "Packages"] {
            let base = root.join(dir);
            if !base.is_dir() {
                continue;
            }
            for e in walkdir::WalkDir::new(&base).into_iter().filter_entry(|e| e.file_name() != "node_modules").flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("meta") || !e.file_type().is_file() {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(p) else { continue };
                if let Some(g) = text.lines().take(4).find_map(|l| l.strip_prefix("guid:")) {
                    let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
                    map.insert(g.trim().to_owned(), rel.trim_end_matches(".meta").to_owned());
                }
            }
        }
        map
    }

    pub fn insert(&mut self, guid: &str, path: &str) {
        self.map();
        self.map.get_mut().expect("initialised above").insert(guid.to_owned(), path.to_owned());
    }

    pub fn path(&self, guid: &str) -> Option<&str> {
        self.map().get(guid).map(String::as_str)
    }

    /// File stem of the asset (`PlayerController` for a script).
    pub fn name(&self, guid: &str) -> Option<&str> {
        let p = self.path(guid)?;
        let file = p.rsplit('/').next().unwrap_or(p);
        Some(file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file))
    }

    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.map().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlChange {
    /// `Player › Transform`, `"Red" (Material)`, `TextureImporter`…
    pub object: String,
    pub property: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlSummary {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<YamlChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rotations: Vec<YamlChange>,
    /// Original numeric values for interactive comparisons in rotations order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rotation_pairs: Vec<[[f64; 4]; 2]>,
    pub truncated: bool,
}

impl YamlSummary {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    pub fn headline(&self) -> String {
        let objs: BTreeSet<&str> = self.changed.iter().map(|c| c.object.as_str()).collect();
        format!("{} added · {} removed · {} change(s) on {} object(s)", self.added.len(), self.removed.len(), self.changed.len(), objs.len())
    }
}

struct Labeler<'a> {
    objects: HashMap<&'a str, &'a UnityObject>,
    guids: &'a GuidIndex,
    prefab_names: HashMap<String, usize>,
}

impl<'a> Labeler<'a> {
    fn new(objs: &'a [UnityObject], guids: &'a GuidIndex) -> Self {
        let mut labels = Self { objects: objs.iter().map(|o| (o.file_id.as_str(), o)).collect(), guids, prefab_names: HashMap::new() };
        for obj in objs.iter().filter(|o| o.class == "PrefabInstance") {
            if let Some(name) = labels.prefab_name(obj) {
                *labels.prefab_names.entry(name).or_default() += 1;
            }
        }
        labels
    }

    fn component_name(&self, o: &UnityObject) -> String {
        if o.class == "MonoBehaviour" {
            if let Some(g) = o.get("m_Script").and_then(|s| field(s, "guid")) {
                if let Some(n) = self.guids.name(&g) {
                    return n.to_owned();
                }
            }
        }
        o.class.clone()
    }

    fn go_name(&self, file_id: &str) -> Option<String> {
        let go = self.objects.get(file_id)?;
        if let Some(n) = go.get("m_Name").filter(|n| !n.is_empty()) {
            return Some(n.trim_matches('"').to_owned());
        }
        if go.stripped {
            return Some(format!("prefab object {file_id}"));
        }
        None
    }

    fn prefab_name(&self, o: &UnityObject) -> Option<String> {
        o.props.iter().find(|(k, _)| k.starts_with("m_Modification.m_Modifications[") && k.ends_with(":m_Name].value")).map(|(_, v)| v.trim_matches('"').to_owned()).or_else(|| {
            let src = o.get("m_SourcePrefab").and_then(|s| field(s, "guid"))?;
            self.guids.name(&src).map(str::to_owned)
        })
    }

    fn label(&self, o: &UnityObject) -> String {
        match o.class.as_str() {
            "GameObject" => format!("{} (GameObject)", self.go_name(&o.file_id).unwrap_or_else(|| format!("#{}", o.file_id))),
            "PrefabInstance" => {
                let name = self.prefab_name(o).unwrap_or_else(|| format!("#{}", o.file_id));
                if self.prefab_names.get(&name).copied().unwrap_or(0) > 1 {
                    format!("{name} (prefab instance #{})", o.file_id)
                } else {
                    format!("{name} (prefab instance)")
                }
            }
            _ => {
                let comp = self.component_name(o);
                match o.get("m_GameObject").and_then(|g| field(g, "fileID")).filter(|g| g != "0") {
                    Some(go) => format!("{} › {comp}", self.go_name(&go).unwrap_or_else(|| format!("#{go}"))),
                    None => match o.get("m_Name").filter(|n| !n.is_empty()) {
                        Some(n) => format!("\"{}\" ({comp})", n.trim_matches('"')),
                        None => comp,
                    },
                }
            }
        }
    }

    /// Append readable names to references: `{fileID: 4}` → `{fileID: 4} (Player › Transform)`,
    /// `{fileID: 2100000, guid: ab…, type: 2}` → `… (Assets/Mats/Red.mat)`.
    fn decorate(&self, v: &str) -> String {
        if !v.contains("fileID:") {
            return v.to_owned();
        }
        let mut out = v.to_owned();
        if let Some(g) = field(v, "guid") {
            if let Some(p) = self.guids.path(&g) {
                out += &format!(" ({p})");
            }
        } else if let Some(f) = field(v, "fileID").filter(|f| f != "0") {
            if let Some(o) = self.objects.get(f.as_str()) {
                out += &format!(" ({})", self.label(o));
            }
        }
        out
    }
}

/// Semantic diff of two versions of a Unity YAML file. Objects are matched by
/// fileID (stable across saves); components of an added/removed GameObject are folded
/// into its line.
pub fn summarize_unity_yaml(old: &str, new: &str, guids: &GuidIndex) -> YamlSummary {
    let a = parse_unity_yaml(old);
    let b = parse_unity_yaml(new);
    let la = Labeler::new(&a, guids);
    let lb = Labeler::new(&b, guids);
    let mut s = YamlSummary::default();
    let owner = |o: &UnityObject| o.get("m_GameObject").and_then(|g| field(g, "fileID")).filter(|g| g != "0");
    let side = |mine: &[UnityObject], other: &Labeler<'_>, lab: &Labeler<'_>| -> Vec<String> {
        let gone: BTreeSet<&str> = mine.iter().filter(|o| !other.objects.contains_key(o.file_id.as_str())).map(|o| o.file_id.as_str()).collect();
        let mut out = vec![];
        for o in mine.iter().filter(|o| gone.contains(o.file_id.as_str())) {
            match owner(o) {
                // shown with its GameObject
                Some(go) if gone.contains(go.as_str()) => continue,
                _ => {}
            }
            if o.class == "GameObject" {
                let comps: Vec<String> = mine.iter().filter(|c| owner(c).as_deref() == Some(o.file_id.as_str())).map(|c| lab.component_name(c)).collect();
                if comps.is_empty() {
                    out.push(lab.label(o));
                } else {
                    out.push(format!("{} with {}", lab.label(o), comps.join(", ")));
                }
            } else {
                out.push(lab.label(o));
            }
        }
        out
    };
    s.added = side(&b, &la, &lb);
    s.removed = side(&a, &lb, &la);
    'objects: for nb in &b {
        let Some(na) = la.objects.get(nb.file_id.as_str()) else { continue };
        let object = lb.label(nb);
        rotation::describe(na, nb, &object, &mut s);
        let keys: BTreeSet<&String> = na.props.keys().chain(nb.props.keys()).collect();
        for k in keys {
            let (ov, nv) = (na.props.get(k), nb.props.get(k));
            if ov == nv || (nb.class == "GameObject" && k.starts_with("m_Component")) {
                continue;
            }
            if s.changed.len() >= MAX_YAML_CHANGES {
                s.truncated = true;
                break 'objects;
            }
            s.changed.push(YamlChange { object: object.clone(), property: k.clone(), old: ov.map(|v| la.decorate(v)), new: nv.map(|v| lb.decorate(v)) });
        }
    }
    s
}

// ------------------------------------------------------------------ revert

/// Restore `paths` (as listed in the review) on the branch checked out in `worktree`
/// to their content at `base`, as one commit. Added files are removed, renamed files go
/// back to their old name. The worktree must be clean. Returns the new commit.
pub fn revert_paths(worktree: &Path, base: &str, files: &[&FileReview], message: &str) -> Result<String> {
    if files.is_empty() {
        bail!("nothing to revert");
    }
    let dirty = git(worktree, &["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.trim().is_empty() {
        bail!("the integration worktree has uncommitted changes ({}) — commit or discard them first", dirty.lines().next().unwrap_or("").trim());
    }
    // A deleted or renamed path could now be occupied by untracked local
    // work. Preflight every partner before touching the first file.
    for f in files {
        let restore = match f.status.as_str() {
            "deleted" => Some(f.path.as_str()),
            "renamed" => f.old_path.as_deref(),
            _ => None,
        };
        if let Some(path) = restore {
            match worktree.join(path).symlink_metadata() {
                Ok(_) => bail!("A local file already exists at {path}. Move it before reverting."),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    let mut touched = vec![];
    for f in files {
        match f.status.as_str() {
            "added" => {
                git(worktree, &["--literal-pathspecs", "rm", "-q", "--", &f.path])?;
            }
            "renamed" => {
                git(worktree, &["--literal-pathspecs", "rm", "-q", "--", &f.path])?;
                if let Some(o) = &f.old_path {
                    git(worktree, &["--literal-pathspecs", "checkout", base, "--", o])?;
                }
            }
            _ => {
                git(worktree, &["--literal-pathspecs", "checkout", base, "--", &f.path])?;
            }
        }
        touched.push(f.path.clone());
    }
    let staged = git(worktree, &["diff", "--cached", "--name-only"])?;
    if staged.trim().is_empty() {
        bail!("{} already match the base — nothing to revert", touched.join(", "));
    }
    git(worktree, &["-c", "user.name=MAGS", "-c", "user.email=studio@localhost", "commit", "-q", "-m", message])?;
    Ok(git(worktree, &["rev-parse", "HEAD"])?.trim().to_owned())
}

/// The files to revert together with `path`: Unity needs an asset and its `.meta`
/// to move as a pair.
pub fn revert_set<'a>(review: &'a ReviewDiff, path: &str) -> Vec<&'a FileReview> {
    let partner = match path.strip_suffix(".meta") {
        Some(asset) => asset.to_owned(),
        None => format!("{path}.meta"),
    };
    review.files.iter().filter(|f| f.path == path || f.path == partner).collect()
}

impl crate::engine::Studio {
    /// Review of an idea's integration branch against your current HEAD.
    pub fn review_diff(&self, idea: &str) -> Result<ReviewDiff> {
        let guids = GuidIndex::lazy(&self.paths.root);
        let head = self.pending_revert_head(idea)?.unwrap_or_else(|| worktree::integration_branch(idea));
        review_diff(&self.paths.root, "HEAD", &head, &guids)
    }

    /// Integration worktree folder of an idea (for "Open in editor").
    pub fn review_file_path(&self, idea: &str, path: &str) -> Result<std::path::PathBuf> {
        let wt = self.worktrees.ensure_integration(idea)?;
        Ok(wt.path.join(path))
    }

    /// Revert one file (and its `.meta` partner) on a private candidate so
    /// "Merge into my project" leaves it out. Returns the new commit and diff summary.
    pub fn review_revert_file(&self, idea: &str, path: &str) -> Result<(String, DiffSummary)> {
        let target = self.checked_merge_target(idea)?;
        self.review_revert_checked_file(idea, path, &target)
    }

    /// Confirm exactly the file and asset metadata from the reviewed revision.
    pub fn review_revert_checked_file(
        &self,
        idea: &str,
        path: &str,
        shown: &crate::engine::CheckedMerge,
    ) -> Result<(String, DiffSummary)> {
        if &self.checked_merge_target(idea)? != shown {
            bail!("This review changed. Refresh before reverting a file.");
        }
        let review = self.review_diff(idea)?;
        if review.head != shown.head || review.base != shown.base {
            bail!("The integration no longer matches the displayed project. Recheck before reverting.");
        }
        let set = revert_set(&review, path);
        if set.is_empty() {
            bail!("{path} is not part of {idea}'s changes");
        }
        self.stage_review_revert(idea, shown, &set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    fn spans(v: &[Span]) -> Vec<(&str, bool)> {
        v.iter().map(|s| (s.text.as_str(), s.changed)).collect()
    }

    #[test]
    fn classifies_files() {
        assert_eq!(file_kind("Assets/Scripts/Player.cs"), FileKind::CSharp);
        assert_eq!(file_kind("Assets/Scenes/Main.unity"), FileKind::Scene);
        assert_eq!(file_kind("Assets/P/Enemy.prefab"), FileKind::Prefab);
        assert_eq!(file_kind("Assets/M/Red.mat"), FileKind::Material);
        assert_eq!(file_kind("Assets/Data/Wave.asset"), FileKind::UnityAsset);
        assert_eq!(file_kind("Assets/Art/hero.PNG"), FileKind::Texture);
        assert_eq!(file_kind("Assets/Art/hero.png.meta"), FileKind::Meta);
        assert_eq!(file_kind("Assets/Models/Ship.fbx"), FileKind::Model);
        assert_eq!(file_kind("Assets/Audio/jump.wav"), FileKind::Audio);
        assert_eq!(file_kind("Assets/UI/Hud.uxml"), FileKind::Uxml);
        assert_eq!(file_kind("Assets/UI/Hud.uss"), FileKind::Uss);
        assert_eq!(file_kind("Assets/Game.asmdef"), FileKind::Json);
        assert_eq!(file_kind("README"), FileKind::Text);
        assert!(FileKind::Prefab.is_unity_yaml() && !FileKind::CSharp.is_unity_yaml());
        assert_eq!(FileKind::Texture.group(), KindGroup::Assets);
    }

    #[test]
    fn word_diff_marks_changed_words_only() {
        let (a, b) = word_diff("    public float jumpHeight = 5f;", "    public float jumpHeight = 7f;");
        assert_eq!(spans(&a), vec![("    public float jumpHeight = ", false), ("5f", true), (";", false)]);
        assert_eq!(spans(&b), vec![("    public float jumpHeight = ", false), ("7f", true), (";", false)]);
        let (a, b) = word_diff("speed = 1;", "speed = clamp(1, 0, max);");
        assert_eq!(a.iter().map(|s| s.text.as_str()).collect::<String>(), "speed = 1;");
        assert_eq!(b.iter().map(|s| s.text.as_str()).collect::<String>(), "speed = clamp(1, 0, max);");
        assert!(b.iter().any(|s| s.changed && s.text.contains("clamp")));
        // unrelated lines → whole line changed
        let (a, b) = word_diff("using UnityEngine;", "return totallyDifferent();");
        assert_eq!(a.len(), 1);
        assert!(a[0].changed && b[0].changed);
    }

    #[test]
    fn side_by_side_pairs_runs() {
        let l = |kind, t: &str| DiffLine { kind, old_no: None, new_no: None, text: t.into(), spans: vec![] };
        let mut h = Hunk {
            old_start: 1,
            old_lines: 4,
            new_start: 1,
            new_lines: 4,
            header: String::new(),
            lines: vec![
                l(LineKind::Context, "a"),
                l(LineKind::Removed, "b"),
                l(LineKind::Removed, "c"),
                l(LineKind::Added, "B"),
                l(LineKind::Context, "d"),
                l(LineKind::Added, "e"),
            ],
        };
        assert_eq!(h.side_by_side(), vec![(Some(0), Some(0)), (Some(1), Some(3)), (Some(2), None), (Some(4), Some(4)), (None, Some(5))]);
        pair_word_diffs(&mut h);
        assert!(!h.lines[1].spans.is_empty() && !h.lines[3].spans.is_empty());
        assert!(h.lines[2].spans.is_empty() && h.lines[5].spans.is_empty());
    }

    #[test]
    fn hunks_gaps_and_blobs_from_git() {
        let repo = init_repo();
        let root = repo.path();
        let body: String = (1..=40).map(|i| format!("line {i}\n")).collect();
        std::fs::write(root.join("Assets/_Project/Scripts/Long.cs"), &body).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/Gone.cs"), "class Gone {}\n").unwrap();
        commit_all(root, "base").unwrap();
        git(root, &["checkout", "-q", "-b", "studio/idea-1/integration"]).unwrap();
        let edited = body.replace("line 5\n", "line five\n").replace("line 30\n", "line 30 changed\n");
        std::fs::write(root.join("Assets/_Project/Scripts/Long.cs"), &edited).unwrap();
        std::fs::remove_file(root.join("Assets/_Project/Scripts/Gone.cs")).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/New.cs"), "class New {}\n").unwrap();
        commit_all(root, "feature").unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();

        let r = review_diff(root, "HEAD", "studio/idea-1/integration", &GuidIndex::default()).unwrap();
        assert_eq!((r.insertions, r.deletions), (3, 3));
        assert_eq!(r.summary().files.len(), 3);
        let long = r.files.iter().find(|f| f.path.ends_with("Long.cs")).unwrap();
        assert_eq!((long.status.as_str(), long.kind), ("modified", FileKind::CSharp));
        assert_eq!(long.hunks.len(), 2);
        let h0 = &long.hunks[0];
        assert_eq!((h0.old_start, h0.new_start), (2, 2));
        let removed = h0.lines.iter().find(|l| l.kind == LineKind::Removed).unwrap();
        assert_eq!((removed.text.as_str(), removed.old_no, removed.new_no), ("line 5", Some(5), None));
        let added = h0.lines.iter().find(|l| l.kind == LineKind::Added).unwrap();
        assert_eq!(spans(&added.spans), vec![("line ", false), ("five", true)]);
        // unchanged regions: 1, 9..=26, 34..=40
        assert_eq!(long.new_line_count, Some(40));
        assert_eq!(long.gap_before(0), Some(Gap { old_start: 1, new_start: 1, len: 1 }));
        assert_eq!(long.gap_before(1), Some(Gap { old_start: 9, new_start: 9, len: 18 }));
        assert_eq!(long.gap_before(2), Some(Gap { old_start: 34, new_start: 34, len: 7 }));
        assert_eq!(long.gap_before(3), None);
        let lines = blob_lines(root, long.new_oid.as_ref().unwrap()).unwrap();
        assert_eq!(lines[29], "line 30 changed");
        let gone = r.files.iter().find(|f| f.path.ends_with("Gone.cs")).unwrap();
        assert_eq!((gone.status.as_str(), gone.new_oid.is_none(), gone.old_oid.is_some()), ("deleted", true, true));
        let md = r.markdown_overview(20);
        assert!(md.contains("Changes at a glance") && md.contains("C#: 3"), "{md}");

        // revert one file on the integration branch (in its worktree)
        let wt = crate::worktree::WorktreeManager::new(root).ensure_integration("idea-1").unwrap();
        let set = revert_set(&r, "Assets/_Project/Scripts/New.cs");
        assert_eq!(set.len(), 1);
        revert_paths(&wt.path, &r.base, &set, "Review: revert New.cs").unwrap();
        let set = revert_set(&r, "Assets/_Project/Scripts/Gone.cs");
        let occupied = wt.path.join("Assets/_Project/Scripts/Gone.cs");
        std::fs::write(&occupied, "local unsaved work").unwrap();
        assert!(revert_paths(&wt.path, &r.base, &set, "Review: revert Gone.cs").is_err());
        assert_eq!(std::fs::read_to_string(&occupied).unwrap(), "local unsaved work");
        std::fs::remove_file(occupied).unwrap();
        revert_paths(&wt.path, &r.base, &set, "Review: revert Gone.cs").unwrap();
        let after = review_diff(root, "HEAD", "studio/idea-1/integration", &GuidIndex::default()).unwrap();
        assert_eq!(after.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["Assets/_Project/Scripts/Long.cs"]);
        assert!(revert_paths(&wt.path, &r.base, &revert_set(&r, "Assets/_Project/Scripts/New.cs"), "again").is_err());
    }

    #[test]
    fn lfs_pointer_resolves_from_object_store() {
        let repo = init_repo();
        let root = repo.path();
        use sha2::{Digest, Sha256};
        let sha = Sha256::digest(b"PNG").iter().map(|b|format!("{b:02x}")).collect::<String>();
        let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{sha}\nsize 3\n");
        std::fs::write(root.join("Assets/hero.png"), &pointer).unwrap();
        commit_all(root, "lfs").unwrap();
        let r = Repository::open(root).unwrap();
        let oid = r.head().unwrap().peel_to_tree().unwrap().get_path(Path::new("Assets/hero.png")).unwrap().id().to_string();
        assert_eq!(blob_bytes(root, &oid).unwrap(), None);
        let store = root.join(".git/lfs/objects").join(&sha[..2]).join(&sha[2..4]);
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join(&sha), b"PNG").unwrap();
        assert_eq!(blob_bytes(root, &oid).unwrap().as_deref(), Some(&b"PNG"[..]));
    }

    const SCENE_OLD: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {fileID: 101}
  - component: {fileID: 102}
  m_Layer: 0
  m_Name: Player
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_GameObject: {fileID: 100}
  m_LocalPosition: {x: 0, y: 1, z: 0}
  m_Children: []
  m_Father: {fileID: 0}
--- !u!114 &102
MonoBehaviour:
  m_GameObject: {fileID: 100}
  m_Enabled: 1
  m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}
  jumpHeight: 5
  tags:
  - one
  - two
--- !u!1 &200
GameObject:
  m_Component:
  - component: {fileID: 201}
  m_Name: OldCrate
--- !u!4 &201
Transform:
  m_GameObject: {fileID: 200}
  m_LocalPosition: {x: 3, y: 0, z: 0}
--- !u!1001 &300
PrefabInstance:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Modification:
    m_TransformParent: {fileID: 0}
    m_Modifications:
    - target: {fileID: 400, guid: feedfacefeedfacefeedfacefeedface, type: 3}
      propertyPath: m_Name
      value: Door
      objectReference: {fileID: 0}
    - target: {fileID: 401, guid: feedfacefeedfacefeedfacefeedface, type: 3}
      propertyPath: m_LocalPosition.x
      value: 1
      objectReference: {fileID: 0}
  m_SourcePrefab: {fileID: 100100000, guid: feedfacefeedfacefeedfacefeedface, type: 3}
";

    fn scene_new() -> String {
        SCENE_OLD
            .replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 2, y: 1, z: 0}")
            .replace("jumpHeight: 5", "jumpHeight: 7")
            .replace("  - one\n  - two\n", "  - one\n  - two\n  - three\n")
            .replace(
                "    - target: {fileID: 401, guid: feedfacefeedfacefeedfacefeedface, type: 3}\n      propertyPath: m_LocalPosition.x\n      value: 1\n",
                "    - target: {fileID: 402, guid: feedfacefeedfacefeedfacefeedface, type: 3}\n      propertyPath: m_IsActive\n      value: 0\n      objectReference: {fileID: 0}\n    - target: {fileID: 401, guid: feedfacefeedfacefeedfacefeedface, type: 3}\n      propertyPath: m_LocalPosition.x\n      value: 4\n",
            )
            .replace(
                "--- !u!1 &200\nGameObject:\n  m_Component:\n  - component: {fileID: 201}\n  m_Name: OldCrate\n--- !u!4 &201\nTransform:\n  m_GameObject: {fileID: 200}\n  m_LocalPosition: {x: 3, y: 0, z: 0}\n",
                "--- !u!1 &500\nGameObject:\n  m_Component:\n  - component: {fileID: 501}\n  - component: {fileID: 502}\n  m_Name: Enemy\n--- !u!4 &501\nTransform:\n  m_GameObject: {fileID: 500}\n  m_LocalPosition: {x: 9, y: 0, z: 0}\n--- !u!212 &502\nSpriteRenderer:\n  m_GameObject: {fileID: 500}\n  m_Sprite: {fileID: 21300000, guid: 99999999999999999999999999999999, type: 3}\n",
            )
    }

    #[test]
    fn parses_unity_yaml_tree() {
        let objs = parse_unity_yaml(SCENE_OLD);
        assert_eq!(objs.len(), 6);
        let go = &objs[0];
        assert_eq!((go.class_id, go.file_id.as_str(), go.class.as_str()), (1, "100", "GameObject"));
        assert_eq!(go.get("m_Name"), Some("Player"));
        assert_eq!(go.get("m_Component"), Some("[{fileID: 101}, {fileID: 102}]"));
        assert!(!go.props.contains_key("serializedVersion"));
        let mb = &objs[2];
        assert_eq!(mb.get("tags"), Some("[one, two]"));
        let pi = &objs[5];
        assert_eq!(pi.get("m_Modification.m_Modifications[400@feedface:m_Name].value"), Some("Door"));
        assert_eq!(pi.get("m_Modification.m_Modifications[401@feedface:m_LocalPosition.x].value"), Some("1"));
        let meta = parse_unity_yaml("fileFormatVersion: 2\nguid: abc\nTextureImporter:\n  maxTextureSize: 2048\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n");
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].class, "TextureImporter");
        assert_eq!(meta[0].get("TextureImporter.maxTextureSize"), Some("2048"));
        assert_eq!(meta[0].get("TextureImporter.platformSettings[0].buildTarget"), Some("DefaultTexturePlatform"));
    }

    #[test]
    fn summarizes_scene_changes() {
        let mut guids = GuidIndex::default();
        guids.insert("0123456789abcdef0123456789abcdef", "Assets/Scripts/PlayerController.cs");
        guids.insert("feedfacefeedfacefeedfacefeedface", "Assets/Prefabs/Door.prefab");
        guids.insert("99999999999999999999999999999999", "Assets/Art/enemy.png");
        let s = summarize_unity_yaml(SCENE_OLD, &scene_new(), &guids);
        assert_eq!(s.added, vec!["Enemy (GameObject) with Transform, SpriteRenderer"]);
        assert_eq!(s.removed, vec!["OldCrate (GameObject) with Transform"]);
        let find = |obj: &str, prop: &str| s.changed.iter().find(|c| c.object == obj && c.property == prop).cloned();
        let pos = find("Player › Transform", "m_LocalPosition").expect("position change");
        assert_eq!((pos.old.as_deref(), pos.new.as_deref()), (Some("{x: 0, y: 1, z: 0}"), Some("{x: 2, y: 1, z: 0}")));
        let jump = find("Player › PlayerController", "jumpHeight").expect("script field change");
        assert_eq!((jump.old.as_deref(), jump.new.as_deref()), (Some("5"), Some("7")));
        assert!(find("Player › PlayerController", "tags").is_some());
        // prefab overrides are keyed by target+property, so inserting one does not shift the rest
        let door = "Door (prefab instance)";
        let x = find(door, "m_Modification.m_Modifications[401@feedface:m_LocalPosition.x].value").expect("override change");
        assert_eq!((x.old.as_deref(), x.new.as_deref()), (Some("1"), Some("4")));
        let active = find(door, "m_Modification.m_Modifications[402@feedface:m_IsActive].value").expect("new override");
        assert_eq!((active.old.as_deref(), active.new.as_deref()), (None, Some("0")));
        assert!(!s.changed.iter().any(|c| c.property.contains("m_Name]")), "{:#?}", s.changed);
        assert!(!s.changed.iter().any(|c| c.property.starts_with("m_Component")));
        assert!(s.headline().contains("1 added · 1 removed"));
        assert!(!s.truncated);
        // references get readable names
        let lb = Labeler::new(&[], &guids);
        assert!(lb.decorate("{fileID: 21300000, guid: 99999999999999999999999999999999, type: 3}").ends_with("(Assets/Art/enemy.png)"));
    }

    #[test]
    fn summarizes_material_by_property_name() {
        let old = "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Red\n  m_SavedProperties:\n    m_Floats:\n    - _Glossiness: 0.5\n    - _Metallic: 0\n    m_Colors:\n    - _Color: {r: 1, g: 0, b: 0, a: 1}\n";
        let new = old.replace("    - _Glossiness: 0.5\n", "    - _Cutoff: 0.5\n    - _Glossiness: 0.8\n");
        let s = summarize_unity_yaml(old, &new, &GuidIndex::default());
        let props: Vec<(&str, &str, Option<&str>, Option<&str>)> = s.changed.iter().map(|c| (c.object.as_str(), c.property.as_str(), c.old.as_deref(), c.new.as_deref())).collect();
        assert_eq!(
            props,
            vec![
                ("\"Red\" (Material)", "m_SavedProperties.m_Floats._Cutoff", None, Some("0.5")),
                ("\"Red\" (Material)", "m_SavedProperties.m_Floats._Glossiness", Some("0.5"), Some("0.8")),
            ]
        );
    }

    #[test]
    fn yaml_summary_in_review_for_prefab() {
        let repo = init_repo();
        let root = repo.path();
        std::fs::write(root.join("Assets/Thing.prefab"), SCENE_OLD).unwrap();
        commit_all(root, "prefab").unwrap();
        git(root, &["checkout", "-q", "-b", "studio/i/integration"]).unwrap();
        std::fs::write(root.join("Assets/Thing.prefab"), scene_new()).unwrap();
        commit_all(root, "edit").unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
        let r = review_diff(root, "HEAD", "studio/i/integration", &GuidIndex::default()).unwrap();
        let f = &r.files[0];
        assert_eq!(f.kind, FileKind::Prefab);
        let y = f.yaml.as_ref().unwrap();
        assert_eq!(y.added.len(), 1);
        // without a GUID index the script shows as MonoBehaviour
        assert!(y.changed.iter().any(|c| c.object == "Player › MonoBehaviour" && c.property == "jumpHeight"));
        assert!(r.markdown_overview(50).contains("➕ Enemy (GameObject)"));
    }

    #[test]
    fn guid_index_reads_meta_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Assets/Scripts")).unwrap();
        std::fs::write(dir.path().join("Assets/Scripts/Hero.cs.meta"), "fileFormatVersion: 2\nguid: 1234abcd\nMonoImporter:\n").unwrap();
        let g = GuidIndex::build(dir.path());
        assert_eq!(g.len(), 1);
        assert_eq!(g.path("1234abcd"), Some("Assets/Scripts/Hero.cs"));
        assert_eq!(g.name("1234abcd"), Some("Hero"));
        let lazy = GuidIndex::lazy(dir.path());
        std::fs::write(dir.path().join("Assets/Scripts/Late.cs.meta"), "fileFormatVersion: 2\nguid: 5678\n").unwrap();
        assert_eq!(lazy.name("5678"), Some("Late"), "lazy index scans on first lookup");
        assert_eq!(lazy.len(), 2);
    }

    #[test]
    fn csharp_tokens() {
        let line = "    public float jumpHeight = 5.5f; // metres";
        let toks = syntax_tokens(FileKind::CSharp, line);
        let get = |t: Tok| toks.iter().filter(|(_, k)| *k == t).map(|(r, _)| &line[r.clone()]).collect::<Vec<_>>();
        assert_eq!(get(Tok::Keyword), vec!["public"]);
        assert_eq!(get(Tok::Type), vec!["float"]);
        assert_eq!(get(Tok::Number), vec!["5.5f"]);
        assert_eq!(get(Tok::Comment), vec!["// metres"]);
        let s = "Debug.Log($\"hi {x}\"); [SerializeField]";
        let toks = syntax_tokens(FileKind::CSharp, s);
        assert!(toks.iter().any(|(r, k)| *k == Tok::String && &s[r.clone()] == "$\"hi {x}\""));
        let a = "[SerializeField] private int hp;";
        assert!(syntax_tokens(FileKind::CSharp, a).iter().any(|(r, k)| *k == Tok::Attribute && &a[r.clone()] == "[SerializeField]"));
        assert!(syntax_tokens(FileKind::Text, line).is_empty());
    }
}
