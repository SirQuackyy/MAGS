use super::*;
use anyhow::Context as _;
use tokio::sync::Mutex;
use studio_core::{
    review::forge,
    tool_preview::{Asset, MotionLayout},
};
use studio_mesh::{contact_sheet, render::Previewer, scene};

static RENDER: Mutex<()> = Mutex::const_new(());

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Rendering(Arc<()>),
    Unavailable(String),
}

impl State {
    fn rendering(&self, token: &std::sync::Weak<()>) -> bool {
        matches!(self, Self::Rendering(active) if token.ptr_eq(&Arc::downgrade(active)))
    }

    pub(super) fn status(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Rendering(_) => Some("Rendering local motion samples…".into()),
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
        if let State::Rendering(render) = &self.motion {
            let render = Arc::downgrade(render);
            return self.tool_link(
                editor,
                "project-cancel-motion",
                "Cancel motion preview",
                "Stop sampling this model and discard the unfinished preview",
                cx,
                move |app, _, _, _, cx| {
                    if let Some(peek) = app
                        .editor
                        .project
                        .peek
                        .as_mut()
                        .filter(|peek| peek.motion.rendering(&render))
                    {
                        peek.motion = State::Idle;
                        cx.notify();
                    }
                },
            );
        }
        if !matches!(self.preview, Some(Preview::Media(_, AssetKind::Model, _))) {
            return None;
        }
        self.tool_link(
            editor,
            "project-preview-motion",
            "Preview motion beside Scene ↗",
            "Inspect poses from a private snapshot of this GLB",
            cx,
            |app, root, source, window, cx| {
                window.focus(&app.pane_focus(window), cx);
                app.preview_project_motion(root, source, cx);
            },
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
        if matches!(peek.motion, State::Rendering(_)) {
            return;
        }
        let snapshot = snapshot.clone();
        let expected = expected.clone();
        let notes = peek.motion_notes.for_model(expected.clone());
        let token = Arc::downgrade(&peek.request);
        let source = source.to_owned();
        let root = root.to_owned();
        let origin = self.tab;
        let render_request = Arc::new(());
        let render_id = Arc::downgrade(&render_request);
        peek.motion = State::Rendering(render_request);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker = render_id.clone();
            let source_root = root.clone();
            let relative = source.clone();
            let result = cx.background_executor().spawn(async move {
                let _render = RENDER.lock().await;
                let active = || worker.strong_count() > 0;
                let result = render(snapshot.path(), &relative, active)?;
                ensure!(active(), "Selection changed");
                verify_source(&source_root, &relative, &expected)?;
                let saved = outputs::MotionNotes::load_saved(&source_root, ("project", &relative));
                Ok::<_, anyhow::Error>((result, saved))
            }).await;
            let _ = this.update(cx, |app, cx| {
                let current = scope.current(app)
                    && app.tab == origin
                    && app.editor_visible()
                    && app.editor_unobstructed()
                    && app.editor.link.as_ref().is_some_and(|link| link.root == root);
                let same_file = current
                    && app.editor.project.current_tool_selection(&root, &token) == Some(&source);
                let Some(peek) = app.editor.project.peek.as_mut().filter(|peek| peek.current(&token) && peek.motion.rendering(&render_id)) else {
                    return;
                };
                peek.motion = State::Idle;
                if current {
                    match result {
                        Ok(((files, sheets), saved)) if same_file => {
                            app.inspect_project_motion(files, sheets, notes.with_saved(saved), token.clone(), cx);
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
    let check = || {
        ensure!(active(), "Motion preview was cancelled.");
        Ok(())
    };
    check()?;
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
    let report = contact_sheet::render_contact_sheets_with_check(
        &model,
        &mut Previewer::new(false),
        scratch.path(),
        &options,
        check,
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
            root_displacements_m: sheet.root_displacements_m,
            loop_seam: sheet.loop_seam_error.as_ref().and_then(|seam| {
                studio_core::tool_preview::MotionSeam::measured(seam.position_m, seam.rotation_deg)
            }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_render_cannot_complete_a_replacement() {
        let request = Arc::new(());
        let cancelled = Arc::downgrade(&request);
        let state = State::Rendering(request);
        assert!(state.rendering(&cancelled));
        drop(state);
        assert_eq!(cancelled.strong_count(), 0);

        let request = Arc::new(());
        let current = Arc::downgrade(&request);
        let state = State::Rendering(request);
        assert!(state.rendering(&current));
        assert!(!state.rendering(&cancelled));
    }
}
