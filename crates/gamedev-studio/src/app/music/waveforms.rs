//! Only the selected cue is decoded. Poll revisions off the GPUI thread and
//! keep a failed decode attached to its file revision, never a loading flag.
use super::{mb, session::Pending, MusicProject, StudioApp};
use anyhow::{ensure, Result};
use gpui::Context;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

fn stamp(root: &Path, rel: &str) -> Option<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let path = studio_core::music::audio_path(root, rel, false).ok()?;
    let meta = fs::metadata(path).ok()?;
    Some(Stamp {
        length: meta.len(),
        modified: meta.modified().ok()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
    })
}

pub(super) fn bindings(
    p: &MusicProject,
    cue: Option<&str>,
) -> Option<(bool, Vec<(String, String)>)> {
    let cue = p.cue(cue?)?;
    Some((
        cue.looped,
        cue.layers
            .iter()
            .map(|l| (l.id.clone(), l.file.clone()))
            .collect(),
    ))
}

fn files(p: &MusicProject, cue: &str) -> BTreeSet<String> {
    p.cue(cue)
        .into_iter()
        .flat_map(|c| &c.layers)
        .filter(|l| !l.file.is_empty())
        .map(|l| l.file.clone())
        .collect()
}

type Revisions = BTreeMap<String, Option<Stamp>>;

pub(super) struct Playback(Revisions);

pub(super) fn load(
    root: &Path,
    project: &MusicProject,
    cue: &str,
) -> Result<(studio_media::music::MixBuffers, Playback)> {
    let paths = files(project, cue);
    let revisions = || {
        paths
            .iter()
            .map(|p| (p.clone(), stamp(root, p)))
            .collect::<Revisions>()
    };
    let before = revisions();
    let buffers = mb::load_mix(root, project, cue)?;
    ensure!(
        before == revisions(),
        "Stem changed while loading. Press Play again."
    );
    Ok((buffers, Playback(before)))
}

type Peaks = Arc<Vec<(f32, f32)>>;
type Cache = BTreeMap<String, (Option<Stamp>, Option<Peaks>)>;

#[derive(Default)]
pub(super) struct Waves {
    cue: Option<String>,
    data: Arc<Cache>,
    pending: Pending,
    due: Option<Instant>,
}

impl Playback {
    fn changed(&self, data: &Cache) -> bool {
        self.0
            .iter()
            .any(|(path, stamp)| data.get(path).map(|d| &d.0) != Some(stamp))
    }
}

impl Waves {
    pub(super) fn peaks(&self, file: &str) -> Option<&[(f32, f32)]> {
        self.data.get(file)?.1.as_deref().map(Vec::as_slice)
    }

    pub(super) fn status(&self, file: &str) -> &'static str {
        match self.data.get(file) {
            Some((None, _)) => "Missing or unsupported source",
            Some((Some(_), None)) => "Cannot decode this source",
            _ => "Reading waveform…",
        }
    }

    pub(super) fn refresh(&mut self) {
        self.due = None;
        self.pending.cancel();
    }

    pub(super) fn forget(&mut self, file: &str) {
        self.refresh();
        Arc::make_mut(&mut self.data).remove(file);
    }
}

fn collect(
    root: &Path,
    paths: BTreeSet<String>,
    prior: &Cache,
    active: impl Fn() -> bool,
) -> Option<Cache> {
    let mut data = Cache::new();
    for path in paths {
        if !active() {
            return None;
        }
        let revision = stamp(root, &path);
        if let Some(entry) = prior.get(&path).filter(|e| e.0 == revision) {
            data.insert(path, entry.clone());
            continue;
        }
        let peaks = revision.and_then(|_| mb::peaks(root, &path).ok().map(Arc::new));
        data.insert(path, (revision, peaks));
    }
    // A later clip can take time to decode. Re-check the earlier clips too.
    data.retain(|path, (seen, _)| *seen == stamp(root, path));
    Some(data)
}

#[cfg(debug_assertions)]
impl super::MusicUi {
    pub(in crate::app) fn seed_lab_peaks(&mut self, file: String, values: Vec<(f32, f32)>) {
        if self.owner.is_none() {
            Arc::make_mut(&mut self.waves.data).insert(file, (None, Some(Arc::new(values))));
        }
    }

    pub(in crate::app) fn lab_peak_count(&self) -> usize {
        self.waves
            .data
            .values()
            .filter(|(_, p)| p.is_some())
            .count()
    }
}

