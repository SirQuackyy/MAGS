//! Stage the prepared texture and its provenance/licence as one human review.
use super::*;

pub(super) const REPORT: &str = "manualUpscale";
const PROVENANCE: &str = "upscale.provenance.json";
const LICENSE: &str = "upscale.license.json";

#[derive(Serialize, Deserialize)]
pub(super) struct Upscale {
    source_license_sha256: Option<String>,
    provenance_sha256: String,
    license_sha256: Option<String>,
}

impl Upscale {
    pub(super) fn read(item: &ReviewItem) -> Result<Option<Self>> {
        let Some(value) = item.auto_report.get(REPORT) else {
            return Ok(None);
        };
        ensure!(item.kind == AssetKind::Sprite, "Invalid texture review");
        Ok(Some(serde_json::from_value(value.clone())?))
    }

    pub(super) fn path(&self, origin: &Origin, image_sha256: &str) -> Result<String> {
        let source = origin.source.to_str().context("Non-Unicode texture path")?;
        let key = digest(&serde_json::to_vec(&(
            source.replace('\\', "/"),
            &origin.sha256,
            image_sha256,
            &self.provenance_sha256,
            &self.license_sha256,
        ))?);
        Ok(format!(
            "_Staging/{SERIES}/{}/{key}/upscale.png",
            AssetKind::Sprite.staging_dir(),
        ))
    }

    pub(super) fn verify_source_license(&self, root: &Path, source: &Path) -> Result<()> {
        ensure!(
            upscale_source_license(root, source)?.as_deref().map(digest)
                == self.source_license_sha256,
            "Source licence changed. Discard and rebuild the preview."
        );
        Ok(())
    }

    pub(super) fn verify_companions(&self, files: &[IncludedFile]) -> Result<()> {
        ensure!(
            files.len() == 1 + usize::from(self.license_sha256.is_some())
                && files.iter().all(|file| {
                    let expected = match file.name.as_str() {
                        PROVENANCE => Some(self.provenance_sha256.as_str()),
                        LICENSE => self.license_sha256.as_deref(),
                        _ => None,
                    };
                    expected == Some(file.sha256.as_str()) && file.bytes <= LIMIT
                }),
            "The prepared texture requires its exact provenance and licence files"
        );
        Ok(())
    }
}

pub struct UpscaleDraft<'a> {
    pub base: &'a (String, String),
    pub source_license_sha256: Option<&'a str>,
    pub image: (&'a [u8], &'a str),
    pub provenance: (&'a [u8], &'a str),
    pub license: Option<(&'a [u8], &'a str)>,
}

pub fn upscale_base(root: &Path) -> Result<(String, String)> {
    let base = import::target(root)?.context("A named project branch is required")?;
    Ok((base.branch, base.head))
}

pub fn upscale_source_license(root: &Path, source: &Path) -> Result<Option<Vec<u8>>> {
    let source = plain(root, source)?;
    let stem = source
        .file_stem()
        .and_then(|name| name.to_str())
        .context("Invalid texture name")?;
    let path = source.with_file_name(format!("{stem}.license.json"));
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        result => {
            let meta = result?;
            ensure!(
                meta.is_file() && meta.len() <= LIMIT,
                "Invalid source licence file"
            );
            let mut bytes = Vec::new();
            File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= LIMIT, "Source licence exceeds 32 MiB");
            Ok(Some(bytes))
        }
    }
}

