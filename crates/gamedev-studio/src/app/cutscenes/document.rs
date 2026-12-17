//! A script name is a Unity lookup key, not a document identity. UI callbacks
//! carry the exact saved revision they were drawn for.
use super::*;
use anyhow::{ensure, Context as _, Result};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use transport::trim::source;

#[derive(PartialEq, Eq)]
pub(super) struct Revision {
    pub root: PathBuf,
    canonical: PathBuf,
    pub rel: String,
    pub bytes: Arc<str>,
}

impl Revision {
    pub(super) fn read(root: &Path, entry: &ScriptEntry) -> Result<Self> {
        let canonical = root.canonicalize()?;
        let bytes = source::read(&canonical, &entry.path)?;
        ensure!(
            cutscene::parse(&bytes).ok() == entry.script,
            "Script changed during refresh."
        );
        Ok(Self {
            root: root.to_owned(),
            canonical,
            rel: entry.path.clone(),
            bytes,
        })
    }

    pub(super) fn matches_disk(&self) -> bool {
        self.root
            .canonicalize()
            .ok()
            .filter(|root| root == &self.canonical)
            .and_then(|root| source::read(&root, &self.rel).ok())
            .as_deref()
            == Some(&*self.bytes)
    }

    pub(super) fn save(&self, root: &Path, text: &str) -> Result<()> {
        ensure!(
            root == self.root && root.canonicalize()? == self.canonical,
            "Project changed. Your draft was kept."
        );
        source::save(&self.canonical, &self.rel, &self.bytes, text)
    }

    pub(super) fn reviewed(&self, name: &str) -> Result<cutscene::ReviewedCutscene> {
        ensure!(
            self.matches_disk(),
            "Script changed. Refresh before continuing."
        );
        cutscene::ReviewedCutscene::new(&self.canonical, &self.rel, self.bytes.clone(), name)
    }

    pub(super) fn checked_script(&self, name: &str) -> Result<CutsceneScript> {
        // Unity resolves names or stems. Reject collisions before submitting
        // a command rather than allowing the first matching file to win.
        ensure!(
            self.matches_disk(),
            "Script changed. Refresh before continuing."
        );
        let list = cutscene::list(&self.root);
        let mut candidates = list.iter().filter(|e| {
            e.name == name || Path::new(&e.path).file_stem().is_some_and(|s| s == name)
        });
        let current = candidates.next().context("Script no longer exists.")?;
        ensure!(
            current.path == self.rel && candidates.next().is_none(),
            "This script name is ambiguous. Use a unique script name and file stem."
        );
        ensure!(
            current.problems.is_empty() && self.matches_disk(),
            "Fix or refresh the saved script first."
        );
        let script = cutscene::parse(&self.bytes)?;
        ensure!(
            current.script.as_ref() == Some(&script),
            "Script changed. Refresh before continuing."
        );
        Ok(script)
    }
}

pub(super) struct Editor {
    pub base: Arc<Revision>,
    pub field: Entity<TextInput>,
}

impl Editor {
    pub(super) fn dirty(&self, cx: &gpui::App) -> bool {
        self.field.read(cx).text.as_str() != &*self.base.bytes
    }
}

#[derive(Default)]
pub(super) struct Retained {
    editors: BTreeMap<(PathBuf, String), Editor>,
    animator: BTreeMap<(PathBuf, String), animator::Draft>,
    trims: BTreeMap<PathBuf, (String, transport::Transport)>,
    jobs: BTreeMap<PathBuf, (&'static str, Arc<()>)>,
}

impl Retained {
    pub(super) fn start(&mut self, root: &Path, label: &'static str) -> Option<Weak<()>> {
        if self.jobs.contains_key(root) {
            return None;
        }
        let id = Arc::new(());
        let receipt = Arc::downgrade(&id);
        self.jobs.insert(root.to_owned(), (label, id));
        Some(receipt)
    }

