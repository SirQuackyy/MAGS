//! Only a saved local PCM16 asset can produce a waveform. Never start audio,
//! import a clip, traverse a symlink or fetch a missing LFS object to draw it.
use super::*;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::sync::{Arc, Weak};
use std::time::SystemTime;
use studio_core::tool_preview::Asset;
use studio_media::audio::peaks::{pcm16, Peaks};

const MAX_CLIP: u64 = 8 * 1024 * 1024;
const MAX_PREVIEW: u64 = 32 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    bytes: u64,
    modified: SystemTime,
    #[cfg(unix)]
    change: (u64, i64, i64),
}

impl Stamp {
    pub(super) fn file(meta: &fs::Metadata) -> Result<Self, &'static str> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        if !meta.is_file() || meta.len() > MAX_CLIP {
            return Err("Requires a file up to 8 MiB");
        }
        Ok(Self {
            bytes: meta.len(),
            modified: meta.modified().map_err(|_| "Unknown revision")?,
            #[cfg(unix)]
            change: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
        })
    }
}
struct Wave {
    peaks: Peaks,
    sha256: String,
}

type Status = Result<Arc<Wave>, &'static str>;
type Cache = BTreeMap<String, (Option<Stamp>, Status)>;

#[derive(Default)]
pub(super) struct Waves {
    data: Arc<Cache>,
    request: Option<Arc<()>>,
    pub(super) refresh: bool,
}

pub(super) fn stamp(root: &Path, path: &str) -> Result<Stamp, &'static str> {
    if !path.starts_with("Assets/") || !path.to_ascii_lowercase().ends_with(".wav") {
        return Err("PCM16 WAV required");
    }
    // Validate every directory before following it. A symlink to another
    // in-project file would also misrepresent the source attached to the cue.
    let mut full = root.to_owned();
    for part in path.split('/') {
        if matches!(part, "" | "." | "..") || part.contains(['\\', ':']) {
            return Err("Unsupported path");
        }
        full.push(part);
        if fs::symlink_metadata(&full)
            .map_err(|_| "Missing clip")?
            .is_symlink()
        {
            return Err("Linked clip");
        }
    }
    let meta = fs::metadata(&full).map_err(|_| "Missing clip")?;
    Stamp::file(&meta)
}

pub(super) fn bytes(root: &Path, path: &str, expected: Stamp) -> Result<Vec<u8>, &'static str> {
    let file = File::open(root.join(path)).map_err(|_| "Missing clip")?;
    if Stamp::file(&file.metadata().map_err(|_| "Missing clip")?)? != expected {
        return Err("Clip changed");
    }
    let mut bytes = Vec::with_capacity(expected.bytes as usize);
    file.take(expected.bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Unreadable clip")?;
    if bytes.len() as u64 != expected.bytes || stamp(root, path)? != expected {
        return Err("Clip changed");
    }
    if bytes.starts_with(b"version https://git-lfs.github.com/spec/v1") {
        return Err("LFS pointer");
    }
    Ok(bytes)
}

fn read(root: &Path, path: &str, expected: Stamp) -> Status {
    let bytes = bytes(root, path, expected)?;
    let peaks = pcm16(&bytes, 384).map_err(|_| "PCM16 WAV required")?;
    Ok(Arc::new(Wave {
        peaks,
        sha256: studio_core::golden::sha256_hex(&bytes),
    }))
}

fn scan(root: PathBuf, paths: Vec<String>, old: Arc<Cache>, token: Weak<()>) -> Cache {
    let mut data = Cache::new();
    let mut remaining = MAX_PREVIEW;
    for path in paths {
        if token.strong_count() == 0 {
            break;
        }
        if data.contains_key(&path) {
            continue;
        }
        let entry = match stamp(&root, &path) {
            Err(reason) => (None, Err(reason)),
            Ok(rev) if rev.bytes > remaining => (None, Err("Preview limit")),
            Ok(rev) => {
                remaining -= rev.bytes;
                let audio = match old.get(&path) {
                    Some((Some(stamp), Ok(peaks))) if *stamp == rev => Ok(peaks.clone()),
                    _ => read(&root, &path, rev),
                };
                (Some(rev), audio)
            }
        };
        data.insert(path, entry);
    }
    data
}

