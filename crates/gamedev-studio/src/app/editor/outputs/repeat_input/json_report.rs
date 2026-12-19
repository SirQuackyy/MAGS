//! Disconnected GPUI replay. Only the exact two marked synthetic project reports
//! are permitted. Every navigation action uses real measured window input.
use super::*;
use crate::app::editor::result_report::Request;

const A: &str = "Assets/01 Encounters.json";
const B: &str = "Assets/02 Hazards.json";
const INPUTS: [(&str, u64, &str); 2] = [
    (
        A,
        1307,
        "6b76b52c677d571cd9da90c952bef80f58744f666a67df38e40f6e0bf0cab053",
    ),
    (
        B,
        63,
        "f0fdcf8fb2e01d33821810077bbed8428e51975e2f32fe0399833a65080f7453",
    ),
];
const STEPS: [(&str, &str); 17] = [
    ("list", "json-field"),
    ("next", "json-next"),
    ("partial", "json-next"),
    ("json", "json-switch"),
    ("chunk", "json-next"),
    ("fields", "json-switch"),
    ("detail", "json-field"),
    ("damage", "json-field"),
    ("back-detail", "json-up"),
    ("back-list", "json-up"),
    ("start", "json-first"),
    ("last", "json-last"),
    ("root", "json-root"),
    ("replace", "next-out"),
    ("other", "json-field"),
    ("return", "prev-out"),
    ("finish", ""),
];

fn isolated(s: &StudioApp) -> bool {
    safe(s)
        && std::env::var("MAGS_CHECK_JSON_REPORT").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("repeat")
        && [
            "MAGS_REVIEW_FIXTURE",
            "MAGS_CHECK_FILE_REPORT",
            "MAGS_CHECK_RECEIPT",
            "MAGS_CHECK_PINNED_RGBA",
            "MAGS_CHECK_REVIEW_SCENE",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
        && s.editor.lab.as_ref().is_some_and(|root| {
            root.is_absolute()
                && root.canonicalize().ok().as_ref() == Some(root)
                && root
                    .join("ProjectSettings")
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                && [".mags-disposable", ".mags-json-report"]
                    .iter()
                    .all(|name| {
                        root.join(name)
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == 0)
                    })
        })
}

fn fixture(s: &StudioApp) -> bool {
    if !isolated(s) {
        return false;
    }
    let root = s.editor.lab.as_deref().unwrap();
    let (items, partial) = catalog(root);
    !partial
        && items.len() == 2
        && items.iter().zip(INPUTS).all(|(item, (name, bytes, sha))| {
            item.source == "Project"
                && item.rel == Path::new(name)
                && item.review.is_none()
                && item.file().is_ok_and(|path| {
                    path.symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == bytes)
                })
                && file_report::read(item, || true, 1, false)
                    .is_ok_and(|r| r.sha == sha && r.bytes == bytes)
        })
}

struct Target {
    window: gpui::AnyWindowHandle,
    position: gpui::Point<Pixels>,
    receipt: serde_json::Value,
}

fn target(s: &StudioApp, step: &str, control: &str) -> Option<Target> {
    let e = &s.editor;
    let b = &e.outputs;
    if !isolated(s)
        || !s.editor_unobstructed()
        || !s.editor_visible()
        || s.tab != Tab::Review
        || b.root != e.lab
        || b.scan
        || b.loading
        || b.limited
        || b.files.len() != 2
        || b.pending.is_some()
        || b.confirm
        || b.viewer.is_some()
        || b.error.is_some()
    {
        return None;
    }
    let (name, bytes, sha) = INPUTS[usize::from(matches!(step, "other" | "return"))];
    let item = b.chosen.as_ref()?;
    let loaded = b.loaded.as_ref()?;
    if item.rel != Path::new(name)
        || item.source != "Project"
        || item.review.is_some()
        || Some(&item.root) != e.lab.as_ref()
        || loaded.path != item.root.join(name)
        || loaded.sha != sha
        || loaded.bytes != bytes
        || loaded.text.is_some()
        || loaded.photo.is_some()
    {
        return None;
    }
    let report = loaded.json_report.as_ref()?;
    let hits = e.lab_targets.borrow();
    // Even at finish and on the file switch require a freshly painted control in the document.
    let key = if matches!(step, "replace" | "return" | "finish") {
        "json-field"
    } else {
        control
    };
    let bounds = hits.get(key)?;
    let position = if control.is_empty() {
        bounds.center()
    } else {
        hits.get(control)?.center()
    };
    let hit = (!control.is_empty()).then_some([f32::from(position.x), f32::from(position.y)]);
    let receipt = serde_json::json!({
        "step":step,"control":control,"hit":hit,"bytes":loaded.bytes,"fileSha256":loaded.sha,
        "report":report.lab_receipt(),"oldClickRejected":null
    });
    Some(Target {
        window: e.windows.main?,
        position,
        receipt,
    })
}

