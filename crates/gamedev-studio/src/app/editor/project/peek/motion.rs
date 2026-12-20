use super::*;
use anyhow::Context as _;
use std::sync::Mutex;
use studio_core::{
    review::forge,
    tool_preview::{Asset, MotionLayout},
};
use studio_mesh::{contact_sheet, render::Previewer, scene};

static RENDER: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Rendering,
    Unavailable(String),
}

impl State {
    pub(super) fn status(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Rendering => Some("Rendering local motion samples…".into()),
            Self::Unavailable(message) => Some(message.clone()),
        }
    }
}

impl Peek {
    pub(super) fn motion_tool(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<Div>> {
        if !matches!(self.preview, Some(Preview::Media(_, AssetKind::Model, _)))
            || matches!(self.motion, State::Rendering)
        {
            return None;
        }
        self.tool_link(
            editor,
            "project-preview-motion",
            "Preview motion beside Scene ↗",
            "Inspect poses from a private snapshot of this GLB",
            cx,
            |app, root, source, _, cx| app.preview_project_motion(root, source, cx),
        )
    }
}

impl StudioApp {
    fn preview_project_motion(&mut self, root: &Path, source: &Path, cx: &mut Context<Self>) {
        let Some(scope) = outputs::OutputScope::capture(self) else {
            return;
        };
        let Some(peek) = self.editor.project.peek.as_mut() else {
            return;
        };
        let Some(Preview::Media(snapshot, AssetKind::Model, expected)) = &peek.preview else {
            return;
        };
        if matches!(peek.motion, State::Rendering) {
            return;
        }
        let snapshot = snapshot.clone();
        let expected = expected.clone();
        let notes = peek.motion_notes.for_model(expected.clone());
        let token = Arc::downgrade(&peek.request);
        let source = source.to_owned();
        let root = root.to_owned();
        let origin = self.tab;
        peek.motion = State::Rendering;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker = token.clone();
            let source_root = root.clone();
            let relative = source.clone();
            let result = cx.background_executor().spawn(async move {
                let active = || worker.strong_count() > 0;
                let result = render(snapshot.path(), &relative, active)?;
                ensure!(active(), "Selection changed");
                verify_source(&source_root, &relative, &expected)?;
                Ok::<_, anyhow::Error>(result)
            }).await;
            let _ = this.update(cx, |app, cx| {
                let current = scope.current(app)
                    && app.tab == origin
                    && app.editor_visible()
                    && app.editor_unobstructed()
                    && app.editor.link.as_ref().is_some_and(|link| link.root == root);
                let same_file = current
                    && app.editor.project.current_tool_selection(&root, &token) == Some(&source);
                let Some(peek) = app.editor.project.peek.as_mut().filter(|peek| peek.current(&token)) else {
                    return;
                };
                peek.motion = State::Idle;
                if current {
                    match result {
                        Ok((files, sheets)) if same_file => {
                            app.inspect_project_motion(files, sheets, notes, cx);
                        }
                        Err(error) if same_file => peek.motion = State::Unavailable(error.to_string()),
                        _ => peek.motion = State::Unavailable(
                            "Model or selection changed. Refresh Project and select the file again.".into(),
                        ),
                    }
                }
                cx.notify();
            });
        }).detach();
    }
}

fn verify_source(root: &Path, relative: &Path, expected: &str) -> Result<()> {
    let message = "Model changed during preview. Refresh Project and select it again.";
    let path = outputs::project_path(root, relative).context(message)?;
    let file = std::fs::File::open(path).context(message)?;
    let mut bytes = Vec::new();
    file.take(forge::LIMIT + 1)
        .read_to_end(&mut bytes)
        .context(message)?;
    ensure!(
        bytes.len() as u64 <= forge::LIMIT && forge::digest(&bytes) == expected,
        "{message}"
    );
    Ok(())
}

type Sheets = Vec<(Asset, MotionLayout)>;

fn render(
    snapshot: &Path,
    source: &Path,
    active: impl Fn() -> bool,
) -> Result<(tempfile::TempDir, Sheets)> {
    let _render = RENDER
        .try_lock()
        .ok()
        .context("Another motion preview is rendering. Try again when it finishes.")?;
    ensure!(active(), "Selection changed");
    let mut model = scene::load_scene(snapshot)
        .context("This model could not be opened for motion preview.")?;
    ensure!(
        model.clips.len() <= 8,
        "Motion preview supports up to eight clips per GLB."
    );
    ensure!(
        model.triangle_count() <= 200_000,
        "Motion preview supports up to 200,000 triangles."
    );
    // The snapshot has a random filename. Display the selected asset name.
    model.path = source.file_name().unwrap_or_default().into();
    let scratch = tempfile::Builder::new()
        .prefix("mags-project-motion-")
        .tempdir()
        .context("Could not allocate private preview storage.")?;
    let options = contact_sheet::ContactSheetOptions {
        prefer_gpu: false,
        ..Default::default()
    };
    let report = contact_sheet::render_contact_sheets_for_scene(
        &model,
        &mut Previewer::new(false),
        scratch.path(),
        &options,
    )
    .context("Could not render motion samples for this GLB.")?;
    let mut sheets = Vec::new();
    for sheet in report.sheets {
        ensure!(active(), "Selection changed");
        let relative = sheet
            .png_path
            .file_name()
            .context("Invalid motion sheet name.")?
            .into();
        let bytes =
            std::fs::read(&sheet.png_path).context("Could not read the private motion sheet.")?;
        let layout = MotionLayout {
            clip: sheet.clip,
            angles: sheet.angle_names,
            times_s: sheet.frame_times_s,
            cell_width: sheet.cell_width,
            cell_height: sheet.cell_height,
            header_height: contact_sheet::HEADER_HEIGHT,
        };
        ensure!(
            layout.extent() == Some((sheet.width, sheet.height)),
            "Invalid model motion layout."
        );
        sheets.push((
            Asset {
                relative,
                sha256: forge::digest(&bytes),
            },
            layout,
        ));
    }
    Ok((scratch, sheets))
}
