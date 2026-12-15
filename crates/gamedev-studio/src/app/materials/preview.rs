//! Local material drafts never import into Assets. Saving a reviewed draft
//! copies the inspected maps under a new name without re-reading the albedo.
use super::*;
use anyhow::{ensure, Context as _};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, sync::Arc};
use studio_core::guard::{dunce_canonical, resolve_in_root};

#[derive(Default)]
pub(super) struct Draft {
    pub root: Option<PathBuf>,
    pub sample: bool,
    pub channel: usize,
    pub working: bool,
    pub serial: u64,
    pub recipe: Option<String>,
    pub set: Option<Arc<Verified>>,
}

pub(super) struct Verified {
    _storage: tempfile::TempDir,
    pub root: PathBuf,
    pub built: BuiltSet,
    digests: Vec<[u8; 32]>,
    pub resolution: (u32, u32),
    pub params: PbrParams,
    pub tiling: f32,
    pub source: String,
    pub prompt: Option<String>,
}

fn local_dir(root: &Path, relative: &str) -> anyhow::Result<PathBuf> {
    let (path, _) = resolve_in_root(root, relative)?;
    let mut cursor = dunce_canonical(root);
    for part in Path::new(relative).components() {
        cursor.push(part);
        match cursor.symlink_metadata() {
            Ok(meta) => ensure!(
                !meta.is_symlink() && meta.is_dir(),
                "Unexpected material directory"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(path == cursor, "Material directory changed");
    Ok(path)
}

fn read_regular(path: &Path) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    let info = path.symlink_metadata()?;
    const LIMIT: u64 = 64 * 1024 * 1024;
    ensure!(
        info.is_file() && info.len() <= LIMIT,
        "Invalid or oversized texture map"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == info.len(),
        "Texture map changed while reading"
    );
    Ok(bytes)
}

// Deterministic, seamless ceramic tiles for users without an image yet.
fn sample() -> image::RgbaImage {
    image::RgbaImage::from_fn(256, 256, |x, y| {
        let row = y / 32;
        let col = (x + if row % 2 == 1 { 32 } else { 0 }) % 256;
        let grain =
            ((x.wrapping_mul(73) ^ y.wrapping_mul(145) ^ x.wrapping_mul(y)) % 13) as i16 - 6;
        let seam = (col % 64).min(63 - col % 64).min((y % 32).min(31 - y % 32));
        let shade = match seam {
            0 => return image::Rgba([184, 181, 167, 255]),
            1 => -15,
            2 => 9,
            _ => 0,
        };
        let p = [
            [32, 115, 128],
            [36, 123, 142],
            [41, 102, 118],
            [37, 133, 144],
            [56, 135, 139],
        ][((col / 64 + row * 3) % 5) as usize];
        let c = |i: usize| (p[i] + grain + shade).clamp(0, 255) as u8;
        image::Rgba([c(0), c(1), c(2), 255])
    })
}

fn build(
    root: PathBuf,
    input: Option<PathBuf>,
    params: PbrParams,
    tiling: f32,
    prompt: Option<String>,
) -> anyhow::Result<Verified> {
    let parent = local_dir(&root, ".gamedev-studio/previews/materials")?;
    fs::create_dir_all(&parent)?;
    let storage = tempfile::Builder::new()
        .prefix("draft-")
        .tempdir_in(parent)?;
    let source = input
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Ceramic tile · local sample".into());
    let img = match input {
        Some(ref p) => pbr::load_albedo(p)?,
        None => sample(),
    };
    let img = if params.tileable && !studio_media::tile::check_image(&img)?.tileable {
        studio_media::tile::make_tileable(&img, studio_media::tile::TileMethod::Blend, 0.125)
    } else {
        img
    };
    let built = pbr::build_set(
        storage.path(),
        "Draft",
        &img,
        &[],
        &params,
        [tiling, tiling],
    )?;
    let mut digests = vec![];
    for (_, file) in &built.files {
        digests.push(Sha256::digest(read_regular(file)?).into());
    }
    Ok(Verified {
        _storage: storage,
        root,
        built,
        digests,
        resolution: img.dimensions(),
        params,
        tiling,
        source,
        prompt,
    })
}

impl Verified {
    pub(super) fn copy_to(
        &self,
        root: &Path,
        name: &str,
    ) -> anyhow::Result<(String, MaterialSpec)> {
        ensure!(
            self.root == root && clean_name(name).as_deref() == Some(name),
            "Choose a name in the current project"
        );
        let dest = local_dir(root, &materials::project_material_dir(name))?;
        let names = pbr::map_file_names(name);
        ensure!(
            names.len() == self.digests.len() && names.len() == self.built.files.len(),
            "Incomplete material draft"
        );
        let mut files = vec![];
        let mut total = 0;
        for (i, (slot, path)) in self.built.files.iter().enumerate() {
            let data = read_regular(path)?;
            total += data.len();
            ensure!(
                total <= 192 * 1024 * 1024,
                "Texture set exceeds the preview budget"
            );
            ensure!(
                names[i].0 == slot && Sha256::digest(&data)[..] == self.digests[i],
                "Draft changed. Preview the material again."
            );
            files.push((slot.clone(), dest.join(&names[i].1), data));
        }
        let built = BuiltSet {
            files: files
                .iter()
                .map(|(k, p, _)| (k.clone(), p.clone()))
                .collect(),
            preview: self.built.preview.clone(),
            derived: self.built.derived.clone(),
        };
        let spec = project_spec(
            root,
            name,
            self.prompt.as_deref(),
            &self.params,
            &built,
            self.tiling,
            if self.prompt.is_some() {
                "generated"
            } else {
                "textures"
            },
        );
        let meta = dest.join(materials::spec_file_name(name));
        let bytes = serde_json::to_vec_pretty(&spec)?;
        fs::create_dir_all(dest.parent().context("Missing destination")?)?;
        fs::create_dir(&dest)
            .context("Cannot create the material folder. Choose a new name if it exists.")?;
        for (path, data) in files
            .iter()
            .map(|(_, p, d)| (p, d))
            .chain(std::iter::once((&meta, &bytes)))
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .context("Partial save. Check the generated material folder before continuing.")?;
            f.write_all(data)
                .context("Partial save. Inspect the generated texture set.")?;
        }
        Ok((
            meta.strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/"),
            spec,
        ))
    }
}

impl StudioApp {
    pub(in crate::app) fn current_material_channel(&self) -> Option<usize> {
        self.materials
            .draft
            .set
            .as_ref()
            .map(|_| self.materials.draft.channel)
    }
    pub(super) fn render_draft(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        let m = &mut self.materials;
        m.draft.serial = m.draft.serial.wrapping_add(1);
        let serial = m.draft.serial;
        let identity = m.name.clone();
        m.preview = None;
        m.saved = None;
        m.draft.set = None;
        if m.draft.working || (!m.draft.sample && m.albedo.is_none()) {
            return;
        }
        let input = if m.draft.sample {
            None
        } else {
            m.albedo.clone()
        };
        let (p, t, recipe) = (m.params.clone(), m.tiling, m.draft.recipe.clone());
        m.draft.working = true;
        m.draft.root = Some(root.clone());
        m.status = None;
        cx.spawn(async move |this, cx| {
            let origin = root.clone();
            let result = cx
                .background_executor()
                .spawn(async move { build(root, input, p, t, recipe) })
                .await;
            let _ = this.update(cx, move |app, cx| {
                if app.materials.name != identity
                    || app.output_root().as_ref() != Some(&origin)
                    || app.materials.draft.root.as_ref() != Some(&origin)
                {
                    return;
                }
                let m = &mut app.materials;
                m.draft.working = false;
                if serial != m.draft.serial {
                    app.render_draft(cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(set) => {
                        m.preview = Some(set.built.clone());
                        m.draft.set = Some(Arc::new(set));
                    }
                    Err(err) => {
                        m.status = Some((format!("{err:#}"), ERR));
                    }
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            return;
        };
        let Some(set) = self.materials.draft.set.clone() else {
            return;
        };
        if self.materials.draft.working || self.materials.busy.is_some() {
            return;
        }
        let root = s.paths.root.clone();
        let name = self.mat_name(cx);
        let serial = self.materials.draft.serial;
        self.mat_bg(
            "Saving verified maps…",
            async move { tokio::task::spawn_blocking(move || set.copy_to(&root, &name)).await? },
            cx,
            move |app, (result, spec), _| {
                if app.materials.draft.serial == serial {
                    app.materials.saved = Some((result, spec));
                    app.materials.status = Some((
                        "Six verified maps saved. Create the Unity material when ready.".into(),
                        OK,
                    ));
                }
                app.materials.lib_loaded = false;
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn material_saves_inspected_bytes_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce_canonical(tmp.path());
        let draft = build(root.clone(), None, PbrParams::default(), 1., None).unwrap();
        assert!(!root.join("Assets").exists());
        let (_, spec) = draft.copy_to(&root, "HarborTile").unwrap();
        assert_eq!(spec.maps.len(), 6);
        let a = fs::read(root.join(&spec.maps["baseMap"])).unwrap();
        assert_eq!(a, fs::read(&draft.built.files[0].1).unwrap());
        assert!(draft.copy_to(&root, "HarborTile").is_err());
        fs::write(&draft.built.files[1].1, b"changed").unwrap();
        assert!(draft.copy_to(&root, "AnotherTile").is_err());
        assert!(!root
            .join(materials::project_material_dir("AnotherTile"))
            .exists());
        assert!(draft.copy_to(&root, "../elsewhere").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn preview_folder_must_not_be_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), tmp.path().join(".gamedev-studio")).unwrap();
        assert!(build(tmp.path().into(), None, PbrParams::default(), 1., None).is_err());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
