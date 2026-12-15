//! Share only the selected, reviewed library item with the active project's readers.
//! These copies live outside Assets and require an explicit import to affect the game.
use crate::workspace::{SharedAsset, SharedKit};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Offer {
    pub root: PathBuf,
    pub title: String,
    pub destination: String,
    pub attribution: String,
    pub bytes: u64,
    source: PathBuf,
    manifest: String,
    encoded: Vec<u8>,
    entries: BTreeMap<String, String>,
}
fn component(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split(['.', '-', '_']).next().unwrap_or_default();
    !name.is_empty()
        && name.len() <= 180
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        && !matches!(
            stem,
            "library"
                | "logs"
                | "temp"
                | "usersettings"
                | "obj"
                | "bin"
                | "auth"
                | "private"
                | "key"
                | "keys"
                | "con"
                | "prn"
                | "aux"
                | "nul"
        )
        && ![
            "node_modules",
            "access_token",
            "access-token",
            "id_rsa",
            "id_ed25519",
            "secret",
            "credential",
            "google-services.json",
            "local.settings.json",
            "googleservice-info.plist",
        ]
        .iter()
        .any(|s| lower.contains(s))
        && !(stem.len() == 4
            && (stem.starts_with("lpt") || stem.starts_with("com"))
            && stem.ends_with(|x: char| x.is_ascii_digit()))
}
fn check_id(id: &str, max: usize) -> Result<()> {
    ensure!(
        component(id)
            && id.len() <= max
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "Choose a portable library ID."
    );
    Ok(())
}
fn directory(root: &Path, rel: &str, create: bool) -> Result<PathBuf> {
    let mut d = root.to_path_buf();
    ensure!(
        fs::symlink_metadata(root)?.is_dir(),
        "Choose a local folder without links."
    );
    for part in rel.split('/') {
        ensure!(component(part), "That folder cannot be shared.");
        d.push(part);
        if create && !d.try_exists()? {
            fs::create_dir(&d)?;
        }
        ensure!(
            fs::symlink_metadata(&d)?.is_dir(),
            "A library folder is linked or missing."
        );
    }
    Ok(d)
}
fn fingerprint(root: &Path, file: &str) -> Result<(u64, String)> {
    let path = if let Some((folder, name)) = file.rsplit_once('/') {
        directory(root, folder, false)?.join(name)
    } else {
        root.join(file)
    };
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && meta.len() <= 268435456,
        "Choose regular files up to 256 MiB each."
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "Linked files cannot be shared.");
    }
    let mut h = Sha256::new();
    let mut reader = fs::File::open(&path)?;
    let mut buffer = vec![0u8; 131072];
    let mut len = 0u64;
    loop {
        let count = io::Read::read(&mut reader, &mut buffer)?;
        if count == 0 {
            break;
        }
        len += count as u64;
        ensure!(len <= meta.len(), "A file grew while reading.");
        h.update(&buffer[..count]);
    }
    ensure!(len == meta.len(), "A file changed while reading.");
    Ok((
        len,
        h.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    ))
}
fn collect(root: &Path, files: &[String], kit: bool) -> Result<(u64, BTreeMap<String, String>)> {
    ensure!(
        !files.is_empty() && files.len() <= if kit { 500 } else { 33 },
        "This library entry has an unsupported file count."
    );
    let mut bytes = 0u64;
    let mut names = BTreeSet::new();
    let mut digests = BTreeMap::new();
    for file in files {
        let ext = file
            .rsplit_once('.')
            .context("A library file has no extension.")?
            .1
            .to_ascii_lowercase();
        let allowed = if kit {
            "cs asmdef asmref uxml uss md txt json shader hlsl cginc inputactions"
        } else {
            "glb gltf obj fbx dae blend mtl usd usdz usdc usda stl abc bvh vrm efkefc efk wav mp3 aif aiff ogg flac m4a mid midi opus aac mp4 mov webm png jpg jpeg gif webp bmp psd psb ase aseprite tiff tif tga svg hdr exr dds ktx ktx2 avif heic atlas txt json bytes bin"
        };
        ensure!(
            file.len() <= 250
                && file.split('/').count() <= if kit { 9 } else { 1 }
                && file.split('/').all(component)
                && allowed.split_whitespace().any(|e| e == ext)
                && !file.eq_ignore_ascii_case("asset.json")
                && names.insert(file.to_lowercase()),
            "Review the unsupported or duplicate file {file}."
        );
        let (n, hash) = fingerprint(root, file)?;
        bytes += n;
        ensure!(bytes <= 536870912, "Choose a library entry up to 512 MiB.");
        digests.insert(file.clone(), hash);
    }
    Ok((bytes, digests))
}
impl Offer {
    pub fn files(&self) -> impl Iterator<Item = &String> {
        self.entries.keys()
    }
    pub fn asset(root: &Path, lib: &Path, mut item: SharedAsset) -> Result<Self> {
        check_id(&item.id, 64)?;
        ensure!(
            component(&item.name)
                && !item.provenance.license.trim().is_empty()
                && item.tags.len() <= 64
                && item.tags.iter().all(|x| x.len() <= 128),
            "Check this asset's name, tags and license."
        );
        let source = directory(
            lib,
            &format!("{}/{}", item.kind.staging_dir(), item.id),
            false,
        )?;
        let (bytes, entries) = collect(&source, &item.files, false)?;
        ensure!(
            entries == item.provenance.sha256,
            "These files changed since promotion. Promote the new version before sharing."
        );
        item.provenance.source_project = "Project library".to_owned();
        item.provenance.source_path.clear();
        item.provenance.notes.clear();
        let attribution = format!(
            "{} · {} · {}",
            item.provenance.license, item.provenance.origin, item.provenance.credit
        );
        let encoded = serde_json::to_vec_pretty(&item)?;
        ensure!(encoded.len() <= 262144, "Asset metadata is too large.");
        Ok(Self {
            root: root.to_owned(),
            title: item.name,
            destination: format!("Art/StudioLibrary/Assets/{}", item.id),
            source,
            bytes,
            entries,
            encoded,
            manifest: "asset.json".into(),
            attribution,
        })
    }
    pub fn kit(root: &Path, kits: &Path, mut item: SharedKit) -> Result<Self> {
        check_id(&item.id, 48)?;
        let source = directory(kits, &format!("{}/files", item.id), false)?;
        let (bytes, hashes) = collect(&source, &item.files, true)?;
        item.source_project = "Project library".to_owned();
        item.source_folder.clear();
        let mut meta = serde_json::to_value(&item)?;
        meta["sha256"] = serde_json::to_value(&hashes)?;
        let encoded = serde_json::to_vec_pretty(&meta)?;
        ensure!(encoded.len() <= 262144, "Kit metadata is too large.");
        let entries = hashes
            .into_iter()
            .map(|(file, hash)| (format!("files/{file}"), hash))
            .collect();
        Ok(Self {
            root: root.to_owned(),
            title: item.title,
            destination: format!("Art/StudioLibrary/Kits/{}", item.id),
            source,
            bytes,
            entries,
            encoded,
            manifest: "kit.json".into(),
            attribution: item.description,
        })
    }
    pub fn publish(&self, active: &Path) -> Result<()> {
        ensure!(
            active == self.root,
            "The active project changed. Review again."
        );
        let (rel, id) = self
            .destination
            .rsplit_once('/')
            .context("Library destination is invalid.")?;
        let parent = directory(active, rel, true)?;
        let dest = parent.join(id);
        ensure!(
            !dest.try_exists()?,
            "This item already exists in the project. Use a new ID for a different version."
        );
        let tmp = parent.join(format!(".mags-share-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&tmp)?;
        let result = (|| -> Result<()> {
            for (file, expected) in &self.entries {
                let name = if self.manifest == "kit.json" {
                    file.strip_prefix("files/").unwrap()
                } else {
                    file
                };
                ensure!(
                    &fingerprint(&self.source, name)?.1 == expected,
                    "A library file changed. Review it again."
                );
                let dst = tmp.join(file);
                fs::create_dir_all(dst.parent().unwrap())?;
                fs::copy(self.source.join(name), &dst)?;
                ensure!(
                    &fingerprint(&tmp, file)?.1 == expected,
                    "A library copy did not verify."
                );
            }
            fs::write(tmp.join(&self.manifest), &self.encoded)?;
            ensure!(!dest.try_exists()?, "This item has already been shared.");
            fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blueprint::AssetKind, workspace};
    #[test]
    fn explicit_item_roundtrip_and_edited_file_protection() {
        let source = tempfile::tempdir().unwrap();
        let art = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        fs::write(source.path().join("Gem.png"), b"png").unwrap();
        fs::write(source.path().join("Gem_Normal.png"), b"map").unwrap();
        let asset = workspace::promote(
            art.path(),
            source.path(),
            "Gem.png",
            AssetKind::Sprite,
            &[],
            "private review",
        )
        .unwrap();
        let offer = Offer::asset(target.path(), art.path(), asset.clone()).unwrap();
        assert_eq!(offer.entries.len(), 2);
        assert!(offer.publish(source.path()).is_err());
        offer.publish(target.path()).unwrap();
        assert!(offer.publish(target.path()).is_err());
        let manifest = target.path().join(&offer.destination).join("asset.json");
        let meta: SharedAsset = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        assert!(meta.provenance.notes.is_empty() && meta.provenance.source_path.is_empty());
        assert_eq!(meta.provenance.sha256, asset.provenance.sha256);
        fs::write(offer.source.join("Gem.png"), b"changed").unwrap();
        assert!(Offer::asset(target.path(), art.path(), asset).is_err());
    }
    #[test]
    fn changed_kits_unsafe_names_and_collisions_are_rejected() {
        let kits = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let source = kits.path().join("tools/files/Part");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("Counter.cs"), b"class Counter {}").unwrap();
        let mut kit = SharedKit {
            id: "tools".into(),
            title: "Counter".into(),
            description: String::new(),
            source_project: "From".into(),
            source_folder: "old".into(),
            files: vec!["Part/Counter.cs".into()],
            exported_ms: 1,
        };
        let before = Offer::kit(target.path(), kits.path(), kit.clone()).unwrap();
        fs::write(source.join("Counter.cs"), b"class Other {}").unwrap();
        assert!(before.publish(target.path()).is_err());
        assert!(!target.path().join(&before.destination).exists());
        let fresh = Offer::kit(target.path(), kits.path(), kit.clone()).unwrap();
        fresh.publish(target.path()).unwrap();
        let data: serde_json::Value = serde_json::from_slice(
            &fs::read(target.path().join(&fresh.destination).join("kit.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            data["sha256"]["Part/Counter.cs"].as_str().unwrap().len(),
            64
        );
        for p in [
            "../outside.cs",
            "Part/.hidden.cs",
            "Part/credentials.json",
            "Part/Key.pem",
            "file.env",
            "a\\b.cs",
        ] {
            kit.files = vec![p.into()];
            assert!(Offer::kit(target.path(), kits.path(), kit.clone()).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn directory_links_cannot_redirect_export() {
        let src = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let base = src.path().join("ui-kit/files");
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("Panel.uss"), b"#panel").unwrap();
        let item = SharedKit {
            id: "ui-kit".into(),
            title: "UI".into(),
            description: String::new(),
            source_project: "From".into(),
            source_folder: "".into(),
            files: vec!["Panel.uss".into()],
            exported_ms: 1,
        };
        let offer = Offer::kit(target.path(), src.path(), item).unwrap();
        std::os::unix::fs::symlink(outside.path(), target.path().join("Art")).unwrap();
        assert!(offer.publish(target.path()).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