impl StudioApp {
    pub(super) fn music_ensure_peaks(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.music_root() else {
            return;
        };
        let ui = &mut self.music_ui;
        if ui.cue != ui.waves.cue {
            ui.waves = Waves {
                cue: ui.cue.clone(),
                ..Default::default()
            };
        }
        if ui.waves.pending.active() || ui.waves.due.is_some_and(|t| t > Instant::now()) {
            return;
        }
        let (Some(project), Some(cue)) = (&ui.project, &ui.cue) else {
            return;
        };
        let paths = files(project, cue);
        let prior = ui.waves.data.clone();
        let request = ui.waves.pending.start();
        let worker = request.clone();
        let handle = self
            .backend
            .rt
            .spawn_blocking(move || collect(&root, paths, &prior, || worker.strong_count() > 0));
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                if app.music_session().is_none() || !app.music_ui.waves.pending.finish(&request) {
                    return;
                }
                let ui = &mut app.music_ui;
                ui.waves.due = Some(Instant::now() + Duration::from_secs(2));
                let Ok(Some(data)) = result else { return };
                if ui.cue != ui.waves.cue {
                    return;
                }
                let changed = ui.playback.as_ref().is_some_and(|p| p.changed(&data));
                let repaint = *ui.waves.data != data;
                ui.waves.data = Arc::new(data);
                if changed {
                    app.music_stop();
                    app.music_say(
                        "Stem changed. Play again to hear the current mix.",
                        super::WARN,
                    );
                }
                if changed || repaint {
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
    use studio_core::music::{template, Template};
    use studio_media::{audio::write_wav, music::click_track};

    const STEM: &str = "Assets/Loop.wav";

    fn scan(root: &Path, prior: &Cache) -> Cache {
        collect(root, [STEM.to_string()].into(), prior, || true).unwrap()
    }

    #[test]
    fn source_change_retires_playback_and_replaces_failed_or_missing_peaks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Assets")).unwrap();
        let path = root.join(STEM);
        let missing = scan(root, &Cache::new());
        assert!(missing[STEM].0.is_none());
        fs::write(&path, b"not a wave").unwrap();
        let broken = scan(root, &missing);
        assert!(broken[STEM].0.is_some() && broken[STEM].1.is_none());
        write_wav(&click_track(120., 2, 24_000, 4), &path, 16).unwrap();
        let data = scan(root, &broken);
        assert!(data[STEM].1.is_some());
        let unchanged = scan(root, &data);
        assert!(Arc::ptr_eq(
            data[STEM].1.as_ref().unwrap(),
            unchanged[STEM].1.as_ref().unwrap()
        ));
        let mut project = template(Template::Action, "Lab");
        let cue = &mut project.cues[0];
        cue.layers.truncate(1);
        cue.layers[0].file = STEM.into();
        let id = cue.id.clone();
        let (_, playback) = load(root, &project, &id).unwrap();
        assert!(!playback.changed(&data));
        fs::remove_file(path).unwrap();
        let gone = scan(root, &data);
        assert!(playback.changed(&gone));
        assert!(gone[STEM].1.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn identical_length_and_modified_time_cannot_mask_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Assets")).unwrap();
        let path = root.join(STEM);
        let next = root.join("Assets/New.wav");
        fs::write(&path, b"first").unwrap();
        let prior = stamp(root, STEM).unwrap();
        fs::write(&next, b"other").unwrap();
        fs::File::options()
            .write(true)
            .open(&next)
            .unwrap()
            .set_modified(prior.modified)
            .unwrap();
        fs::rename(next, path).unwrap();
        let changed = stamp(root, STEM).unwrap();
        assert!(
            prior.length == changed.length
                && prior.modified == changed.modified
                && prior != changed
        );
    }

    #[test]
    fn invalidation_cancels_old_waveform_even_if_the_same_file_is_requested_again() {
        let mut waves = Waves::default();
        let old = waves.pending.start();
        waves.forget(STEM);
        let next = waves.pending.start();
        assert!(!waves.pending.finish(&old));
        assert!(collect(
            Path::new("."),
            [STEM.to_owned()].into(),
            &Cache::new(),
            || old.strong_count() > 0
        )
        .is_none());
        assert!(waves.pending.finish(&next));
    }

    #[test]
    fn gains_reuse_the_mix_but_reordered_layers_need_new_buffers() {
        let mut project = template(Template::Action, "Lab");
        let id = project.cues[0].id.clone();
        let bound = bindings(&project, Some(&id));
        project.cues[0].layers[0].volume_db -= 1.;
        assert_eq!(bound, bindings(&project, Some(&id)));
        project.cues[0].layers.swap(0, 1);
        assert_ne!(bound, bindings(&project, Some(&id)));
    }
}
