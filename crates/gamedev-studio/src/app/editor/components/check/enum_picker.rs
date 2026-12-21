//! Native editor input with a private protocol peer. No Unity project or
//! installed Editor is accepted. All pointer targets come from fresh paint.
use super::*;
use std::io::Write;
mod attached;
mod audio_pair_input;
mod color_input;
mod element_input;
mod flag_input;
mod gradient;
pub(in crate::app::editor::components) mod handoff_input;
mod layer_mask;
mod physics_input;
mod prefab_mask;
mod render_input;
mod ui_child_input;
mod urp_input;

const SCENE_NAME: &str = "Assets/Enum Fixture.unity";
const KEY: &str = "enum-fixture.route";

fn isolated(root: &Path, nonce: &str) -> bool {
    root.canonicalize().ok().as_deref() == Some(root)
        && root
            .file_name()
            .is_some_and(|n| n == "Inspector Enum Fixture")
        && nonce.len() == 32
        && nonce.bytes().all(|b| b.is_ascii_hexdigit())
        && [".mags-disposable", ".mags-enum-fixture"]
            .iter()
            .all(|name| root.join(name).is_file() && !root.join(name).is_symlink())
        && std::fs::read_to_string(root.join(".mags-enum-fixture"))
            .as_deref()
            .ok()
            == Some(nonce)
        && !root.join("ProjectSettings").exists()
        && !root.join(".git").exists()
        && !root.join("Assets").is_symlink()
        && root
            .join("Assets")
            .read_dir()
            .is_ok_and(|mut files| files.next().is_none())
        && root
            .join("Library/AgentBridge")
            .canonicalize()
            .ok()
            .as_ref()
            == Some(&root.join("Library/AgentBridge"))
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && studio_core::config::studio_config_dir()
            == Some(root.join("Library/Preferences/gamedev-studio"))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_enum_picker(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Ok(nonce)) = (self.editor.lab.clone(), std::env::var("MAGS_ENUM_NONCE"))
        else {
            return;
        };
        if self.backend.studio().is_some() || !isolated(&root, &nonce) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx, &root, &nonce).await {
                println!("MAGS_ENUM_FAILED {error}");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn session(s: &StudioApp, root: &Path, nonce: &str) -> bool {
    fixture_session(s, root, nonce, "enum-source")
}

fn fixture_session(s: &StudioApp, root: &Path, nonce: &str, selected: &str) -> bool {
    let e = &s.editor;
    s.backend.studio().is_none()
        && s.tab == Tab::Home
        && e.lab.as_deref() == Some(root)
        && isolated(root, nonce)
        && e.link
            .as_ref()
            .is_some_and(|link| link.root == root && !link.send.is_closed())
        && e.connected
        && e.modern
        && e.version == "Inspector enum fixture"
        && e.state["fixtureNonce"] == nonce
        && e.state["epoch"] == "enum-offline"
        && e.state["activeScene"] == SCENE_NAME
        && e.state["playing"] == false
        && e.state["selection"]["scene"] == SCENE_NAME
        && e.state["selection"]["id"] == selected
        && e.state["componentInspector"] == 1
        && e.components.origin == identity(&e.state)
        && !e.detached(Group::Inspector)
        && e.drag.is_none()
        && !e.capture
        && e.camera_drag.is_none()
}

// The real editor_unobstructed() intentionally blocks shortcuts for *any*
// field. During this replay only the reviewed Route picker may own input.
// In particular, a stale picker still holds the old list until Escape.
fn expected_picker(i: usize, command: Option<&Value>) -> bool {
    if !matches!(i, 3..=6 | 8..=11 | 14..=15) {
        return command.is_none();
    }
    let options = if i < 14 {
        ["Start", "First", "Second", "Last"]
    } else {
        ["Start", "First", "Last", "Second"]
    };
    command.is_some_and(|cmd| {
        cmd["op"] == "edit"
            && cmd["key"] == KEY
            && cmd["path"] == "route"
            && cmd["kind"] == "enum"
            && cmd["enumChoice"] == 1
            && cmd["value"] == 0
            && cmd["options"] == json!(options)
    })
}

fn clear_for_picker(s: &StudioApp) -> bool {
    let e = &s.editor;
    if !e.components.field_open() {
        return s.editor_unobstructed();
    }
    e.enabled
        && e.rename.is_none()
        && e.delete_review.is_none()
        && !s.keyboard_open()
        && !s.layout_picker_open()
        && !s.palette_open
        && !s.onboarding.open
        && s.diff_review.is_none()
        && s.nav.repair_preview.is_none()
        && s.scene_merge.open.is_none()
        && s.balance.sheet.is_none()
        && e.components.confirm.is_none()
        && e.components.catalog.is_null()
}

// Diagnose which part of the input gate stopped the replay. Do not print
// the draft, keys, modifiers or an unrelated window's identity.
fn input_block(
    active: bool,
    owner: bool,
    focused: bool,
    composing: bool,
    pending: bool,
    modified: bool,
) -> Option<&'static str> {
    if !active {
        Some("inactive-window")
    } else if !owner {
        Some("active-window-changed")
    } else if !focused {
        Some("keyboard-focus")
    } else if composing {
        Some("ime")
    } else if pending {
        Some("pending-input")
    } else if modified {
        Some("modifier")
    } else {
        None
    }
}

