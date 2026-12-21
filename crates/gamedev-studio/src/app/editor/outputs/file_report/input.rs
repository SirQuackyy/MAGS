//! Window-only input for the synthetic set made by tools/editor-lab/file_report.py.
//! Receipts are seeded in memory. No files are changed while the desktop runs.
use super::*;
use gpui::{AppContext, MouseUpEvent, PlatformInput};
use studio_core::db::Db;

const PRIMARY: &str = "_Staging/pier/models/Harbor.blend";
const PHOTO: &str = "_Staging/pier/models/Harbor_reference.png";
const CHANGED: &str = "_Staging/pier/models/Replaced.blend";
const MISSING: &str = "_Staging/pier/models/Missing.blend";
const UNKNOWN: &str = "Assets/Reflections.bank";
const STEPS: [&str; 7] = [
    "report", "image", "restored", "changed", "missing", "unknown", "finish",
];

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_FILE_REPORT").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat")
        && std::env::var("MAGS_REVIEW_FIXTURE").as_deref() == Ok("1")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var_os("MAGS_CHECK_PINNED_RGBA").is_none()
        && std::env::var_os("MAGS_CHECK_RECEIPT").is_none()
}

fn marked(root: &Path) -> bool {
    enabled()
        && root.is_absolute()
        && !root.join("ProjectSettings").exists()
        && [".mags-disposable", ".mags-file-report"]
            .iter()
            .all(|name| {
                root.join(name)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
}

pub(in crate::app::editor::outputs) fn fixture(root: &Path) -> Result<Vec<ReviewItem>> {
    ensure!(marked(root), "Expected file-report lab");
    let item = |name: &str| Item {
        root: root.to_owned(),
        rel: name.into(),
        source: "Review",
        review: None,
        expected_sha: None,
    };
    for name in [PRIMARY, PHOTO, CHANGED, UNKNOWN] {
        ensure!(
            item(name).file()?.symlink_metadata()?.len() <= 131072,
            "Unexpected fixture size"
        );
    }
    ensure!(
        std::fs::read_dir(root.join("_Staging/pier/models"))?
            .take(4)
            .count()
            == 3
            && root
                .join(MISSING)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "Unexpected fixture set"
    );
    // Replaced has the same byte count as the submission, but a different
    // digest. Missing is a history-only entry. Neither was ever approved.
    let digest = read(&item(PRIMARY), || true, 1, false)?.sha;
    let db = Db::open_in_memory()?;
    let mut rows = Vec::new();
    for (name, path) in [
        ("Harbor", PRIMARY),
        ("Replaced", CHANGED),
        ("Missing", MISSING),
    ] {
        let id = db.insert_review_item(
            "pier",
            Some(name),
            AssetKind::Model,
            Role::Modeling3d,
            root,
            path,
            &json!({}),
            false,
            "Inspect the source and its included image.",
            &[],
            &digest,
        )?;
        rows.push(
            db.review_item(id)?
                .ok_or_else(|| anyhow::anyhow!("Missing lab entry"))?,
        );
    }
    Ok(rows)
}

// Observe the lines passed to the real digest element at paint time.
// A stale selection has its own dropped report state and cannot satisfy this.
pub(super) fn observe(
    digest: Div,
    state: &State,
    kind: String,
    size: String,
    lines: Vec<String>,
    reason: &'static str,
    local_actions: bool,
) -> Div {
    if !enabled() {
        return digest;
    }
    let out = state.painted.clone();
    digest.relative().child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, w, _| {
                let mask = w.content_mask().bounds;
                let visible = bounds.size.width >= px(230.)
                    && bounds.size.height >= px(24.)
                    && bounds.origin.x >= mask.origin.x
                    && bounds.origin.y >= mask.origin.y
                    && bounds.origin.x + bounds.size.width
                        <= mask.origin.x + mask.size.width + px(1.)
                    && bounds.origin.y + bounds.size.height
                        <= mask.origin.y + mask.size.height + px(1.);
                *out.borrow_mut() = Some(json!({
                    "visible":visible, "kind":kind, "size":size, "lines":lines,
                    "reason":reason, "localActions":local_actions
                }));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

fn safe(s: &StudioApp) -> bool {
    repeat_input::safe(s) && s.editor.lab.as_deref().is_some_and(marked)
}

fn target(
    s: &StudioApp,
    step: &str,
) -> Option<(gpui::AnyWindowHandle, gpui::Point<Pixels>, Value)> {
    let e = &s.editor;
    let b = &e.outputs;
    if !safe(s)
        || !s.editor_unobstructed()
        || s.tab != Tab::Review
        || b.loading
        || b.scan
        || b.root != e.lab
        || b.files.len() != 4
        || b.confirm
        || b.report.checking
        || b.pending.is_some()
        || b.viewer.is_some()
    {
        return None;
    }
    let (name, button) = match step {
        "report" => (PRIMARY, "output-report-image"),
        "image" => (PHOTO, "source-output"),
        "restored" | "finish" => (PRIMARY, "next-out"),
        "changed" => (CHANGED, "next-out"),
        "missing" => (MISSING, "next-out"),
        "unknown" => (UNKNOWN, "next-out"),
        _ => return None,
    };
    let item = b.chosen.as_ref()?;
    if item.rel != Path::new(name) {
        return None;
    }
    let hits = e.lab_targets.borrow();
    let point = hits.get(button)?.center();
    let paint = b.report.painted.borrow();
    let data = b.loaded.as_ref();
    let photo = data.and_then(|file| file.photo.as_ref());
    let blocked = match b.error.as_deref() {
        None => None,
        Some("Submission changed · request a new review") => Some("changed"),
        Some("File unavailable · refresh the list") => Some("missing"),
        Some(_) => Some("unexpected"),
    };
    if matches!(step, "changed" | "missing") {
        hits.get("output-message")?;
    } else if step == "image" {
        hits.get("repeat-canvas")?;
    } else {
        paint.as_ref()?;
    }
    let row = json!({
        "before":step, "review":item.id(), "source":item.source,
        "pending":item.review.as_ref().is_some_and(|r|r.status==ReviewStatus::Pending),
        "digest":data.map(|d|&d.sha), "bytes":data.map(|d|d.bytes),
        "paint":paint.as_ref(), "blocked":blocked, "includedButton":hits.contains_key("output-report-image"),
        "rendered":photo.map(|p|[p.width,p.height]), "verified":data.is_some_and(|d|d.comparison.is_some()),
        "message":hits.contains_key("output-message"), "canvas":hits.contains_key("repeat-canvas"),
        "returnButton":hits.contains_key("source-output")
    });
    Some((e.windows.main?, point, row))
}

impl StudioApp {
    pub(in crate::app::editor::outputs) fn check_file_report(&mut self, cx: &mut Context<Self>) {
        if !safe(self) {
            eprintln!("MAGS_REPORT_BLOCKED isolation");
            return;
        }
        let hold = std::env::var("MAGS_REPORT_HOLD_MS")
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
            .min(15000);
        self.editor.outputs.close(cx);
        self.show_outputs(None, cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            for step in STEPS {
                let mut ready = None;
                for attempt in 0..65 {
                    cx.background_executor()
                        .timer(Duration::from_millis(if attempt == 0 { 360 } else { 65 }))
                        .await;
                    ready = this.read_with(cx, |s, _| target(s, step)).ok().flatten();
                    if ready.is_some() {
                        break;
                    }
                }
                if ready.is_some() && step == "report" {
                    println!("MAGS_REPORT_CAPTURE {hold}");
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    if hold > 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(hold))
                            .await;
                        ready = this.read_with(cx, |s, _| target(s, step)).ok().flatten();
                    }
                }
                let Some((handle, position, row)) = ready else {
                    eprintln!("MAGS_REPORT_BLOCKED {step}");
                    break;
                };
                println!("MAGS_REPORT_ROW {row}");
                if step == "finish" {
                    break;
                }
                let _ = this.update(cx, |s, _| s.editor.lab_targets.borrow_mut().clear());
                if cx
                    .update_window(handle, |_, w, cx| {
                        let button = MouseButton::Left;
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                position,
                                button,
                                click_count: 1,
                                first_mouse: false,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position,
                                button,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    })
                    .is_err()
                {
                    eprintln!("MAGS_REPORT_BLOCKED window");
                    break;
                }
            }
            cx.update(|app| app.quit());
        }));
    }
}