    pub(super) fn finish(&mut self, root: &Path, id: &Weak<()>) -> bool {
        if self
            .jobs
            .get(root)
            .is_some_and(|(_, job)| id.ptr_eq(&Arc::downgrade(job)))
        {
            self.jobs.remove(root);
            return true;
        }
        false
    }

    pub(super) fn busy(&self, root: Option<&Path>) -> Option<&'static str> {
        self.jobs.get(root?).map(|(label, _)| *label)
    }
}

impl CutsceneUi {
    pub(super) fn same_engine(&self, active: Option<&Arc<Studio>>) -> bool {
        match (&self.owner, active) {
            (Some(owner), Some(active)) => owner.ptr_eq(&Arc::downgrade(active)),
            (None, None) => true,
            _ => false,
        }
    }

    fn park_editor(&mut self, cx: &gpui::App) {
        if let Some(ed) = self.editor.take() {
            let key = (ed.base.root.clone(), ed.base.rel.clone());
            if let Some(draft) = self.animator_link.take() {
                self.retained.animator.insert(key.clone(), draft);
                self.retained.editors.insert(key, ed);
            } else if ed.dirty(cx) {
                self.retained.editors.insert(key, ed);
            }
        }
    }

    pub(super) fn switch_project(
        &mut self,
        root: Option<PathBuf>,
        active: Option<&Arc<Studio>>,
        cx: &gpui::App,
    ) {
        self.park_editor(cx);
        if let (Some(old), Some(path), Some(trim)) = (
            &self.loaded_root,
            &self.selected,
            self.transport.park_trim(),
        ) {
            self.retained
                .trims
                .insert(old.clone(), (path.clone(), trim));
        }
        let mut retained = std::mem::take(&mut self.retained);
        let trim = root.as_ref().and_then(|p| retained.trims.remove(p));
        *self = Self {
            busy: retained.busy(root.as_deref()),
            loaded_root: root,
            owner: active.map(Arc::downgrade),
            retained,
            ..Default::default()
        };
        if let Some((path, transport)) = trim {
            self.selected = Some(path);
            self.transport = transport;
        }
    }

    pub(super) fn install_revision(&mut self, next: Option<Revision>, cx: &gpui::App) {
        if next.as_ref() == self.revision.as_deref() {
            return;
        }
        self.park_editor(cx);
        self.epoch = Arc::new(());
        self.revision = next.map(Arc::new);
        self.sheet = None;
        self.last_build = None;
        self.message = None;
    }

    pub(super) fn editor_for_revision(
        &mut self,
        cx: &mut Context<StudioApp>,
    ) -> Option<Entity<TextInput>> {
        let base = self.revision.clone()?;
        let key = (base.root.clone(), base.rel.clone());
        if self.editor.is_none() {
            self.editor = Some(self.retained.editors.remove(&key).unwrap_or_else(|| {
                let field = cx.new(|cx| {
                    let mut t =
                        TextInput::new(cx, "TOML shot list (Shift+Enter for a new line)", true);
                    t.text = base.bytes.to_string();
                    t
                });
                Editor {
                    field,
                    base: base.clone(),
                }
            }));
            if let Some(mut draft) = self.retained.animator.remove(&key) {
                draft.restore(&base, self.editor.as_ref()?);
                self.animator_link = Some(draft);
            }
        }
        Some(self.editor.as_ref()?.field.clone())
    }

    pub(super) fn current(&self, expected: &Arc<Revision>) -> bool {
        self.loaded_root.as_ref() == Some(&expected.root)
            && self.selected.as_ref() == Some(&expected.rel)
            && self
                .revision
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, expected))
    }
}

impl StudioApp {
    pub(super) fn cutscene_owner(&self) -> Option<Arc<Studio>> {
        let s = self.backend.studio()?;
        let ui = &self.cutscene_ui;
        (ui.same_engine(Some(&s))
            && ui.loaded_root.as_ref() == Some(&s.paths.root)
            && self.output_root().as_ref() == Some(&s.paths.root))
        .then_some(s)
    }