pub fn stage_upscale(root: &Path, origin: &Origin, draft: UpscaleDraft<'_>) -> Result<Pending> {
    ensure!(
        origin
            .source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
        "Choose a PNG source in Project"
    );
    let kind = AssetKind::Sprite;
    let (image, expected) = draft.image;
    ensure!(
        image.starts_with(b"\x89PNG\r\n\x1a\n") && expected != origin.sha256,
        "Choose a changed PNG variant"
    );
    let files = [
        Some(("upscale.png", draft.image)),
        Some((PROVENANCE, draft.provenance)),
        draft.license.map(|file| (LICENSE, file)),
    ];
    for (name, (bytes, expected)) in files.iter().flatten() {
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= LIMIT && digest(bytes) == *expected,
            "Prepared file changed: {name}. Rebuild the preview."
        );
        if *name != "upscale.png" {
            ensure!(
                serde_json::from_slice::<serde_json::Value>(bytes)?.is_object(),
                "Invalid texture sidecar: {name}"
            );
        }
    }
    let q = open(root)?;
    let base = upscale_base(&q.root)?;
    ensure!(
        &base == draft.base,
        "Project branch advanced. Rebuild the preview."
    );
    ensure!(
        upscale_source_license(&q.root, &origin.source)?
            .as_deref()
            .map(digest)
            .as_deref()
            == draft.source_license_sha256
            && draft.license.is_some() == draft.source_license_sha256.is_some(),
        "Source licence changed. Rebuild the preview."
    );
    ensure!(
        import::recovery::journal(&q.root)?.is_none(),
        "Resolve the earlier import before staging"
    );
    ensure!(
        digest(&read_source(&q.root, &origin.source)?) == origin.sha256,
        "Source changed. Rebuild the preview."
    );
    let upscale = Upscale {
        source_license_sha256: draft.source_license_sha256.map(str::to_owned),
        provenance_sha256: draft.provenance.1.into(),
        license_sha256: draft.license.map(|file| file.1.into()),
    };
    let rel = upscale.path(origin, expected)?;
    let folder = rel
        .strip_suffix("upscale.png")
        .context("Invalid texture destination")?;
    let destinations = files
        .iter()
        .flatten()
        .map(|(name, _)| destination_for(kind, SERIES, &format!("{folder}{name}")))
        .collect::<Result<Vec<_>>>()?;
    sheet::require_new_destinations(&q.root, &destinations)?;
    require_no_pending(&q, origin, &rel)?;
    let dir = staging_directory(&q.root, &rel)?;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let (_, (_, expected)) = files
            .iter()
            .flatten()
            .find(|(name, _)| entry.file_name() == *name)
            .context("Unexpected file in texture staging")?;
        ensure!(
            entry.file_type()?.is_file()
                && entry.metadata()?.len() <= LIMIT
                && sha256_file(&entry.path())? == *expected,
            "Prepared texture staging contains changed bytes"
        );
    }
    for (name, (bytes, _)) in files.iter().flatten() {
        let path = dir.join(name);
        if !path.try_exists()? {
            write_staged(&dir, &path, bytes)?;
        }
    }
    let report = serde_json::json!({
        "manualVariant": origin, (REPORT): upscale,
        "stagedBranch": base.0, "stagedHead": base.1, "previous": null,
    });
    let verified = submission_report(&q.root, &rel, &report)?;
    let companions = serde_json::from_value::<Vec<IncludedFile>>(verified[IMPORT_FILES].clone())?;
    upscale.verify_companions(&companions)?;
    let id = q.db.insert_review_item(
        SERIES,
        None,
        kind,
        kind.owner(),
        &q.root,
        &rel,
        &report,
        false,
        "Texture and sidecars · human approval required",
        &[],
        expected,
    )?;
    pending(&q, q.db.review_item(id)?.context("Missing texture review")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::git;

    fn png(size: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(size, size, image::Rgba([25, 40, 210, 255]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn texture_approval_requires_reviewed_source_license_and_exact_sidecars() -> Result<()> {
        let tmp = crate::worktree::tests::init_repo();
        let root = tmp.path();
        let source = png(2);
        let result = png(4);
        let origin = Origin {
            source: "Assets/Beacon.png".into(),
            sha256: digest(&source),
            recipe: "Texture upscale · nearest".into(),
        };
        let license_path = root.join("Assets/Beacon.license.json");
        let original_license = br#"{"license":"CC0-1.0"}"#;
        let provenance = br#"{"generator":"studio-upscale"}"#;
        let license = br#"{"license":"CC0-1.0","derived":true}"#;
        fs::write(root.join(&origin.source), &source)?;
        fs::write(&license_path, original_license)?;
        let base = upscale_base(root)?;
        let send = || {
            stage_upscale(
                root,
                &origin,
                UpscaleDraft {
                    base: &base,
                    source_license_sha256: Some(&digest(original_license)),
                    image: (&result, &digest(&result)),
                    provenance: (provenance, &digest(provenance)),
                    license: Some((license, &digest(license))),
                },
            )
        };
        let pending = send()?;
        assert!(pending.is_upscale());
        assert_eq!(pending.plan.files.len(), 3);
        assert!(
            pending
                .plan
                .files
                .iter()
                .all(|file| !root.join(&file.destination).exists())
        );
        assert_eq!(upscale_base(root)?, base);
        assert!(send().is_err());

        fs::write(&license_path, b"changed")?;
        assert!(
            approve(root, &pending)
                .unwrap_err()
                .to_string()
                .contains("Source licence changed")
        );
        fs::write(&license_path, original_license)?;
        let staged_provenance = root.join(&pending.item.path).with_file_name(PROVENANCE);
        fs::write(&staged_provenance, b"{}")?;
        assert!(approve(root, &pending).is_err());
        fs::write(&staged_provenance, provenance)?;

        let pending = history(root, &origin.source)?
            .pending
            .context("Missing reopened texture")?;
        let metadata = root.join(format!("{}.meta", pending.plan.files[1].destination));
        fs::create_dir_all(metadata.parent().unwrap())?;
        fs::write(&metadata, b"unexpected Unity metadata")?;
        assert!(approve(root, &pending).is_err());
        fs::remove_file(&metadata)?;

        let receipt = approve(root, &pending)?;
        assert_eq!(receipt.files, 3);
        assert_eq!(receipt.commit, upscale_base(root)?.1);
        assert_eq!(
            git(root, &["rev-list", "--count", &format!("{}..HEAD", base.1)])?.trim(),
            "1"
        );
        for (name, bytes) in [
            ("upscale.png", result.as_slice()),
            (PROVENANCE, provenance),
            (LICENSE, license),
        ] {
            let dest = Path::new(&receipt.destination).with_file_name(name);
            assert_eq!(fs::read(root.join(&dest))?, bytes);
            assert_eq!(
                git(root, &["rev-parse", &format!("HEAD:{}", dest.display())])?.trim(),
                git(root, &["hash-object", dest.to_str().unwrap()])?.trim()
            );
        }
        assert_eq!(fs::read(root.join(&origin.source))?, source);
        assert_eq!(fs::read(license_path)?, original_license);
        assert!(approve(root, &pending).is_err());
        assert_eq!(approved_sources(root)?, [(origin, receipt)]);
        Ok(())
    }
}
