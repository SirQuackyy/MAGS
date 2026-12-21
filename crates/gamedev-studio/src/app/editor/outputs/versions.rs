//! Media decoders reopen paths and audio can start much later. Give them a
//! bounded, private copy of the two reviewed versions. Removing the selection
//! releases both. Approval still checks the actual worktree and staging files.
use super::*;
use crate::preview::ModelGeometry;
use std::io::Write;
use studio_core::review::{ImportChange, IncludedFile};

mod model;

#[derive(Default)]
pub(super) struct Media {
    pub(super) pair: Option<Pair>,
    single: Option<(tempfile::TempDir, PathBuf)>,
    linked: std::collections::BTreeMap<String, &'static str>,
    geometry: [Option<ModelGeometry>; 2],
    pub(super) note: Option<String>,
    pub(super) warning: Option<&'static str>,
}

impl Media {
    pub(super) fn prepare(
        item: &Item,
        change: &ImportChange,
        files: &[ImportChange],
        current_links: &std::collections::BTreeMap<String, IncludedFile>,
        active: &impl Fn() -> bool,
    ) -> Self {
        if matches!(item.extension().as_str(), "gltf" | "glb") {
            return model::prepare(item, change, files, current_links, active).unwrap_or(Self {
                warning: Some("Model preview unavailable. Check the reviewed model and linked files, their hashes and the 128 MiB limit."),
                ..Default::default()
            });
        }
        match Pair::prepare(item, change, active) {
            Ok(pair) => Self {
                pair,
                ..Default::default()
            },
            Err(_) => Self {
                warning: Some(
                    "File details only for Current. A/B needs two verified local audio files within 128 MiB.",
                ),
                ..Default::default()
            },
        }
    }

    pub(super) fn closed_review(
        item: &Item,
        output: &Loaded,
        active: &impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let Some(r) = item.review.as_ref().filter(|r| r.status != ReviewStatus::Pending) else {
            return Ok(None);
        };
        let kind = if item.parent_submission().is_some() {
            match item.category() {
                "3D" => AssetKind::Model,
                "Audio" => AssetKind::Audio,
                _ => return Ok(None),
            }
        } else {
            r.kind
        };
        if output.photo.is_some()
            || !matches!(kind, AssetKind::Model | AssetKind::Animation | AssetKind::Audio)
            || !item.can_render(kind)
        {
            return Ok(None);
        }
        let primary = IncludedFile {
            name: item.name(),
            bytes: output.bytes,
            sha256: output.sha.clone(),
        };
        let files = studio_core::review::included_files(r)?;
        if matches!(item.extension().as_str(), "glb" | "gltf") {
            let row = |file: IncludedFile| ImportChange {
                destination: item.rel.with_file_name(&file.name).to_string_lossy().into_owned(),
                current: None,
                proposed: file,
            };
            let primary = row(primary);
            let files: Vec<_> = files.into_iter().map(row).collect();
            return model::prepare(item, &primary, &files, &Default::default(), active).map(Some);
        }

        let dir = tempfile::Builder::new().prefix("mags-recorded-review-").tempdir()?;
        let mut remaining = LIMIT.checked_sub(primary.bytes).context("Review exceeds 128 MiB")?;
        let main = copy_verified(item, &primary, dir.path(), active)?;
        if kind == AssetKind::Model && item.parent_submission().is_none() {
            for file in &files {
                remaining = remaining.checked_sub(file.bytes).context("Review exceeds 128 MiB")?;
                copy_verified(&item.attachment(file), file, dir.path(), active)?;
            }
        }
        Ok(Some(Self { single: Some((dir, main)), ..Default::default() }))
    }

    pub(super) fn proposed(&self) -> Option<&Path> {
        self.pair
            .as_ref()
            .map(|p| p.path(false))
            .or_else(|| self.single.as_ref().map(|(_, path)| path.as_path()))
    }