    pub(super) fn cutscene_action(&self, revision: &Arc<Revision>) -> Option<Arc<Studio>> {
        let ui = &self.cutscene_ui;
        if self.tab != crate::app::Tab::Cutscenes
            || self.palette_open
            || ui.transport.trim_active()
            || ui.busy.is_some()
            || !ui.current(revision)
        {
            return None;
        }
        self.cutscene_owner()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Build,
    Contact,
    Storyboard,
}

impl StudioApp {
    pub(super) fn cutscene_panel(&self, epoch: &Arc<()>) -> bool {
        let ui = &self.cutscene_ui;
        self.tab == crate::app::Tab::Cutscenes
            && !self.palette_open
            && !ui.transport.trim_active()
            && Arc::ptr_eq(epoch, &ui.epoch)
            && ui.loaded_root == self.output_root()
            && ui.same_engine(self.backend.studio().as_ref())
    }
}

// Only create direct local directories. Checking each existing component first
// avoids creating children through a link before rejecting the final path.
fn folder(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = root.canonicalize()?;
    for component in relative.components() {
        ensure!(
            matches!(component, std::path::Component::Normal(_)),
            "Invalid cutscene output path."
        );
        path.push(component);
        match path.symlink_metadata() {
            Ok(m) => ensure!(
                m.is_dir() && !m.is_symlink(),
                "Choose an unlinked project folder."
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&path)?,
            Err(e) => return Err(e.into()),
        }
        ensure!(path.canonicalize()? == path, "Cutscene directory changed.");
    }
    Ok(path)
}

pub(super) fn create(root: &Path, template: &str) -> Result<String> {
    use std::io::Write;
    let dir = folder(root, Path::new("Design/cutscenes"))?;
    for i in 1..1000 {
        let name = format!("cutscene-{i}");
        let rel = cutscene::script_rel(&name);
        let path = dir.join(format!("{name}.toml"));
        if path.symlink_metadata().is_ok()
            || dir.join(format!("{name}.md")).symlink_metadata().is_ok()
        {
            continue;
        }
        let mut pending = tempfile::NamedTempFile::new_in(&dir)?;
        pending.write_all(template.replace("NAME", &name).as_bytes())?;
        match pending.persist_noclobber(path) {
            Ok(_) => return Ok(rel),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("No unused cutscene file name remains.")
}

/// Keep the individual renders with the sheet. Unity's mailbox is transient
/// and may clean up its own PNGs while the designer is comparing shots.
pub(super) struct CameraReview {
    _dir: tempfile::TempDir,
    pub sheet: PathBuf,
    pub frames: Vec<PathBuf>,
}

impl CameraReview {
    pub fn files(&self, expected: &Path, index: usize) -> Option<Vec<PathBuf>> {
        if self.sheet != expected || index >= self.frames.len() || !self.sheet.is_file() {
            return None;
        }
        let mut files = self.frames.clone();
        files.push(self.sheet.clone());
        Some(files)
    }
}

pub(super) fn compose(root: &Path, frames: &[PathBuf]) -> Result<CameraReview> {
    ensure!(
        (1..=cutscene::MAX_SHOTS).contains(&frames.len()),
        "Invalid camera sample count."
    );
    let owner = root.canonicalize()?;
    let shots = owner.join("Library/AgentBridge/shots");
    let parent = folder(&owner, Path::new(".gamedev-studio/cutscenes"))?;
    let dir = tempfile::Builder::new()
        .prefix("contact-")
        .tempdir_in(parent)?;
    let mut copies = Vec::with_capacity(frames.len());
    for (index, path) in frames.iter().enumerate() {
        ensure!(
            path.is_file()
                && !path.is_symlink()
                && path.canonicalize()?.parent() == Some(shots.as_path()),
            "Camera frame is not from this project's AgentBridge."
        );
        let copy = dir.path().join(format!("Shot-{:02}.png", index + 1));
        std::fs::copy(path, &copy)?;
        copies.push(copy);
    }
    let sheet = dir.path().join("Contact-sheet.png");
    studio_media::contact_sheet::compose_verified(&copies, 4, 1600, &sheet)?;
    Ok(CameraReview {
        _dir: dir,
        sheet,
        frames: copies,
    })
}

impl CutsceneUi {
    pub(super) fn retire_preview(&mut self, action: Action) {
        // Retire prior results before dispatch. Even an unsuccessful build
        // can have changed the scene if its reply was lost.
        if matches!(action, Action::Build | Action::Contact) {
            self.sheet = None;
        }
        if matches!(action, Action::Build) {
            self.last_build = None;
        }
    }
}

pub(super) fn board_target(root: &Path, path: &Path) -> Result<PathBuf> {
    let rel = path.strip_prefix(root)?;
    let dir = folder(root, rel.parent().context("Missing storyboard folder.")?)?;
    let target = dir.join(rel.file_name().context("Missing storyboard file name.")?);
    ensure!(
        target
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
        "Storyboard output must be a PNG inside the project."
    );
    for item in [&target, &target.with_extension("png.json")] {
        ensure!(
            item.symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "Storyboard or its metadata already exists. Refresh before generating."
        );
    }
    Ok(target)
}

pub(super) fn publish_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut pending =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing storyboard folder.")?)?;
    pending.write_all(bytes)?;
    pending.persist_noclobber(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn script(dir: &Path) -> Revision {
        let rel = create(dir, TEMPLATE).unwrap();
        let entry = cutscene::list(dir)
            .into_iter()
            .find(|e| e.path == rel)
            .unwrap();
        Revision::read(dir, &entry).unwrap()
    }

    #[test]
    fn save_binds_the_original_root_and_exact_bytes_including_comments() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let original = script(a.path());
        let other = script(b.path());
        let target = a.path().join(&original.rel);
        let text = format!("{}\n# local draft\n", original.bytes);
        assert!(original.save(b.path(), &text).is_err());
        assert!(other.matches_disk());
        let held = fs::File::open(&target).unwrap();
        held.try_lock().unwrap();
        assert!(original.save(a.path(), &text).is_err());
        held.unlock().unwrap();
        let outside = format!("{}\n# another worker\n", original.bytes);
        fs::write(&target, &outside).unwrap();
        assert!(!original.matches_disk());
        assert!(original.save(a.path(), &text).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), outside);
        let current = Revision::read(a.path(), &cutscene::list(a.path())[0]).unwrap();
        current.save(a.path(), &text).unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), text);
    }

    #[test]
    fn same_path_reentry_and_changed_selection_reject_the_previous_action() {
        let d = tempfile::tempdir().unwrap();
        let before = Arc::new(script(d.path()));
        let mut ui = CutsceneUi {
            selected: Some(before.rel.clone()),
            loaded_root: Some(before.root.clone()),
            revision: Some(before.clone()),
            ..Default::default()
        };
        assert!(ui.current(&before));
        ui.selected = Some("Design/cutscenes/different.toml".into());
        assert!(!ui.current(&before));
        ui.selected = Some(before.rel.clone());
        let after = Arc::new(Revision::read(d.path(), &cutscene::list(d.path())[0]).unwrap());
        ui.revision = Some(after.clone());
        assert!(!ui.current(&before));
        assert!(ui.current(&after));
    }

    #[test]
    fn older_jobs_cannot_clear_another_project_or_a_later_request() {
        let mut jobs = Retained::default();
        let (a, b) = (Path::new("A"), Path::new("B"));
        let first = jobs.start(a, "building").unwrap();
        assert!(jobs.start(a, "duplicate").is_none());
        let second = jobs.start(b, "rendering").unwrap();
        assert!(!jobs.finish(b, &first));
        assert!(jobs.finish(a, &first));
        assert_eq!(jobs.busy(Some(b)), Some("rendering"));
        let next = jobs.start(a, "storyboard").unwrap();
        assert!(!jobs.finish(a, &first));
        assert_eq!(jobs.busy(Some(a)), Some("storyboard"));
        assert!(jobs.finish(b, &second));
        assert!(jobs.finish(a, &next));
    }

    #[test]
    fn lookup_rejects_ambiguous_unity_names_and_changed_sources() {
        let d = tempfile::tempdir().unwrap();
        let entry = script(d.path());
        assert!(entry.checked_script("cutscene-1").is_ok());
        assert!(entry.reviewed("cutscene-1").is_ok());
        assert!(entry.reviewed("unrelated").is_err());
        let twin = d.path().join("Design/cutscenes/cutscene-1.md");
        fs::write(&twin, entry.bytes.as_bytes()).unwrap();
        assert!(entry.checked_script("cutscene-1").is_err());
        assert!(entry.reviewed("cutscene-1").is_err());
        fs::remove_file(twin).unwrap();
        fs::write(
            d.path().join(&entry.rel),
            format!("{}\n# new\n", entry.bytes),
        )
        .unwrap();
        assert!(entry.checked_script("cutscene-1").is_err());
        assert!(entry.reviewed("cutscene-1").is_err());
    }

    #[test]
    fn camera_review_uses_ordered_copies_and_retires_stale_results() {
        let d = tempfile::tempdir().unwrap();
        let shots = d.path().join("Library/AgentBridge/shots");
        fs::create_dir_all(&shots).unwrap();
        let files = [shots.join("a.png"), shots.join("b.png")];
        for (i, file) in files.iter().enumerate() {
            image::RgbImage::from_pixel(64, 36, image::Rgb([i as u8, 16, 255]))
                .save(file)
                .unwrap();
        }
        let review = compose(d.path(), &files).unwrap();
        let sheet = review.sheet.clone();
        let ordered = review.files(&sheet, 1).unwrap();
        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered[2], sheet);
        assert!(review.files(&files[0], 0).is_none());
        assert!(review.files(&sheet, 2).is_none());
        fs::write(&files[1], b"retired").unwrap();
        assert_eq!(
            image::open(&ordered[1])
                .unwrap()
                .to_rgb8()
                .get_pixel(0, 0)
                .0,
            [1, 16, 255]
        );
        assert!(compose(d.path(), &files).is_err());
        let mut ui = CutsceneUi {
            sheet: Some(review),
            last_build: Some(Value::Bool(true)),
            ..Default::default()
        };
        ui.retire_preview(Action::Storyboard);
        assert!(sheet.is_file());
        ui.retire_preview(Action::Contact);
        assert!(ui.sheet.is_none() && ui.last_build.is_some());
        assert!(ordered.iter().all(|p| !p.exists()));
        assert_eq!(fs::read(&files[1]).unwrap(), b"retired");
        ui.retire_preview(Action::Build);
        assert!(ui.last_build.is_none());
    }

    #[test]
    fn created_scripts_and_boards_do_not_replace_a_concurrent_winner() {
        let d = tempfile::tempdir().unwrap();
        let first = script(d.path());
        let second = script(d.path());
        assert_ne!(first.rel, second.rel);
        assert!(first.matches_disk());
        let board = d.path().join("Design/cutscenes/first/storyboard/a.png");
        let target = board_target(d.path(), &board).unwrap();
        fs::write(&target, b"another worker").unwrap();
        assert!(publish_new(&target, b"new").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"another worker");
        assert!(board_target(d.path(), &board).is_err());
        assert!(compose(d.path(), &[target]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn linked_script_or_output_folder_cannot_redirect_a_write() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let entry = script(d.path());
        let outside = other.path().join("other.toml");
        fs::rename(d.path().join(&entry.rel), &outside).unwrap();
        symlink(&outside, d.path().join(&entry.rel)).unwrap();
        assert!(entry.save(d.path(), "replacement").is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), &*entry.bytes);
        symlink(other.path(), d.path().join("boards")).unwrap();
        assert!(board_target(d.path(), &d.path().join("boards/sub/a.png")).is_err());
        assert!(!other.path().join("sub").exists());
    }
}
