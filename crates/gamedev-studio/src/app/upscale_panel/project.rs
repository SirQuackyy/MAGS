//! Project results live outside Unity's Assets until a person approves them.
use super::*;
use anyhow::{Context, Result, ensure};
use std::fs::{self, File};
use std::io::Read;
use studio_core::review::forge;
use upscale::UpscaleFileReport;

pub(super) struct Prepared {
    pub origin: forge::Origin,
    base: (String, String),
    source_license_sha256: Option<String>,
    image: (PathBuf, String),
    provenance: (PathBuf, String),
    license: Option<(PathBuf, String)>,
}

fn bounded_read(path: &Path) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= forge::LIMIT,
        "Invalid prepared texture file"
    );
    let mut data = Vec::new();
    File::open(path)?
        .take(forge::LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= forge::LIMIT,
        "Prepared texture exceeds 32 MiB"
    );
    Ok(data)
}

impl Prepared {
    pub(super) fn stage(&self, root: &Path) -> Result<forge::Pending> {
        let image = bounded_read(&self.image.0)?;
        let provenance = bounded_read(&self.provenance.0)?;
        let license = self
            .license
            .as_ref()
            .map(|(path, sha)| bounded_read(path).map(|data| (data, sha.as_str())))
            .transpose()?;
        forge::stage_upscale(
            root,
            &self.origin,
            forge::UpscaleDraft {
                base: &self.base,
                source_license_sha256: self.source_license_sha256.as_deref(),
                image: (&image, &self.image.1),
                provenance: (&provenance, &self.provenance.1),
                license: license
                    .as_ref()
                    .map(|(bytes, sha)| (bytes.as_slice(), *sha)),
            },
        )
    }
}

pub(super) struct Source {
    pub input: PathBuf,
    pub output: PathBuf,
    pub private: bool,
    snapshot: Option<Snapshot>,
    _source_cache: Option<tempfile::TempDir>,
}

struct Snapshot {
    source: PathBuf,
    sha256: String,
    base: Option<(String, String)>,
    license_sha256: Option<String>,
}

impl Source {
    pub(super) fn new(
        src: &Path,
        root: Option<&Path>,
        cache: Option<&Path>,
        index: usize,
        opts: &UpscaleOptions,
    ) -> Result<Self> {
        let adjacent = upscale::default_output(src, opts);
        let external = || Self {
            input: src.into(),
            output: adjacent.clone(),
            private: false,
            snapshot: None,
            _source_cache: None,
        };
        let Some(root) = root else {
            return Ok(external());
        };
        let resolved_parent = src
            .parent()
            .context("Missing source folder")?
            .canonicalize()?;
        let canonical_root = root.canonicalize()?;
        if !src.starts_with(root) && !resolved_parent.starts_with(canonical_root) {
            return Ok(external());
        }

        let cache = cache.context("The project preview cache is unavailable")?;
        let output_dir = cache.join(format!("take-{}", index + 1));
        fs::create_dir(&output_dir)?;
        let output = output_dir.join(adjacent.file_name().context("Invalid output name")?);
        let mut source = Self {
            input: src.into(),
            output,
            private: true,
            snapshot: None,
            _source_cache: None,
        };
        let Some(relative) = src.strip_prefix(root).ok().filter(|path| {
            path.starts_with("Assets")
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        }) else {
            return Ok(source);
        };

        let bytes = forge::read_source(root, relative)?;
        let license = forge::upscale_source_license(root, relative)?;
        let temp = tempfile::Builder::new()
            .prefix("source-")
            .tempdir_in(cache)?;
        let input = temp
            .path()
            .join(relative.file_name().context("Invalid source name")?);
        fs::write(&input, &bytes)?;
        if let Some(license) = &license {
            let stem = input
                .file_stem()
                .and_then(|name| name.to_str())
                .context("Invalid source name")?;
            fs::write(
                input.with_file_name(format!("{stem}.license.json")),
                license,
            )?;
        }
        source.input = input;
        source.snapshot = Some(Snapshot {
            source: relative.into(),
            sha256: forge::digest(&bytes),
            base: forge::upscale_base(root).ok(),
            license_sha256: license.as_deref().map(forge::digest),
        });
        source._source_cache = Some(temp);
        Ok(source)
    }

    pub(super) fn prepared(&self, report: &UpscaleFileReport) -> Result<Option<Prepared>> {
        let Some(snapshot) = &self.snapshot else {
            return Ok(None);
        };
        let Some(base) = &snapshot.base else {
            return Ok(None);
        };
        let (width, height) = report.outcome.output_size;
        anyhow::ensure!(
            width <= 8192 && height <= 8192,
            "Forge preview supports textures up to 8192 px per side"
        );
        let verify = |path: &Path| -> Result<(PathBuf, String)> {
            Ok((path.to_owned(), forge::digest(&bounded_read(path)?)))
        };
        Ok(Some(Prepared {
            origin: forge::Origin {
                source: snapshot.source.clone(),
                sha256: snapshot.sha256.clone(),
                recipe: format!("Texture upscale · {}", report.outcome.mode),
            },
            base: base.clone(),
            source_license_sha256: snapshot.license_sha256.clone(),
            image: verify(&report.output)?,
            provenance: verify(&report.provenance)?,
            license: report.license.as_deref().map(verify).transpose()?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_input_without_a_named_branch_still_previews_privately() -> Result<()> {
        let project = tempfile::tempdir()?;
        let cache = tempfile::tempdir()?;
        let assets = project.path().join("Assets");
        fs::create_dir(&assets)?;
        let source = assets.join("Tile.png");
        fs::write(&source, b"fixture source")?;

        let take = Source::new(
            &source,
            Some(project.path()),
            Some(cache.path()),
            0,
            &UpscaleOptions::default(),
        )?;
        assert!(take.private);
        assert!(take.output.starts_with(cache.path()));
        assert_eq!(fs::read(&take.input)?, b"fixture source");
        assert!(take.snapshot.unwrap().base.is_none());
        assert_eq!(fs::read_dir(assets)?.count(), 1);
        Ok(())
    }
}