    pub(super) fn link_label(&self, name: &str) -> Option<&'static str> {
        self.linked.get(name).copied()
    }

    pub(super) fn observe_geometry(&mut self, viewer: &AssetPreview) {
        let Some(path) = viewer.path.as_deref() else { return };
        if self.proposed() == Some(path) {
            self.geometry[1] = viewer.model_geometry();
        } else if self.pair.as_ref().is_some_and(|pair| {
            pair.kind == AssetKind::Model && pair.path(true) == path
        }) {
            self.geometry[0] = viewer.model_geometry();
        }
    }

    pub(super) fn verified_proposed_triangles(&self, audited: u64) -> bool {
        self.geometry[1].is_some_and(|model| model.triangles as u64 == audited)
    }

    pub(super) fn geometry_label(&self) -> Option<[String; 3]> {
        let [Some(current), Some(proposed)] = self.geometry else { return None };
        Some([
            format!("Triangles · {} → {}", current.triangles, proposed.triangles),
            format!("Source vertices · {} → {}", current.vertices, proposed.vertices),
            format!("Meshes · {} → {}", current.meshes, proposed.meshes),
        ])
    }

    pub(super) fn resource_labels(&self) -> Option<[String; 2]> {
        let [Some(current), Some(proposed)] = self.geometry else { return None };
        let texture = |side| match side {
            Some(0) => "none".to_owned(),
            Some(px) => format!("{px} px"),
            None => "unknown".to_owned(),
        };
        Some([
            format!("Unique material slots · {} → {}", current.material_slots, proposed.material_slots),
            format!("Largest source texture side · {} → {}", texture(current.largest_texture_side), texture(proposed.largest_texture_side)),
        ])
    }

    pub(super) fn resource_budget_labels(
        &self,
        materials: Option<(u64, u64)>,
        texture_px: Option<(u64, u64)>,
    ) -> [Option<String>; 2] {
        let [Some(current), Some(proposed)] = self.geometry else { return [None, None] };
        let material_label = materials.and_then(|(limit, audited)| {
            (proposed.material_slots as u64 == audited).then(|| format!(
                "Material limit {limit} · {} → {}",
                budget_margin(limit, current.material_slots as u64),
                budget_margin(limit, audited),
            ))
        });
        let texture_label = texture_px.and_then(|(limit, audited)| {
            let before = u64::from(current.largest_texture_side?);
            let after = u64::from(proposed.largest_texture_side?);
            let margin = |side| if side == 0 { "no textures".to_owned() } else { budget_margin(limit, side) };
            (after == audited).then(|| format!("Texture side limit {limit}px · {} → {}", margin(before), margin(after)))
        });
        [material_label, texture_label]
    }

    pub(super) fn triangle_budget_label(&self, limit: u64, audited_proposed: u64) -> Option<String> {
        let [Some(current), Some(proposed)] = self.geometry else { return None };
        if !self.verified_proposed_triangles(audited_proposed) {
            return None;
        }
        Some(format!(
            "Triangle limit {limit} · {} → {}",
            budget_margin(limit, current.triangles as u64),
            budget_margin(limit, proposed.triangles as u64),
        ))
    }
}

pub(super) fn budget_margin(limit: u64, measured: u64) -> String {
    match limit.checked_sub(measured) {
        Some(0) => "at limit".to_owned(),
        Some(n) => format!("{n} under"),
        None => format!("{} over", measured - limit),
    }
}

fn copy_verified(
    it: &Item,
    expected: &IncludedFile,
    folder: &Path,
    active: &impl Fn() -> bool,
) -> Result<PathBuf> {
    ensure!(active(), "Selection changed");
    let path = it.file()?;
    let mut input = std::fs::File::open(path)?;
    ensure!(input.metadata()?.len() == expected.bytes, "Media changed");
    let target = folder.join(it.name());
    let mut output = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&target)?;
    let mut digest = Sha256::new();
    let mut seen = 0u64;
    let mut buf = [0u8; 65536];
    loop {
        ensure!(active(), "Selection changed");
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        seen += n as u64;
        ensure!(seen <= expected.bytes, "Media changed");
        digest.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    output.flush()?;
    drop(output);
    ensure!(
        seen == expected.bytes
            && digest
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == expected.sha256,
        "Media changed"
    );
    if seen <= 4096 {
        ensure!(
            studio_core::gitops::inspection::lfs_pointer(&std::fs::read(&target)?).is_none(),
            "Git LFS object unavailable"
        );
    }
    Ok(target)
}