impl Waves {
    pub(super) fn snapshot(&self) -> Self {
        Self {
            data: self.data.clone(),
            ..Default::default()
        }
    }
    pub(super) fn status(&self, path: &str) -> Result<&Peaks, &'static str> {
        self.wave(path).map(|wave| &wave.peaks)
    }

    pub(super) fn review_asset(&self, path: &str) -> Option<Asset> {
        let wave = self.wave(path).ok()?;
        Some(Asset {
            relative: path.into(),
            sha256: wave.sha256.clone(),
        })
    }

    fn wave(&self, path: &str) -> Result<&Wave, &'static str> {
        self.data
            .get(path)
            .ok_or("Reading clip")?
            .1
            .as_deref()
            .map_err(|&reason| reason)
    }

    pub(super) fn update(&mut self, root: &Path, plan: &CutscenePlan, cx: &mut Context<StudioApp>) {
        if !self.refresh || plan.audio.is_empty() || self.request.is_some() {
            return;
        }
        self.refresh = false;
        let paths = plan.audio.iter().map(|a| a.path.clone()).collect();
        let root = root.to_owned();
        let old = self.data.clone();
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.request = Some(request);
        cx.spawn(async move |app, cx| {
            let valid = token.clone();
            let data = cx
                .background_executor()
                .spawn(async move { scan(root, paths, old, valid) })
                .await;
            let _ = app.update(cx, |s, cx| {
                let waves = &mut s.cutscene_ui.transport.waves;
                if waves
                    .request
                    .as_ref()
                    .is_some_and(|t| token.ptr_eq(&Arc::downgrade(t)))
                {
                    waves.data = Arc::new(data);
                    waves.request = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_missing_unresolved_and_linked_assets_do_not_reuse_a_waveform() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let file = "Assets/Cue.wav";
        let path = root.join(file);
        let token = Arc::new(());
        let load = |old| {
            scan(
                root.clone(),
                vec![file.to_owned(); 2],
                old,
                Arc::downgrade(&token),
            )
        };
        assert_eq!(
            load(Arc::default())[file].1.as_ref().err(),
            Some(&"Missing clip")
        );
        assert!(stamp(&root, "Assets/../Cue.wav").is_err());
        assert!(stamp(&root, "Assets/Cue.ogg").is_err());
        let pcm = studio_media::audio::PcmBuffer {
            sample_rate: 22050,
            channels: 1,
            samples: vec![0.25; 2205],
        };
        studio_media::audio::write_wav(&pcm, &path, 16).unwrap();
        let first = Arc::new(load(Arc::default()));
        assert_eq!(first.len(), 1);
        let wave = first[file].1.as_ref().unwrap();
        assert_eq!(wave.peaks.duration, 0.1);
        let loaded = Waves { data: first.clone(), ..Default::default() };
        let reviewed = loaded.review_asset(file).unwrap();
        assert_eq!(reviewed.relative, Path::new(file));
        assert_eq!(reviewed.sha256, studio_core::review::sha256_file(&path).unwrap());
        assert!(loaded.review_asset("Assets/Other.wav").is_none());
        assert!(Arc::ptr_eq(
            wave,
            load(first.clone())[file].1.as_ref().unwrap()
        ));
        #[cfg(unix)]
        {
            // A checkout can replace a file while restoring its length and timestamp.
            let old_modified = fs::metadata(&path).unwrap().modified().unwrap();
            let next = root.join("replacement.wav");
            let mut quieter = pcm.clone();
            quieter.samples.fill(0.0);
            studio_media::audio::write_wav(&quieter, &next, 16).unwrap();
            File::options()
                .write(true)
                .open(&next)
                .unwrap()
                .set_modified(old_modified)
                .unwrap();
            fs::rename(next, &path).unwrap();
            let replaced = Waves {
                data: Arc::new(load(first.clone())),
                ..Default::default()
            };
            assert_eq!(replaced.status(file).unwrap().envelope[0], 0.);
            assert_ne!(replaced.review_asset(file).unwrap().sha256, reviewed.sha256);
            assert_eq!(loaded.review_asset(file).unwrap().sha256, reviewed.sha256);
        }
        fs::write(&path, "version https://git-lfs.github.com/spec/v1\n").unwrap();
        assert_eq!(
            load(first.clone())[file].1.as_ref().err(),
            Some(&"LFS pointer")
        );
        fs::remove_file(&path).unwrap();
        #[cfg(unix)]
        {
            let link = root.join("other.wav");
            fs::write(&link, "outside Assets").unwrap();
            std::os::unix::fs::symlink(link, &path).unwrap();
            assert_eq!(
                load(first.clone())[file].1.as_ref().err(),
                Some(&"Linked clip")
            );
        }
        drop(token);
        assert!(scan(root, vec![file.to_owned()], first, Weak::new()).is_empty());
    }
}
