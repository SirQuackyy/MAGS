//! Exercise real render targets in a disposable checkout. Never send OS input.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollEvent};

mod restore;

fn live_source() -> &'static str {
    if std::env::var("MAGS_FORGE_TEST").is_ok_and(|s| s.starts_with("impact-")) {
        "Assets/00  Forge impact.glb"
    } else if std::env::var("MAGS_FORGE_TEST").as_deref() == Ok("live") {
        "Assets/00  Forge lantern.glb"
    } else {
        "Assets/00  Forge proof.glb"
    }
}
pub(super) fn live_lab(root: &Path) -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("forge-variants")
        && std::env::var("MAGS_FORGE_TEST").as_deref().is_ok_and(|v| {
            matches!(
                v,
                "live" | "live-recheck" | "impact-import" | "impact-inspect" | "impact-replace"
            )
        })
        && root.file_name().is_some_and(|n| n == "Lab")
        && root.join("Library/allow-forge-check").is_file()
        && root.join("Assets/North Pier.unity").is_file()
        && root.join(live_source()).is_file()
}

impl StudioApp {
    pub(in crate::app::editor) fn check_variants(&mut self, cx: &mut Context<Self>) {
        if !self.manual_writes()
            || self.editor.lab.is_none()
            || self.backend.studio().is_some()
            || (std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
                && !self.editor.lab.as_deref().is_some_and(live_lab))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let task = std::env::var("MAGS_FORGE_TEST").unwrap_or_default();
    let live = matches!(
        task.as_str(),
        "live" | "live-recheck" | "impact-import" | "impact-inspect" | "impact-replace"
    );
    if live {
        cx.background_executor()
            .timer(Duration::from_millis(3500))
            .await;
        if this
            .update(cx, |app, cx| {
                let e = &mut app.editor;
                if !e.lab.as_deref().is_some_and(live_lab)
                    || !e.connected
                    || e.state["dirty"] != false
                    || e.state["activeScene"] != "Assets/North Pier.unity"
                    || e.state["assetVerify"] != true
                    || e.state["playing"] != false
                    || e.picture.is_none()
                    || !e.files.iter().any(|p| p == Path::new(live_source()))
                {
                    return false;
                }
                e.inspect_asset(PathBuf::from(live_source()), cx);
                true
            })
            .ok()
            != Some(true)
        {
            cx.update(|app| app.quit());
            return;
        }
    }
    let rapid = task.starts_with("catalog-rapid-");
    let restore = task.starts_with("catalog-restore");
    let seed = match task.as_str() {
        "catalog-restore-base" | "catalog-restore-replace" | "catalog-restore-remove" => Some(restore::WEST),
        "catalog-restore-insert" => Some("Assets/East/Lantern.glb"),
        "catalog-rapid-west" | "catalog-rapid-discard" => Some("Assets/West/Lantern.glb"),
        "catalog-rapid-tower" | "catalog-rapid-import" => Some("Assets/Tower/Signal.glb"),
        "catalog-rapid-port" => Some("Assets/Port/Beacon.glb"),
        "catalog-rapid-east" => Some("Assets/East/Lantern.glb"),
        "catalog-west" | "catalog-replace" => Some("Assets/West/Lantern.glb"),
        "catalog-east" => Some("Assets/East/Lantern.glb"),
        "catalog-tower" => Some("Assets/Tower/Signal.glb"),
        "catalog-port" => Some("Assets/Port/Beacon.glb"),
        _ => None,
    };
    let catalog = task.starts_with("catalog-");
    if catalog {
        cx.background_executor()
            .timer(Duration::from_millis(900))
            .await;
        if this
            .update(cx, |app, cx| {
                if !app.manual_writes()
                    || app.editor.connected
                    || app.backend.studio().is_some()
                    || !app
                        .editor
                        .lab
                        .as_ref()
                        .is_some_and(|p| p.join(".git/mags-catalog-fixture").is_file()
                            && (!restore || restore::fixture(p))
                            && (!rapid || p.join(".git/mags-rapid-fixture").is_file()))
                {
                    return false;
                }
                if let Some(path) = seed {
                    app.open_variants(PathBuf::from(path), cx);
                }
                true
            })
            .ok()
            != Some(true)
        {
            cx.update(|app| app.quit());
            return;
        }
    }
    if task == "catalog-restore" && !restore::prepare(&this, cx).await {
        cx.update(|app| app.quit());
        return;
    }
    let steps: &[&str] = match task.as_str() {
        "catalog-restore" => restore::STEPS,
        "catalog-restore-base" | "catalog-restore-insert" => &["first", "variant-stage", "finish"],
        "catalog-restore-replace" => &["variant-discard", "variant-confirm", "second", "variant-stage", "finish"],
        "catalog-restore-remove" => &["variant-discard", "variant-confirm", "finish"],
        "catalog-rapid-west" => &[
            "first", "variant-stage", "variant-approve", "cancel",
            "variant-discard", "cancel", "finish",
        ],
        "catalog-rapid-tower" => &["second", "variant-stage", "finish"],
        "catalog-rapid-port" => &["third", "variant-stage", "finish"],
        "catalog-rapid-east" => &["first", "variant-stage", "finish"],
        "catalog-rapid-pages" => &[
            "forge", "next-staged", "prev-staged", "next-staged",
            "reload-staging", "resume", "finish",
        ],
        "catalog-rapid-discard" => &["variant-discard", "variant-confirm", "finish"],
        "catalog-rapid-import" => &["variant-approve", "variant-confirm", "finish"],
        "catalog-west" | "catalog-port" => &[
            "first",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "catalog-tower" | "catalog-replace" => &[
            "second",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "catalog-east" => &[
            "third",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "catalog-pages" => &[
            "forge",
            "approved-list",
            "inspect-approval",
            "all-approvals",
            "approved-next",
            "inspect-approval",
            "all-approvals",
            "refresh-list",
            "approved-prev",
            "inspect-middle",
            "all-approvals",
            "inspect-last",
            "all-approvals",
            "finish",
        ],
        "catalog-stale" => &[
            "forge",
            "approved-list",
            "approved-next",
            "inspect-approval",
            "refresh-approval",
            "inspect-approval",
            "older-approval",
            "newer-approval",
            "all-approvals",
            "finish",
        ],

        "live" | "impact-import" => &[
            "open",
            "orbit",
            "second",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "verify",
            "finish",
        ],
        "mesh-audit" => &[
            "open",
            "audit",
            "audit-hero",
            "audit-character",
            "third",
            "audit",
            "audit-environment",
            "audit",
            "finish",
        ],
        "mesh-texture" => &[
            "open",
            "resize-preview",
            "maps",
            "orbit",
            "second",
            "maps",
            "wire",
            "wire",
            "third",
            "resize-preview",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "mesh-original" => &["open", "geometry", "orbit", "geometry", "finish"],
        "mesh-layout" => &[
            "open", "geometry", "uv-flags", "uv-size", "uv-size", "uv-1", "second", "orbit",
            "uv-0", "geometry", "finish",
        ],
        "impact-inspect" => &[
            "open",
            "scan-files",
            "scan-unity",
            "usage-next",
            "usage-back",
            "grid",
            "finish",
        ],
        "impact-replace" => &[
            "open",
            "third",
            "variant-stage",
            "scan-unity",
            "compare-import",
            "compare-import",
            "variant-approve",
            "variant-confirm",
            "verify",
            "scan-unity",
            "finish",
        ],
        "live-recheck" => &["open", "grid", "verify", "finish"],
        "stage" => &[
            "open",
            "second",
            "orbit",
            "zoom",
            "grid",
            "wire",
            "third",
            "wire",
            "variant-stage",
            "variant-approve",
            "cancel",
            "finish",
        ],
        "approve" => &[
            "open",
            "compare",
            "compare",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "retry-payload" => &[
            "forge",
            "approved-list",
            "inspect-approval",
            "retry-approval",
            "all-approvals",
            "finish",
        ],
        "missing-payload" => &[
            "forge",
            "approved-list",
            "inspect-approval",
            "all-approvals",
            "finish",
        ],
        "missing-original" => &[
            "forge",
            "approved-list",
            "inspect-approval",
            "orbit",
            "older-approval",
            "newer-approval",
            "all-approvals",
            "finish",
        ],
        "archive-pending" => &[
            "open",
            "third",
            "variant-stage",
            "variant-approve",
            "open-history",
            "back-to-take",
            "variant-discard",
            "variant-confirm",
            "finish",
        ],
        "archive-image" => &[
            "image",
            "open",
            "open-history",
            "fill",
            "back-to-take",
            "finish",
        ],
        "archive-audio" => &[
            "audio",
            "open",
            "open-history",
            "play",
            "back-to-take",
            "finish",
        ],
        "archive" => &[
            "open",
            "orbit",
            "open-history",
            "newer-approval",
            "older-approval",
            "compare-import",
            "compare-import",
            "back-to-take",
            "finish",
        ],
        "receipt" => &["open", "finish"],
        "replace" => &[
            "open",
            "first",
            "orbit",
            "variant-stage",
            "compare-import",
            "compare-import",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "new-source" => &[
            "open",
            "third",
            "variant-stage",
            "compare-import",
            "compare-import",
            "variant-discard",
            "variant-confirm",
            "finish",
        ],
        "stale" => &[
            "forge",
            "resume",
            "variant-discard",
            "variant-confirm",
            "finish",
        ],
        "mip-preview" => &[
            "image", "open", "mip-finer", "resize-preview", "mip-coarser", "alpha", "mip-coarser",
            "compare", "compare", "mip-finer", "mip-finer", "resize-preview", "finish",
        ],
        "channel-preview" => &[
            "image", "open", "red", "green", "blue", "alpha", "compare", "compare", "rgba", "finish",
        ],
        "tile-preview" => &[
            "image", "open", "tile-mode", "compare", "second", "third",
            "tile-mode", "tile-mode", "third", "variant-stage", "finish",
        ],
        "tile-resume" => &[
            "image", "open", "compare", "compare", "variant-approve", "variant-confirm","finish",
        ],
        "tile-receipt" => &["image","open","tile-mode","finish"],
        "approve-image" => &[
            "image",
            "open",
            "third",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        "image" => &[
            "image",
            "open",
            "resize-preview",
            "fill",
            "second",
            "fill",
            "resize-preview",
            "variant-stage",
            "variant-discard",
            "variant-confirm",
            "finish",
        ],
        "audio-cue" => &["audio", "open", "cue", "compare", "compare", "finish"],
        "audio" => &[
            "audio",
            "open",
            "play",
            "second",
            "variant-stage",
            "variant-approve",
            "variant-confirm",
            "finish",
        ],
        _ => &[],
    };
    for (n, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if live {
                2300
            } else if catalog && n > 0 {
                550
            } else if n == 0 {
                1900
            } else {
                1000
            }))
            .await;
        // Slow first GPU draws and background file checks may outlast the
        // observation interval. Wait for a rendered target without retrying a click.
        let k = match step {
            "orbit" | "zoom" | "play" => "preview",
            _ => step,
        };
        for _ in 0..60 {
            let ready = this.update(cx, |app, cx| {
                let e = &app.editor;
                let v = &e.variants;
                let painted = matches!(step, "forge" | "open" | "image" | "audio" | "finish")
                    || if step == "cue" {
                        v.viewer.as_ref().is_some_and(|viewer| viewer.read(cx).cue_point(0.4).is_some())
                    } else {
                        e.lab_targets.borrow().contains_key(k)
                    };
                v.error
                    || (painted
                        && (task != "catalog-restore" || step != "finish"
                            || e.lab_targets.borrow().contains_key("staged-removed"))
                        && v.audit.as_ref().is_none_or(|a| a.result.is_some())
                        && v.busy.is_none()
                        && (v.set.is_none() || v.ready(cx)))
            });
            if ready.unwrap_or(true) {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
        if task == "catalog-restore" && step == "back-to-staged" && !restore::wait(n, cx).await {
            break;
        }
        if task == "catalog-stale" && step == "inspect-approval" && n == 3 {
            println!("MAGS_WAIT_FOR_SECOND_EDITOR");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            let signal = Path::new("second-editor-ready");
            for _ in 0..700 {
                if signal.is_file() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            if !signal.is_file() {
                break;
            }
        }
        if step == "retry-approval" {
            // The fixture supplies the exact local object while this view stays
            // open. Wait for its acknowledgement and send one click only.
            let waiting = this
                .update(cx, |app, _| {
                    let v = &app.editor.variants;
                    v.archive_only
                        && v.busy.is_none()
                        && v.set.is_none()
                        && v.archive_error.is_some()
                        && app
                            .editor
                            .lab_targets
                            .borrow()
                            .contains_key("retry-approval")
                })
                .unwrap_or(false);
            if !waiting {
                break;
            }
            println!("MAGS_WAIT_FOR_LOCAL_OBJECT");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            let signal = Path::new("local-object-ready");
            for _ in 0..100 {
                if signal.is_file() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            if !signal.is_file() {
                break;
            }
        }
        let Ok(Some((handle, target))) = this.update(cx, |app, cx| {
            let e = &app.editor;
            if !app.manual_writes()
                || e.lab.is_none()
                || app.backend.studio().is_some()
                || e.connected!=live
                || (live && (!e.lab.as_deref().is_some_and(live_lab) || e.state["dirty"]!=false || e.state["playing"]!=false || e.state["activeScene"]!="Assets/North Pier.unity" || e.picture.is_none()))
            {
                return None;
            }
            let v = &e.variants;
            let view = v.viewer.as_ref().map(|x| x.read(cx));
            let sample = view.map(|v| v.review_sample());
            let t = v.set.as_ref().map(|set| &set.takes[v.selected]);
            let mut targets = e.lab_targets.borrow_mut();
            let hit = targets.get(k).copied();
            let selected = e
                .project
                .selected()
                .and_then(|s| s.file_name())
                .and_then(|s| s.to_str());
            let expected = match task.as_str() {
                "live" | "live-recheck" | "impact-import" | "impact-inspect" | "impact-replace" => Path::new(live_source()).file_name()?.to_str()?,
                "audio" | "audio-cue" | "archive-audio" => "04  Pier chime.wav",
                "archive-image" | "approve-image" | "image" | "channel-preview" | "mip-preview" | "tile-preview" | "tile-resume" | "tile-receipt" => "01  Pier before.png",
                _ => "03  Lantern.glb",
            };
            let geometry=t.and_then(|t| t.report.as_ref()).map(|r|{
                let map=r.geometry.channel(v.geometry.channel);
                let stats=&map.stats;
                json!({"channel":map.number,"sets":r.geometry.maps.len(),"open":v.geometry.open, "flags":v.geometry.flags, "large":v.geometry.large,
                    "mapped":stats.mapped,"faces":stats.faces,"tiled":stats.tiled,"collapsed":stats.collapsed,
                    "normals":stats.missing_normals,"partial":stats.partial})
            });
            let mut trace = json!({
                "catalog":v.shelf.as_ref().map(|s|s.sample()),"origin":v.source,
                "previous_page":targets.contains_key("approved-prev"),"next_page":targets.contains_key("approved-next"),
                "standalone":v.archive_only,"source":v.source.as_deref().and_then(Path::file_name).and_then(|n| n.to_str()),
                "archived":v.archived(),"archive_error":v.archive_error.as_ref().map(|e| &e.message),
                "stage":targets.contains_key("variant-stage"),"verify":targets.contains_key("verify"),
                "audit":v.audit.as_ref().map(|a|json!({"tier":format!("{:?}",a.tier),"sha":a.sha,"findings":a.result.as_ref().and_then(|r|r.as_ref().ok()).map(|r|r.issues.iter().map(|i|&i.code).collect::<Vec<_>>())})),
                "blends":t.and_then(|t| t.report.as_ref()).map(|r| r.blends),
                "cutouts":t.and_then(|t| t.report.as_ref()).map(|r| r.cutouts),
                "geometry":geometry,
                "usage":v.usage.sample(), "step":step, "file":selected, "take":t.map(|t|t.title), "sha":t.map(|t|&t.sha),
                "enlarged":v.enlarged, "pixels":view.and_then(|v|v.variant_pixels()),
                "height":targets.get("preview").map(|b|f32::from(b.size.height)),
                "view":sample, "wire":view.is_some_and(|v|v.wireframe()), "busy":v.busy.is_some(),
                "pending":v.history.pending.as_ref().map(|p|&p.item.sha256),
                "receipt":v.history.receipts.first().map(|(_,r)|&r.commit),
                "current":v.history.current, "history":v.history.receipts.len(),
                "confirm":v.decision.pending.is_some(), "error":v.error, "message":v.notice,
                "maps":view.is_some_and(|v|v.variant_maps()),"grid":view.is_some_and(|v|v.variant_grid()),"live":e.connected,"seq":e.picture.as_ref().map(|p|p.seq),"unity":v.unity.as_ref().map(|u|&u.note),
                "ready":v.ready(cx),"scene":e.cached.is_some(), "fill":v.fill, "approve":targets.contains_key("variant-approve")
            });
            trace["plane"] = json!(format!("{:?}",v.plane));
            if task == "audio-cue" {
                trace["cue"] = json!(view.map(|viewer| viewer.review_playhead()));
            }
            if task == "mip-preview" {
                trace["mip"] = json!(t.and_then(|take| take.mips.as_ref()).map(|mips| {
                    let level = mips.level(v.mip);
                    (level, mips.size(level))
                }));
            }
            trace["planes_ready"] = json!(t.is_some_and(|take|take.channels.is_some()));
            trace["tile"] = json!(v.set.as_ref().is_some_and(|s|s.tiling));
            trace["tile_toggle"] = json!(targets.contains_key("tile-mode"));
            trace["caption"] = json!(t.map(|t|&t.info));
            trace["window_height"] = json!(app.nav.window_height);
            trace["stage_bottom"] = json!(targets.get("variant-stage").map(|b|f32::from(b.origin.y + b.size.height)));
            trace["approve_bottom"] = json!(targets.get("variant-approve").map(|b|f32::from(b.origin.y + b.size.height)));
            trace["confirm_bottom"] = json!(targets.get("variant-confirm").map(|b|f32::from(b.origin.y + b.size.height)));
            if rapid || restore {
                trace["staged_list"] = json!(v.shelf.as_ref().and_then(|s| s.staged_sample()));
                trace["prompt"] = json!(v.decision.pending.map(|a| format!("{a:?}")));
                trace["pending_id"] = json!(v.history.pending.as_ref().map(|p| p.item.id));
                trace["next_staged"] = json!(targets.contains_key("next-staged"));
                trace["prev_staged"] = json!(targets.contains_key("prev-staged"));
            }
            if restore {
                trace["revision"] = json!(v.history.pending.as_ref().map(|p| p.item.revision));
                trace["viewed"] = json!(targets.contains_key("staged-viewed"));
                trace["updated"] = json!(targets.contains_key("staged-updated"));
                trace["removed"] = json!(targets.contains_key("staged-removed"));
                trace["back"] = json!(targets.contains_key("back-to-staged"));
            }
            println!("MAGS_FORGE {trace}");
            targets.clear();
            if catalog {
                if !e.lab.as_ref()?.join(".git/mags-catalog-fixture").is_file()
                    || (restore && !restore::fixture(e.lab.as_ref()?))
                    || (rapid && !e.lab.as_ref()?.join(".git/mags-rapid-fixture").is_file())
                    || seed.is_some_and(|p|v.source.as_deref()!=Some(Path::new(p))) {return None;}
            } else if matches!(task.as_str(), "missing-original" | "missing-payload" | "retry-payload") {
                if v.source.as_deref().is_some_and(|p| p != Path::new("Assets/03  Lantern.glb"))
                    || step.starts_with("variant-") || e.lab.as_ref()?.join("Assets/03  Lantern.glb").exists()
                { return None; }
            } else if !matches!(step, "audio" | "image" | "finish") && selected != Some(expected) {
                return None;
            }
            if live && e.project.selected()!=Some(Path::new(live_source())){return None;}
            if step.starts_with("variant-")
                && (app.tab != Tab::Forge
                    || v.source.as_deref() != seed.map(Path::new).or_else(||e.project.selected())
                    || v.busy.is_some()
                    || v.error
                    || t.is_none())
            {
                return None;
            }
            let target = match step {
                "forge" => point(px(335.),px(508.)),
                "open" => point(px(767.), px(702.)),
                "image" => point(px(280.), px(592.)),
                "audio" => point(px(280.), px(665.)),
                "cue" if app.tab == Tab::Forge => view?.cue_point(0.4)?,
                "finish" => return None,
                "play" => {
                    let b = hit?;
                    point(b.origin.x + px(28.), b.origin.y + b.size.height - px(18.))
                }
                _ => hit?.center(),
            };
            Some((e.windows.main?, target))
        }) else {
            break;
        };
        if task == "catalog-restore" && step == "resume" {
            if !restore::resume(&this, cx, n).await { break; }
            continue;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            let button = MouseButton::Left;
            let mov = |position, pressed_button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button,
                    modifiers: Default::default(),
                })
            };
            w.dispatch_event(mov(target, None), cx);
            if step == "zoom" {
                w.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: target,
                        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(60.))),
                        ..Default::default()
                    }),
                    cx,
                );
            } else if rapid && matches!(step,
                "variant-approve" | "variant-discard" | "next-staged" | "prev-staged"
            ) {
                // Two full GPUI clicks at the original painted center. No timer,
                // draw, cursor movement or event-loop turn between the releases.
                // A new paint would repopulate the targets cleared above.
                let started = Instant::now();
                for click_count in 1..=2 {
                    w.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button,
                            position: target,
                            click_count,
                            first_mouse: false,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button,
                            position: target,
                            click_count,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    if let Ok(observation) = this.read_with(cx, |app, _| {
                        let e = &app.editor;
                        let v = &e.variants;
                        json!({
                            "index":n, "step":step, "click":click_count,
                            "elapsed_us":started.elapsed().as_micros() as u64,
                            "center":[f32::from(target.x),f32::from(target.y)],
                            "repainted":!e.lab_targets.borrow().is_empty(),
                            "busy":v.busy.is_some(), "error":v.error,
                            "pending":v.history.pending.as_ref().map(|p| &p.item.sha256),
                            "pending_id":v.history.pending.as_ref().map(|p| p.item.id),
                            "origin":v.source, "live":e.connected,
                            "prompt":v.decision.pending.map(|a| format!("{a:?}")),
                            "staged_list":v.shelf.as_ref().and_then(|s| s.staged_sample()),
                        })
                    }) {
                        println!("MAGS_FORGE_RAPID {observation}");
                    }
                }
            } else {
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position: target,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                let mut position = target;
                if step == "orbit" {
                    position.x += px(52.);
                    w.dispatch_event(mov(position, Some(button)), cx);
                }
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            w.dispatch_event(mov(point(px(440.), px(302.)), None), cx);
        });
    }
    cx.update(|app| app.quit());
}