const LIMIT: u64 = 128 * 1024 * 1024;
pub(super) struct Pair {
    _dir: tempfile::TempDir,
    current: PathBuf,
    proposed: PathBuf,
    pub kind: AssetKind,
    pub linked_only: bool,
}
impl Pair {
    pub fn path(&self, current: bool) -> &Path {
        if current {
            &self.current
        } else {
            &self.proposed
        }
    }
    pub fn prepare(
        item: &Item,
        change: &ImportChange,
        active: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let Some(before) = change.current.as_ref().filter(|v| *v != &change.proposed) else {
            return Ok(None);
        };
        let kind = match item.extension().as_str() {
            "wav" | "mp3" | "ogg" | "flac" => AssetKind::Audio,
            _ => return Ok(None),
        };
        ensure!(
            before.bytes.saturating_add(change.proposed.bytes) <= LIMIT,
            "Media pair exceeds 128 MiB"
        );
        let old = Item {
            root: item.root.clone(),
            rel: change.destination.clone().into(),
            source: "Current",
            review: None,
            expected_sha: None,
        };
        let dir = tempfile::Builder::new().prefix("mags-review-").tempdir()?;
        let copy = |it: &Item, expected: &IncludedFile, side: &str| -> Result<PathBuf> {
            let folder = dir.path().join(side);
            std::fs::create_dir(&folder)?;
            copy_verified(it, expected, &folder, &active)
        };
        let current = copy(&old, before, "current")?;
        let proposed = copy(item, &change.proposed, "proposed")?;
        Ok(Some(Self {
            _dir: dir,
            current,
            proposed,
            kind,
            linked_only: false,
        }))
    }
}

// Other preview surfaces without an import manifest require embedded data.
pub(in crate::app::editor) fn embedded_glb(path: &Path) -> Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 20];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..4] == b"glTF" && &header[16..] == b"JSON",
        "Unsupported GLB"
    );
    let size = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
    ensure!(size <= 8 * 1024 * 1024, "GLB manifest too large");
    let mut json = vec![0; size];
    file.read_exact(&mut json)?;
    let value: serde_json::Value = serde_json::from_slice(&json)?;
    for key in ["buffers", "images"] {
        for entry in value[key].as_array().into_iter().flatten() {
            ensure!(
                entry.get("uri").is_none(),
                "Linked resources require the original folder"
            );
        }
    }
    Ok(())
}

impl StudioApp {
    pub(in crate::app::editor) fn review_preview_command(
        &mut self,
        cmd: Command,
        cx: &mut Context<Self>,
    ) {
        let b = &mut self.editor.outputs;
        if b.pending.is_some() || b.loading || b.confirm {
            return;
        }
        if let Some(window) = cx.active_window() {
            if b.motion_command(cmd, window, Instant::now()) {
                cx.notify();
                return;
            }
        }
        let change = b.loaded.as_ref().and_then(|l| l.comparison.as_ref());
        match cmd {
            Command::Branch(next) if change.is_some_and(|c| c.media.pair.is_some()) => {
                self.compare_media(!next, cx)
            }
            Command::Branch(next) if change.is_some_and(|c| c.current.is_some()) => {
                b.split = if next { 0. } else { 1. };
                cx.notify();
            }
            Command::Branch(next) if b.recorded_animation_frames() => {
                if let Some(frame) = b.adjacent_recorded_frame(next) {
                    self.select_output(frame, cx);
                    cx.notify();
                }
            }
            Command::PreviewPlayback if b.viewer.is_some() => {
                if let Some(viewer) = &b.viewer {
                    viewer.update(cx, |v, cx| v.toggle_playback(cx));
                }
            }
            _ => {
                b.playback(cmd);
                cx.notify();
            }
        }
    }

