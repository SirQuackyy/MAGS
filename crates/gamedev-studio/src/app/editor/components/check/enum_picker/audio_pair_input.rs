//! Audio and particle pair synthetic peers. Every confirmation must paint before
//! keyboard cancellation, including when the scene set has changed.
use super::*;
use anyhow::Context as _;
type Owner = (
    gpui::AnyWindowHandle,
    gpui::FocusHandle,
    async_channel::WeakSender<(Operation, Instant)>,
);

const FILTERS: [&str; 6] = [
    "Audio Echo Filter",
    "Audio Chorus Filter",
    "Audio Distortion Filter",
    "Audio High Pass Filter",
    "Audio Low Pass Filter",
    "Audio Reverb Filter",
];
const LABELS: [&str; 4] = [
    "confirm-component-object",
    "confirm-audio-source",
    "confirm-audio-defaults",
    "confirm-audio-filter",
];

const PARTICLES: [&str; 2] = ["Particle System Renderer", "Particle System"];
const PARTICLE_LABELS: [&str; 5] = [
    "confirm-component-object",
    "confirm-particle-system",
    "confirm-particle-renderer",
    "confirm-particle-defaults",
    "confirm-particle-focus",
];

fn marked(root: &Path, nonce: &str, particles: bool) -> bool {
    let (name, flag, other) = if particles {
        (
            ".mags-particle-pair-fixture",
            "MAGS_PARTICLE_PAIR",
            "MAGS_AUDIO_PAIR",
        )
    } else {
        (
            ".mags-audio-pair-fixture",
            "MAGS_AUDIO_PAIR",
            "MAGS_PARTICLE_PAIR",
        )
    };
    let marker = root.join(name);
    std::env::var(flag).as_deref() == Ok("1")
        && std::env::var_os(other).is_none()
        && std::env::var_os("MAGS_ELEMENT_EDIT").is_none()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum")
        && [
            "MAGS_GRADIENT_VIEW",
            "MAGS_CURVE_VIEW",
            "MAGS_RENDERING_VIEW",
            "MAGS_ATTACHED_FILTERS",
            "MAGS_LAYER_MASK",
            "MAGS_SCRIPT_FLAGS",
            "MAGS_RENDERING_EDIT",
            "MAGS_PHYSICS_EDIT",
            "MAGS_HANDOFF_VIEW",
            "MAGS_COLOR_VIEW",
            "MAGS_ROTATION_VIEW",
            "MAGS_PREFAB_MASK",
            "MAGS_UI_CHILD",
            "MAGS_URP_PAIR",
            "MAGS_COMPONENT_WRITE",
        ]
        .iter()
        .all(|name| std::env::var_os(name).is_none())
        && !marker.is_symlink()
        && marker.is_file()
        && std::fs::read_to_string(marker).as_deref().ok() == Some(nonce)
}

