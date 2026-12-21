//! The [`Studio`] side of the UI flow designer ([`crate::ui_flow`]) and sketch-to-level
//! ([`crate::level_sketch`]): agent turns the panels start (explicit clicks only).
//!
//! * [`Studio::ui_wireframe_from_image`] — a read-only 2D/UI turn with the sketch image attached
//!   proposes the wireframe elements (structured output), which the user then edits.
//! * [`Studio::sketch_cleanup`] — a read-only Ideation turn tidies a hand-drawn level (same size).
//! * [`Studio::sketch_decorate`] — a one-task Quick-Edit-style job: Unity Systems builds and
//!   decorates the level, or 3D Modeling models a modular kit for it.

use super::Studio;
use crate::codex::protocol::SandboxMode;
use crate::events::Level;
use crate::level_sketch::{self, Sketch};
use crate::roles::Role;
use crate::ui_flow::{self, Element, Flow};
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Hold a private copy for the lifetime of an image-to-wireframe turn.
fn stage_image(root: &Path, src: &Path) -> Result<(tempfile::TempDir, PathBuf)> {
    const MAX_BYTES: u64 = 20 * 1024 * 1024;
    let ext = src.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
        bail!("pick a PNG, JPEG, WebP, GIF or BMP image");
    }
    let metadata = src.metadata().context("reading the selected sketch metadata")?;
    if !metadata.is_file() {
        bail!("pick an image file");
    }
    if metadata.len() > MAX_BYTES {
        bail!("the image is larger than 20 MB");
    }

    let refs = root.join(".gamedev-studio").join("refs").join("ui");
    std::fs::create_dir_all(&refs)?;
    let stage = tempfile::Builder::new().prefix("wireframe-").tempdir_in(refs)?;
    let stem = src.file_stem().and_then(|s| s.to_str()).map(crate::shader::file_stem)
        .filter(|s| !s.is_empty()).unwrap_or_else(|| "sketch".into());
    let dest = stage.path().join(format!("{stem}.{ext}"));
    let source = std::fs::File::open(src).context("opening the selected sketch")?;
    let mut saved = std::fs::File::create(&dest)?;
    let copied = std::io::copy(&mut source.take(MAX_BYTES + 1), &mut saved)
        .context("copying the selected sketch")?;
    if copied > MAX_BYTES {
        bail!("the image is larger than 20 MB");
    }
    Ok((stage, dest))
}

impl Studio {
    /// Ask the 2D/UI agent to read a sketch / mock-up image and propose the wireframe of
    /// `screen` (elements on the 32 × 18 grid). Nothing is saved: the panel shows the proposal.
    pub async fn ui_wireframe_from_image(&self, flow: &Flow, screen: &str, image: &Path) -> Result<Vec<Element>> {
        let s = flow.screen(screen).with_context(|| format!("no screen `{screen}`"))?;
        let (_stage, img) = stage_image(&self.paths.root, image)?;
        let spec = self.spec(Role::UiDesign2d, None, Some("ui-wireframe"), &self.paths.root, SandboxMode::ReadOnly, None);
        let mut session = self.new_session(spec).await?;
        session.attach_images(vec![img]);
        let ctl = self.ctl(self.sink(Role::UiDesign2d, None, Some("ui-wireframe".into())));
        let out = session.drive(&ui_flow::proposal_prompt(s, flow), Some(ui_flow::proposal_schema()), &ctl).await?;
        let v = crate::blueprint::extract_json(&out.final_message).context("the 2D/UI agent did not return a wireframe")?;
        let els = ui_flow::parse_elements(&v)?;
        self.log(Level::Info, "ui-flow", format!("wireframe proposal for `{screen}`: {} element(s){}", els.len(), v["notes"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" — {n}")).unwrap_or_default()));
        Ok(els)
    }

    /// A read-only Ideation turn tidies the sketch (same size; validator issues as hints).
    pub async fn sketch_cleanup(&self, sketch: &Sketch) -> Result<Sketch> {
        let issues = match level_sketch::to_layout(sketch, 0, usize::MAX) {
            Ok(e) => e.layout.validation.issues.into_iter().chain(e.warnings).collect(),
            Err(e) => vec![format!("{e:#}")],
        };
        let prompt = level_sketch::cleanup_prompt(sketch, &issues);
        let v = self.structured_turns(Role::IdeationGeneralist, "sketch-cleanup", &[prompt], level_sketch::cleanup_schema()).await?;
        let v = v.into_iter().next().context("no cleanup result")?;
        let out = level_sketch::parse_cleanup(sketch, &v)?;
        if let Some(n) = v["notes"].as_str().filter(|n| !n.is_empty()) {
            self.log(Level::Info, "sketch", format!("cleanup: {n}"));
        }
        Ok(out)
    }

    /// "Send to agent: decorate this level": a one-task job with the layout JSON attached
    /// (Unity Systems builds + decorates; 3D Modeling models a modular kit for it).
    pub fn sketch_decorate(self: &Arc<Self>, sketch: &Sketch, role: Role) -> Result<String> {
        if !matches!(role, Role::UnitySystems | Role::Modeling3d) {
            bail!("decorate goes to Unity Systems or 3D Modeling");
        }
        let ex = level_sketch::to_layout(sketch, 0, usize::MAX)?;
        if !ex.layout.validation.ok {
            bail!("fix the sketch first: {}", ex.layout.validation.issues.join("; "));
        }
        let stem = level_sketch::stem(&sketch.name);
        let rel = format!("Assets/_Project/Levels/{stem}.level.json");
        let json = serde_json::to_string(&ex.layout)?;
        if json.len() > 120_000 {
            bail!("the level is too large to hand to an agent (make it smaller than ~64×64)");
        }
        let mut bp = level_sketch::decorate_blueprint(&sketch.name, &rel, &level_sketch::summary(&ex), role);
        let save = if role == Role::UnitySystems {
            format!("\n\nFirst save this layout JSON (one line) to `{rel}` — the level_sketch export, verbatim:\n```json\n{json}\n```")
        } else {
            format!("\n\nLayout (ASCII, row 0 = far edge):\n```\n{}\n```", ex.layout.grid.join("\n"))
        };
        bp.tasks[0].detail.push_str(&save);
        bp.summary = bp.tasks[0].detail.clone();
        let prompt = format!("Decorate level {stem}");
        self.start_quick_task(bp, &prompt, Some(format!("sketch:{stem}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireframe_turns_keep_separate_image_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("My Sketch!.png");
        std::fs::write(&src, b"first sketch").unwrap();
        let (first, first_path) = stage_image(tmp.path(), &src).unwrap();
        std::fs::write(&src, b"second sketch").unwrap();
        let (second, second_path) = stage_image(tmp.path(), &src).unwrap();
        let refs = tmp.path().join(".gamedev-studio/refs/ui");
        assert!(first_path.starts_with(&refs));
        assert!(second_path.starts_with(&refs));
        assert!(first_path.ends_with("MySketch.png"));
        assert!(second_path.ends_with("MySketch.png"));
        assert_ne!(first_path, second_path);
        assert_eq!(std::fs::read(&first_path).unwrap(), b"first sketch");
        assert_eq!(std::fs::read(&second_path).unwrap(), b"second sketch");
        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.is_file());
        drop(second);
        assert!(!second_path.exists());

        assert!(stage_image(tmp.path(), &tmp.path().join("notes.txt")).is_err());
        let oversized = tmp.path().join("large.png");
        std::fs::File::create(&oversized).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
        assert!(stage_image(tmp.path(), &oversized).is_err());
    }
}