    pub(super) fn compare_media(&mut self, current: bool, cx: &mut Context<Self>) {
        let b = &mut self.editor.outputs;
        if b.pending.is_some() || b.confirm || b.loading || b.scan || b.media_current == current {
            return;
        }
        let Some(pair) = b
            .loaded
            .as_ref()
            .and_then(|l| l.comparison.as_ref())
            .and_then(|c| c.media.pair.as_ref())
        else {
            return;
        };
        let Some(viewer) = &b.viewer else {
            return;
        };
        let path = pair.path(current).to_owned();
        viewer.update(cx, |v, cx| v.switch_version(path, pair.kind, true, cx));
        b.confirm = false;
        b.media_current = current;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_budget_requires_both_decoded_models_and_a_matching_audit_count() {
        let geometry = |triangles| Some(ModelGeometry {
            triangles, meshes: 1, vertices: 100, material_slots: 1, largest_texture_side: Some(0),
        });
        let mut media = Media { geometry: [geometry(350), geometry(280)], ..Default::default() };
        assert_eq!(media.triangle_budget_label(300, 280).as_deref(), Some("Triangle limit 300 · 50 over → 20 under"));
        assert_eq!(media.triangle_budget_label(280, 280).as_deref(), Some("Triangle limit 280 · 70 over → at limit"));
        assert_eq!(media.triangle_budget_label(300, 279), None);
        media.geometry[0] = None;
        assert_eq!(media.triangle_budget_label(300, 280), None);
    }

    #[test]
    fn source_resource_budget_distinguishes_unknown_mismatch_and_no_texture() {
        let geometry = |material_slots, largest_texture_side| Some(ModelGeometry {
            triangles: 12, meshes: 1, vertices: 20, material_slots, largest_texture_side,
        });
        let mut media = Media { geometry: [geometry(4, Some(1024)), geometry(2, Some(512))], ..Default::default() };
        let [materials, texture] = media.resource_budget_labels(Some((3, 2)), Some((512, 512)));
        assert_eq!(materials.as_deref(), Some("Material limit 3 · 1 over → 1 under"));
        assert_eq!(texture.as_deref(), Some("Texture side limit 512px · 512 over → at limit"));
        assert_eq!(media.resource_budget_labels(Some((3, 1)), Some((512, 256))), [None, None]);
        media.geometry[1] = geometry(0, None);
        assert_eq!(media.resource_budget_labels(None, Some((512, 0))), [None, None]);
        assert!(media.resource_labels().unwrap()[1].ends_with("1024 px → unknown"));
        media.geometry[1] = geometry(0, Some(0));
        let [_, texture] = media.resource_budget_labels(None, Some((512, 0)));
        assert_eq!(texture.as_deref(), Some("Texture side limit 512px · 512 over → no textures"));
    }
    fn sample() -> (tempfile::TempDir, Item, ImportChange) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let item = Item {
            root: root.clone(),
            rel: "Staged/chime.wav".into(),
            source: "Review",
            review: None,
            expected_sha: None,
        };
        let make = |name: &str, body: &[u8]| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, body).unwrap();
            IncludedFile {
                name: "chime.wav".into(),
                bytes: body.len() as u64,
                sha256: studio_core::review::sha256_file(&path).unwrap(),
            }
        };
        let change = ImportChange {
            destination: "Assets/chime.wav".into(),
            current: Some(make("Assets/chime.wav", b"old")),
            proposed: make("Staged/chime.wav", b"new"),
        };
        (d, item, change)
    }
    #[test]
    fn switching_versions_uses_the_exact_review_and_releases_the_files() {
        let (_d, item, c) = sample();
        let pair = Pair::prepare(&item, &c, || true).unwrap().unwrap();
        let saved = pair.path(false).to_owned();
        std::fs::write(item.file().unwrap(), b"bad").unwrap();
        assert_eq!(std::fs::read(pair.path(true)).unwrap(), b"old");
        assert_eq!(std::fs::read(&saved).unwrap(), b"new");
        assert!(Pair::prepare(&item, &c, || true).is_err());
        drop(pair);
        assert!(!saved.exists());
    }
    #[test]
    fn cancelled_missing_identical_and_over_limit_media_do_not_start_two_decoders() {
        let (_d, item, mut c) = sample();
        assert!(Pair::prepare(&item, &c, || false).is_err());
        c.current.as_mut().unwrap().bytes = LIMIT;
        assert!(Pair::prepare(&item, &c, || true).is_err());
        c.current = Some(c.proposed.clone());
        assert!(Pair::prepare(&item, &c, || true).unwrap().is_none());
        c.current = None;
        assert!(Pair::prepare(&item, &c, || true).unwrap().is_none());
    }
}