impl StudioApp {
    pub(super) fn check_json_report(&mut self, cx: &mut Context<Self>) {
        if !fixture(self) {
            eprintln!("MAGS_JSON_ABORT isolation");
            return;
        }
        let hold = std::env::var("MAGS_JSON_HOLD_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(2500)
            .clamp(500, 10000);
        let keyboard_step = match std::env::var("MAGS_JSON_PHYSICAL_KEYS").as_deref() {
            Ok("1") => Some("detail"),
            Ok("next") => Some("replace"),
            _ => None,
        };
        self.editor.lab_targets.borrow_mut().clear();
        self.editor.outputs.close(cx);
        self.show_outputs(Some(A.into()), cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let mut previous: Option<Request> = None;
            for (step, control) in STEPS {
                let mut ready = None;
                for retry in 0..55 {
                    cx.background_executor()
                        .timer(Duration::from_millis(if retry == 0 { 250 } else { 65 }))
                        .await;
                    ready = this
                        .read_with(cx, |s, _| target(s, step, control))
                        .ok()
                        .flatten();
                    if ready.is_some() {
                        break;
                    }
                }
                if keyboard_step.is_none() && step == "damage" && ready.is_some() {
                    println!("MAGS_JSON_VISIBLE");
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    cx.background_executor()
                        .timer(Duration::from_millis(hold))
                        .await;
                    ready = this
                        .read_with(cx, |s, _| target(s, step, control))
                        .ok()
                        .flatten();
                }
                let Some(Target {
                    window,
                    position,
                    mut receipt,
                }) = ready
                else {
                    eprintln!("MAGS_JSON_ABORT {step}");
                    break;
                };
                let checked = this.update(cx, |s, _| {
                    let current = target(s, step, control)?;
                    if current.position != position || current.receipt != receipt {
                        return None;
                    }
                    let doc = s.editor.outputs.loaded.as_mut()?.json_report.as_mut()?;
                    if step == "replace" {
                        previous = Some(doc.lab_first_field());
                    }
                    if matches!(step, "other" | "finish") {
                        // Both new documents have an actionable item at index 0.
                        // Give the *old* first-field request to the real guard. It
                        // must fail even on reopening the exact same source bytes.
                        if doc.apply(previous.as_ref()?) || doc.lab_receipt() != receipt["report"] {
                            return None;
                        }
                        receipt["oldClickRejected"] = serde_json::Value::Bool(true);
                    }
                    s.editor.lab_targets.borrow_mut().clear();
                    Some(())
                });
                if !matches!(checked, Ok(Some(()))) {
                    eprintln!("MAGS_JSON_ABORT owner-{step}");
                    break;
                }
                println!("MAGS_JSON {receipt}");
                if keyboard_step == Some(step) {
                    println!("MAGS_JSON_PHYSICAL_KEY_WINDOW");
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    cx.background_executor()
                        .timer(Duration::from_millis(hold))
                        .await;
                    continue;
                }
                if step == "finish" {
                    if this.read_with(cx, |s, _| fixture(s)).unwrap_or(false) {
                        println!("MAGS_JSON_DONE");
                    } else {
                        eprintln!("MAGS_JSON_ABORT fixture");
                    }
                    break;
                }
                if cx
                    .update_window(window, |_, w, cx| {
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
                    eprintln!("MAGS_JSON_ABORT window");
                    break;
                }
            }
            cx.update(|app| app.quit());
        }))
    }
}