async fn replay(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
) -> Result<()> {
    let hold = std::env::var("MAGS_ENUM_HOLD_MS")
        .unwrap_or_default()
        .parse::<u64>()
        .unwrap_or(0);
    ensure!(hold <= 3500);
    let start = Instant::now();
    let (window, pane, channel) = loop {
        wait(cx, 100).await;
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "No foreground enum fixture"
        );
        if let Some(owner) = this.update(cx, |s, _| {
            let e = &s.editor;
            if !session(s, root, nonce)
                || !s.editor_unobstructed()
                || e.busy
                || e.state["revision"] != 1
            {
                return None;
            }
            Some((
                e.windows.main?,
                s.focus.clone(),
                e.link.as_ref()?.send.downgrade(),
            ))
        })? {
            if cx.update_window(owner.0, |_, w, cx| {
                w.is_window_active() && cx.active_window() == Some(owner.0) && owner.1.is_focused(w)
            })? {
                break owner;
            }
        }
    };
    if std::env::var_os("MAGS_PARTICLE_PAIR").is_some() {
        return audio_pair_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_ELEMENT_EDIT").is_some() {
        return element_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_AUDIO_PAIR").is_some() {
        return audio_pair_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_URP_PAIR").is_some() {
        return urp_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_UI_CHILD").is_some() {
        return ui_child_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_PREFAB_MASK").is_some() {
        return prefab_mask::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    let physics = std::env::var_os("MAGS_PHYSICS_EDIT").is_some();
    ensure!(
        !physics || physics_input::marked(root, nonce),
        "Wrong collider override fixture"
    );
    let renderer = std::env::var_os("MAGS_RENDERING_EDIT").is_some();
    ensure!(
        !renderer || render_input::marked(root, nonce),
        "Wrong rendering mask fixture"
    );
    let script_flags = std::env::var_os("MAGS_SCRIPT_FLAGS").is_some();
    let flag_groups = script_flags && flag_input::grouped(root, nonce)?;
    ensure!(
        !script_flags || flag_input::marked(root, nonce),
        "Wrong script flags fixture"
    );
    if std::env::var_os("MAGS_COLOR_VIEW").is_some() || std::env::var_os("MAGS_ROTATION_VIEW").is_some() {
        return color_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_HANDOFF_VIEW").is_some() {
        return handoff_input::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    let layers = std::env::var_os("MAGS_LAYER_MASK").is_some();
    let mask = layers || script_flags || renderer || physics;
    ensure!(
        !layers || layer_mask::marked(root, nonce),
        "Wrong layer fixture"
    );
    if std::env::var_os("MAGS_GRADIENT_VIEW").is_some()
        || std::env::var_os("MAGS_CURVE_VIEW").is_some()
        || std::env::var_os("MAGS_RENDERING_VIEW").is_some()
    {
        return gradient::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    if std::env::var_os("MAGS_ATTACHED_FILTERS").is_some() {
        return attached::run(this, cx, root, nonce, (window, pane, channel), hold).await;
    }
    let mut owner = None;
    for (i, step) in [
        "ctrl-3",
        "open",
        "picker",
        if mask { "toggle-on" } else { "down" },
        if mask { "toggle-off" } else { "up" },
        if mask { "toggle-again" } else { "last" },
        "cancel",
        "reopen-picker",
        if mask { "race-toggle" } else { "race-last" },
        "race",
        "stale-apply",
        "reject",
        "reopen-component",
        "fresh-picker",
        if mask { "fresh-toggle" } else { "fresh-last" },
        "apply",
        "finish",
    ]
    .into_iter()
    .enumerate()
    {
        let started = Instant::now();
        let (field, hit, mut row) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(6),
                "No fresh control before {step}"
            );
            this.update(cx, |s, cx| {
                let e = &s.editor;
                e.lab_targets.borrow_mut().clear();
                if let Some(hit) = e
                    .components
                    .field
                    .as_ref()
                    .and_then(|d| d.enum_hit.as_ref())
                {
                    hit.set(None);
                }
                cx.notify();
            })?;
            wait(cx, 200).await;
            let ready = this.update(cx, |s, cx| -> Result<Option<_>> {
                let e = &s.editor;
                let c = &e.components;
                ensure!(session(s, root, nonce) && e.windows.main == Some(window)
                    && channel.upgrade().is_some_and(|tx| e.link.as_ref().is_some_and(|l| tx.same_channel(&l.send))),
                    "Fixture owner changed before {step}");
                ensure!(s.active_inspector_window(cx) == Some(window),
                    "Input guard before {step}: inspector-window");
                ensure!(clear_for_picker(s), "Input guard before {step}: overlay");
                let command = c.field.as_ref().map(|d| &d.command);
                if physics {
                    ensure!(physics_input::marked(root, nonce) && e.state["physicsEditFixture"] == true
                        && physics_input::picker(i, command), "Wrong collider override draft before {step}");
                } else if renderer {
                    ensure!(render_input::marked(root, nonce) && e.state["renderEditFixture"] == true
                        && render_input::picker(i, command), "Wrong Renderer mask draft before {step}");
                } else if script_flags {
                    ensure!(flag_input::marked(root, nonce) && e.state["flagFixture"] == true
                        && flag_input::grouped(root, nonce)? == flag_groups
                        && e.state["flagGroupFixture"].as_bool() == flag_groups.then_some(true)
                        && flag_input::picker(i, command, flag_groups), "Wrong script flags draft before {step}");
                } else if mask {
                    ensure!(layer_mask::marked(root, nonce) && e.state["layerFixture"] == true
                        && layer_mask::picker(i, command), "Wrong layer draft before {step}");
                } else {
                    ensure!(expected_picker(i, command), "Unexpected field or menu order before {step}");
                }
                if e.busy || c.pending || (step == "stale-apply" && e.state["revision"] == 1) {
                    return Ok(None);
                }
                let rev = if i < 10 {1} else if i == 16 {3} else {2};
                ensure!(e.state["revision"] == rev && e.state["dirty"] == (i == 16)
                    && (i == 0 || e.panel == Panel::Inspector), "Unexpected revision or panel before {step}");
                let draft = c.field.as_ref();
                let invalidated = draft.is_some_and(|d| !c.accepts(&d.ticket));
                let blocked = draft.is_some_and(|d| d.error.as_deref() == Some("The selection changed. Cancel and reopen this field."));
                let text = draft.map(|d| d.input.read(cx).text.clone());
                let expected = match i {
                    3 | 5 | 8 | 14 if renderer => Some("0"),
                    4 | 6 | 9 | 10 | 11 | 15 if renderer => Some("0, 5"),
                    5 if flag_groups => Some("31"),
                    3 | 5 | 8 | 14 if mask => Some("0, 31"),
                    4 | 6 | 9 | 10 | 11 | 15 if mask => Some("0, 5, 31"),
                    3 | 5 | 8 | 14 => Some("Start"),
                    4 => Some("First"),
                    6 | 9 | 10 | 11 | 15 => Some("Last"),
                    _ => None,
                };
                ensure!(text.as_deref() == expected && invalidated == matches!(i, 10 | 11) && blocked == (i == 11),
                    "Unexpected draft, ticket or refusal at {step}");
                let detail = &c.data["detail"];
                let fields = &detail["properties"];
                let expanded = matches!(i, 2..=9 | 13..=16);
                if expanded && physics {
                    ensure!(physics_input::detail(i, &c.data), "Wrong collider override page before {step}");
                } else if expanded && renderer {
                    ensure!(render_input::detail(i, detail), "Wrong Renderer mask page before {step}");
                } else if expanded && script_flags {
                    ensure!(flag_input::detail(i, detail, flag_groups), "Wrong script flags page before {step}");
                } else if expanded && mask {
                    ensure!(layer_mask::detail(i, detail), "Wrong layer page before {step}");
                } else if expanded {
                    ensure!(detail["key"] == KEY && fields[0]["path"] == "route" && fields[0]["editable"] == true
                        && fields[0]["value"] == (if i == 16 {2} else {0})
                        && fields[1]["kind"] == "summary" && fields[1]["editable"] == false
                        && fields[1]["path"] == "audience" && fields[1]["options"].is_null(),
                        "Wrong field or editable flag set before {step}");
                } else { ensure!(detail.is_null(), "Stale detail before {step}"); }
                let control = match step {
                    "open" | "reopen-component" => Some("component-read"),
                    "picker" | "reopen-picker" | "fresh-picker" if mask => Some("property-edit"),
                    "picker" | "reopen-picker" | "fresh-picker" => Some("property-enum"),
                    _ => None,
                };
                let at = if let Some(name) = control {
                    let bounds = c.scroll.bounds();
                    let Some(hit) = e.lab_targets.borrow().get(name).copied() else {
                        c.scroll.scroll_to_top_of_item(1);
                        return Ok(None);
                    };
                    if !bounds.contains(&hit.center()) {
                        if hit.center().y < bounds.origin.y {c.scroll.scroll_to_top_of_item(1);}
                        else {c.scroll.scroll_to_bottom();}
                        return Ok(None);
                    }
                    Some(hit.center())
                } else if step.ends_with("last") || (mask && step.contains("toggle")) {
                    let Some(pos) = draft.and_then(|d| d.enum_hit.as_ref()?.get()) else {return Ok(None)};
                    Some(pos)
                } else { None };
                let mut sample = json!({"i":i,"step":step,"revision":rev,"dirty":e.state["dirty"],"text":text,
                    "stale":invalidated,"refused":blocked,"click":at.is_some(),"expanded":expanded,
                    "value":fields[0]["value"],"options":fields[0]["options"],
                    "confirmed":c.notice == "Applied in Unity · Undo available"});
                if physics {
                    sample["value"] = fields[0]["displayValues"][0].clone();
                    sample["options"] = fields[0]["physicsOverride"].clone();
                } else if renderer {
                    sample["value"] = fields[0]["renderingMaskPreview"]["mask"].clone();
                    sample["options"] = fields[0]["renderingMaskPreview"]["slots"][5].clone();
                } else if script_flags {
                    sample["value"] = fields[0]["flagEdit"]["bits"].clone();
                    sample["options"] = if flag_groups {
                        fields[0]["flagEdit"]["groups"][0].clone()
                    } else {
                        fields[0]["flagEdit"]["slots"][5].clone()
                    };
                } else if mask {
                    sample["value"] = fields[0]["displayValues"][0].clone();
                    sample["options"] = fields[0]["layerTable"][5].clone();
                }
                Ok(Some((draft.map(|d| d.input.clone()), at, sample)))
            })??;
            if let Some(ready) = ready {
                break ready;
            }
        };
        if matches!(i, 3 | 8 | 14) {
            owner = field.clone();
        } else if field.is_some() {
            ensure!(field == owner, "Input owner replaced before {step}");
        } else {
            owner = None;
        }
        cx.update_window(window, |_, w, cx| -> Result<()> {
            let (focused, composing) = field.as_ref().map_or_else(
                || (pane.is_focused(w), false),
                |f| {
                    (
                        f.read(cx).focus_handle().is_focused(w),
                        f.read(cx).composition_pending(),
                    )
                },
            );
            if let Some(reason) = input_block(
                w.is_window_active(),
                cx.active_window() == Some(window),
                focused,
                composing,
                w.pending_input().is_some(),
                w.modifiers().modified(),
            ) {
                anyhow::bail!("Input guard before {step}: {reason}");
            }
            row["focus"] = json!(if field.is_some() { "field" } else { "pane" });
            println!("MAGS_ENUM {row}");
            std::io::stdout().flush()?;
            if let Some(position) = hit {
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
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else if !matches!(step, "race" | "finish") {
                let key = match step {
                    "cancel" | "reject" => "escape",
                    "apply" | "stale-apply" => "enter",
                    "ctrl-3" | "up" | "down" => step,
                    _ => anyhow::bail!("Missing painted control at {step}"),
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            Ok(())
        })??;
        if matches!(step, "fresh-last" | "fresh-toggle") && hold > 0 {
            wait(cx, hold).await;
        }
    }
    println!("MAGS_ENUM_DONE");
    Ok(())
}

#[test]
fn replay_only_accepts_the_original_menu_until_the_stale_draft_is_closed() {
    let original = json!({"op":"edit","key":KEY,"kind":"enum","enumChoice":1,
        "path":"route","value":0,"options":["Start","First","Second","Last"]});
    let mut fresh = original.clone();
    fresh["options"] = json!(["Start", "First", "Last", "Second"]);
    for i in 0..=16 {
        assert_eq!(
            expected_picker(i, Some(&original)),
            matches!(i, 3..=6 | 8..=11)
        );
        assert_eq!(expected_picker(i, Some(&fresh)), matches!(i, 14..=15));
        assert_eq!(
            expected_picker(i, None),
            matches!(i, 0..=2 | 7 | 12 | 13 | 16)
        );
    }
    for key in [
        "op",
        "key",
        "path",
        "kind",
        "enumChoice",
        "value",
        "options",
    ] {
        let mut wrong = original.clone();
        wrong[key] = Value::Null;
        assert!(!expected_picker(3, Some(&wrong)));
    }
}

#[test]
fn inspector_replay_preserves_every_input_gate_and_reports_the_first_blocker() {
    for bits in 0..64 {
        let set = |bit: i32| bits & (1 << bit) != 0;
        let reason = input_block(set(0), set(1), set(2), set(3), set(4), set(5));
        assert_eq!(reason.is_none(), bits == 0b000111);
    }
    assert_eq!(
        input_block(false, true, true, false, false, false),
        Some("inactive-window")
    );
    assert_eq!(
        input_block(true, false, true, false, false, false),
        Some("active-window-changed")
    );
    assert_eq!(
        input_block(true, true, false, false, false, false),
        Some("keyboard-focus")
    );
    assert_eq!(
        input_block(true, true, true, true, false, false),
        Some("ime")
    );
    assert_eq!(
        input_block(true, true, true, false, true, false),
        Some("pending-input")
    );
    assert_eq!(
        input_block(true, true, true, false, false, true),
        Some("modifier")
    );
}