pub(super) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    nonce: &str,
    (window, pane, channel): Owner,
    hold: u64,
) -> Result<()> {
    let particles = std::env::var_os("MAGS_PARTICLE_PAIR").is_some();
    let (query, fixture, pair_key, op, pair_tag, other_tag) = if particles {
        (
            "Particle",
            "particlePairFixture",
            "particlePair",
            pair::PARTICLES,
            "component-particles",
            "component-audio-pair",
        )
    } else {
        (
            "Audio",
            "audioPairFixture",
            "audioPair",
            pair::AUDIO,
            "component-audio-pair",
            "component-particles",
        )
    };
    let labels: &[&str] = if particles { &PARTICLE_LABELS } else { &LABELS };
    let names: &[&str] = if particles { &PARTICLES } else { &FILTERS };
    let source_key = if particles {
        "enum-offline.emitter"
    } else {
        "enum-offline.source"
    };
    let mut retired: Option<Arc<()>> = None;
    let mut prior = Value::Null;
    let mut steps = vec!["ctrl-3", "open", "search"];
    for _ in names {
        steps.extend(["review", "cancel", "down"]);
    }
    if !particles {
        steps.push("legacy");
    }
    steps.extend([
        "home",
        "pick",
        "race",
        "stale",
        "escape",
        "dismiss",
        "reopen",
        "search-again",
        "fresh",
        "confirm",
        if particles { "renderer" } else { "filter" },
        "previous",
        if particles { "emitter" } else { "source" },
    ]);
    for (i, step) in steps.into_iter().enumerate() {
        let started = Instant::now();
        let index = match step {
            "review" | "cancel" | "down" => (i - 3) / 3,
            "legacy" | "home" => {
                if particles {
                    1
                } else {
                    6
                }
            }
            _ => 0,
        };
        let listed = matches!(
            step,
            "review" | "down" | "legacy" | "home" | "pick" | "dismiss" | "fresh"
        );
        let reviewing = matches!(step, "cancel" | "race" | "stale" | "escape" | "confirm");
        let searching = matches!(step, "search" | "search-again");
        let stale = matches!(step, "stale" | "escape" | "dismiss");
        let expanded = matches!(step, "filter" | "renderer" | "previous");
        let created = expanded || matches!(step, "source" | "emitter");
        let changed =
            stale || matches!(step, "reopen" | "search-again" | "fresh" | "confirm") || created;
        let mut capture = hold > 0
            && matches!(
                step,
                "pick" | "stale" | "confirm" | "filter" | "source" | "renderer" | "emitter"
            );
        let (field, focus, hit, mut row) = loop {
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Missing {query} paint at {step} row {index}"
            );
            this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 190).await;
            let ready = this.update(cx, |s, cx| -> Result<Option<_>> {
                let e = &s.editor;
                let c = &e.components;
                ensure!(
                    session(s, root, nonce)
                        && marked(root, nonce, particles)
                        && e.state[fixture] == true
                        && e.windows.main == Some(window)
                        && s.active_inspector_window(cx) == Some(window)
                        && channel.upgrade().is_some_and(|tx| e
                            .link
                            .as_ref()
                            .is_some_and(|link| tx.same_channel(&link.send)))
                        && (step == "ctrl-3" || e.panel == Panel::Inspector)
                        && clear_for_picker(s),
                    "Unexpected {query} owner at {step}"
                );
                if c.pending || e.busy || (step == "stale" && e.state["sceneSet"] == "a".repeat(32)) {
                    return Ok(None);
                }
                let scope = if changed { "b" } else { "a" };
                let data = &c.data;
                ensure!(
                    e.state["sceneSet"] == scope.repeat(32)
                        && e.state["treeRevision"] == 1
                        && e.state["revision"] == if created { 3 } else { 1 }
                        && e.state["dirty"] == created
                        && e.state["selection"]["dirty"] == created
                        && c.matches_edit_revision(&e.state)
                        && c.field.is_some() == searching
                        && c.confirm.is_some() == reviewing
                        && c.catalog.is_object() == (listed || reviewing)
                        && data["count"] == if created { 9 } else { 7 }
                        && data["page"] == usize::from(expanded)
                        && data["detail"].is_object() == expanded,
                    "Wrong scope or Inspector page at {step}"
                );
                if let Some(old) = &retired {
                    ensure!(
                        !c.accepts(&Some(old.clone())),
                        "Cancelled ticket accepted at {step}"
                    );
                }
                let grant = c.confirm.as_ref();
                if listed || reviewing {
                    let item = &c.catalog["items"][index];
                    ensure!(
                        c.catalog["count"] == if particles {2} else {7}
                            && c.catalog["query"] == query
                            && (c.catalog["sceneSet"] != e.state["sceneSet"]) == stale
                            && !pair::ordinary(item),
                        "Wrong catalog at {step}"
                    );
                    if !particles && index == 6 {
                        ensure!(
                            pair::audio_base(&item["type"])
                                && item["reason"] == ""
                                && pair::request(&c.catalog, item).is_none()
                        );
                    } else {
                        let req = pair::request(&c.catalog, item).context("Missing reviewed pair")?;
                        ensure!(
                            req["label"] == names[index]
                                && req["op"] == op
                                && pair::owner(&e.state, &req) != stale
                                && grant.is_none_or(|q| q == &req && c.confirmed(q.clone()).is_ok()),
                            "Wrong pair at {step}"
                        );
                    }
                }
                if step == "race" {
                    prior = grant.unwrap().clone();
                }
                if matches!(step, "stale" | "escape") {
                    ensure!(
                        grant == Some(&prior) && !pair::owner(&e.state, &prior),
                        "Retained review was rebound"
                    );
                }
                if step == "confirm" {
                    let mut fresh = prior.clone();
                    fresh["sceneSet"] = json!("b".repeat(32));
                    ensure!(
                        grant == Some(&fresh)
                            && fresh != prior
                            && !pair::reviewed(&c.catalog, &prior)
                            && c.confirmed(prior.clone()).is_err(),
                        "Stale catalog survived reopen"
                    );
                }
                let (key, slot) = if created {
                    let (n, key, ty, slot) = if particles && expanded {
                        (0, "enum-offline.renderer", "UnityEngine.ParticleSystemRenderer",9u64)
                    } else if particles {
                        (7, source_key, "UnityEngine.ParticleSystem",8)
                    } else if expanded {
                        (
                            0,
                            "enum-offline.filter",
                            "UnityEngine.AudioEchoFilter",
                            9u64,
                        )
                    } else {
                        (7, "enum-offline.source", "UnityEngine.AudioSource", 8)
                    };
                    let part = &data["components"][n];
                    ensure!(
                        data["pages"] == 2
                            && part["key"] == key
                            && part["type"] == ty
                            && part["hidden"] == false
                            && part["missing"] == false
                            && ui::slot_number(data, n) == Some(slot),
                        "Wrong {query} slot at {step}"
                    );
                    if expanded {
                        let source = &data["added"]["companion"];
                        ensure!(
                            data["focusSlot"] == 9
                                && data["added"]["key"] == key
                                && data["detail"]["key"] == key
                                && source["slot"] == 8
                                && source["key"] == source_key,
                            "Missing paired component receipt"
                        );
                        if particles {
                            ensure!(data["added"]["particleDefaults"]==json!({"playOnAwake":false,"loop":false})
                                && c.notice=="Added Particle System and Renderer · Undo in Unity","Missing emitter defaults");
                        } else {
                            ensure!(source["playOnAwake"] == false && source["clipAssigned"] == false
                                && c.notice == "Added Audio Source and Audio Echo Filter · Undo in Unity",
                                "Missing silent source receipt");
                        }
                    } else {
                        ensure!(data["added"].is_null() && data["focusSlot"].is_null());
                    }
                    (Some(key), Some(slot))
                } else {
                    (None, None)
                };
                let draft = c.field.as_ref();
                ensure!(draft.is_none_or(|d| d.command["op"] == "search"
                    && c.accepts(&d.ticket)
                    && d.error.is_none()
                    && d.input.read(cx).text.is_empty()));
                let tag = match step {
                    "open" | "reopen" => Some("component-search"),
                    "pick" | "fresh" => Some(pair_tag),
                    "filter" | "renderer" => Some("component-fold"),
                    "previous" => Some("inspector-prev"),
                    "source" => Some("component-read-source"),
                    "emitter" => Some("component-read-emitter"),
                    _ if reviewing => Some(if stale {
                        "component-cancel"
                    } else {
                        "component-confirm"
                    }),
                    _ => None,
                };
                let hits = e.lab_targets.borrow();
                let visible = c.scroll.bounds();
                let mut pointer = None;
                if let Some(tag) = tag {
                    let Some(rect) = hits.get(tag) else {
                        if reviewing || matches!(step, "source" | "filter" | "emitter" | "renderer") {
                            c.scroll.scroll_to_bottom();
                        } else {
                            c.scroll.scroll_to_top_of_item(1);
                        }
                        cx.notify();
                        return Ok(None);
                    };
                    if !visible.contains(&rect.center()) {
                        let offset = c.scroll.offset();
                        c.scroll.set_offset(point(
                            offset.x,
                            offset.y + visible.center().y - rect.center().y,
                        ));
                        cx.notify();
                        return Ok(None);
                    }
                    if matches!(step, "open" | "reopen" | "pick" | "confirm" | "previous") {
                        pointer = Some(rect.center());
                    }
                }
                ensure!(
                    !hits.contains_key("component-add")
                        && !hits.contains_key("component-required")
                        && !hits.contains_key("component-ui-child")
                        && !hits.contains_key("component-urp") && !hits.contains_key(other_tag),
                    "Alternative Add exposed at {step}"
                );
                if hits.contains_key("component-confirm") != (reviewing && !stale)
                    || (stale && hits.contains_key(pair_tag))
                {
                    return Ok(None);
                }
                if reviewing && !stale {
                    let mut y = visible.top();
                    for &tag in labels {
                        let Some(rect) = hits.get(tag) else {
                            return Ok(None);
                        };
                        ensure!(
                            rect.size.width >= px(90.)
                                && rect.size.height >= px(9.)
                                && rect.top() >= y - px(1.)
                                && visible.contains(&rect.center()),
                            "Clipped or unordered {tag} at {step}"
                        );
                        y = rect.bottom();
                    }
                    ensure!(
                        hits["component-confirm"].top() >= y && hits.contains_key("component-cancel"),
                        "Incomplete review controls"
                    );
                } else if labels.iter().any(|tag| hits.contains_key(tag)) {
                    return Ok(None);
                }
                let focus = if reviewing {
                    c.picker.mounted(Spot::Review)
                } else if listed {
                    c.picker.mounted(Spot::Row(index))
                } else {
                    Some(pane.clone())
                };
                let Some(focus) = focus else { return Ok(None) };
                if matches!(step, "cancel" | "escape") {
                    retired = Some(c.token.clone().context("Missing review ticket")?);
                }
                let trace = json!({"step":step,"owner":e.state["selection"]["id"],"revision":e.state["revision"],"dirty":created,
                                "sceneSet":scope,"review":grant.map(|q|&q[pair_key]),"confirm":hits.contains_key("component-confirm"),
                                "click":pointer.is_some(),"row":(listed||reviewing).then_some(index),"stale":stale,
                                "page":data["page"],"count":data["count"],"key":key,"slot":slot,"expanded":expanded,"search":null});
                Ok(Some((
                    draft.map(|d| d.input.clone()),
                    focus,
                    pointer,
                    trace,
                )))
            })??;
            if let Some(ready) = ready {
                if capture {
                    capture = false;
                    if particles {
                        println!("MAGS_PARTICLE_PAIR_CAPTURE {step}");
                    } else {
                        println!("MAGS_AUDIO_PAIR_CAPTURE {step}");
                    }
                    std::io::stdout().flush()?;
                    wait(cx, hold).await;
                    continue;
                }
                break ready;
            }
        };
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Unexpected active window at {step}"
            );
            if let Some(f) = &field {
                ensure!(
                    f.read(cx).focus_handle().is_focused(w) && !f.read(cx).composition_pending()
                );
                f.update(cx, |input, cx| {
                    input.replace_text_in_range(None, query, w, cx)
                });
                ensure!(f.read(cx).text == query && !f.read(cx).composition_pending());
                row["search"] = json!(f.read(cx).text);
            } else {
                ensure!(focus.is_focused(w), "Unexpected picker focus at {step}");
            }
            row["focus"] = json!(if searching {
                "field"
            } else if reviewing {
                "review"
            } else if listed {
                "row"
            } else {
                "pane"
            });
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
            } else if searching || step == "ctrl-3" {
                w.dispatch_keystroke(
                    Keystroke::parse(if searching { "enter" } else { "ctrl-3" }).unwrap(),
                    cx,
                );
            } else if !matches!(step, "race" | "filter" | "source" | "renderer" | "emitter") {
                let key = match step {
                    "cancel" | "escape" | "dismiss" => "escape",
                    "review" | "legacy" | "stale" | "fresh" => "enter",
                    "down" => "down",
                    "home" => "home",
                    _ => anyhow::bail!("Unbound control"),
                };
                let keystroke = Keystroke::parse(key).unwrap();
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
                w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
            }
            Ok(())
        })??;
    }
    println!("MAGS_ENUM_DONE");
    Ok(())
}
