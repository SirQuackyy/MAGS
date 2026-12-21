//! Hand off to the current Editor. An unsuccessful handoff must never be
//! reinterpreted as permission to start a second Editor on the same project.
use super::*;
use std::path::Path;
use studio_core::unity::UnityBridge;

#[derive(Debug, PartialEq)]
enum Route {
    Attach,
    Wait,
    Launch,
}

fn route(bridge: &UnityBridge, connected: bool) -> Route {
    if bridge.is_online() {
        return Route::Attach;
    }
    if connected
        || bridge.is_busy()
        || bridge
            .project
            .join("Temp/UnityLockfile")
            .try_exists()
            .unwrap_or(true)
    {
        return Route::Wait;
    }
    Route::Launch
}

// An attached Editor may restart while its stale hierarchy is still displayed.
// In particular, legacy handshakes have no epoch. Never ping a substituted PID.
fn expected_heartbeat(bridge: &UnityBridge, peer: &Peer) -> bool {
    bridge.project == peer.project
        && bridge.heartbeat().is_some_and(|h| {
            h.pid == peer.pid
                && h.unity_version == peer.version
                && Path::new(&h.project_path).is_absolute()
                && Path::new(&h.project_path).canonicalize().ok().as_ref() == Some(&peer.project)
        })
}

fn matches_session(session: &EditorSession, epoch: Option<&str>, pinned: Option<u32>) -> bool {
    session.pid > 0
        && session.pid <= i32::MAX as u32
        && pinned.is_none_or(|pid| pid == session.pid)
        && epoch.is_none_or(|e| !e.is_empty() && session.epoch.as_deref() == Some(e))
        && session.validate().is_ok()
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mags_focus_unity(pid: i32, canonical_project_path: *const std::ffi::c_char) -> i32;
    fn mags_unity_is_active(pid: i32) -> i32;
}

#[cfg(target_os = "macos")]
fn activate(pid: u32, project: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(project.as_os_str().as_bytes())?;
    // GPUI foreground task. The helper checks the bundle and the process's
    // own project argument and retains no pointer to path.
    match unsafe { mags_focus_unity(pid.try_into()?, path.as_ptr()) } {
        1 => Ok(()),
        0 => anyhow::bail!("macOS could not switch to Unity. Use the app switcher."),
        _ => anyhow::bail!(
            "The running Unity project could not be verified. Check the Editor window."
        ),
    }
}
#[cfg(not(target_os = "macos"))]
fn activate(_: u32, _: &Path) -> Result<()> {
    anyhow::bail!("This project is already open. Switch to its Unity window.")
}

fn active(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    // Only returns true for the exact running application accepted above.
    unsafe {
        mags_unity_is_active(pid as i32) == 1
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        false
    }
}

impl StudioApp {
    pub(in crate::app) fn open_editor_project(&mut self, cx: &mut Context<Self>) {
        self.open_editor_project_checked(cx, |_, _, _| true);
    }

    // A field handoff belongs to the precise Inspector card that initiated it.
    // Revalidate that owner after the asynchronous attach, before activating
    // Unity. The generic project button has no component dependency.
    pub(super) fn open_editor_project_checked(
        &mut self,
        cx: &mut Context<Self>,
        current: impl Fn(&Self, &gpui::App, gpui::AnyWindowHandle) -> bool + 'static,
    ) {
        if !self.editor_visible() || !self.editor_unobstructed() || self.editor.opening_unity {
            return;
        }
        let Some(window) = cx.active_window() else {
            return;
        };
        if !current(self, cx, window) {
            return;
        }
        let e = &mut self.editor;
        let owner = self.backend.studio();
        let lab = e.lab.clone();
        #[cfg(debug_assertions)]
        let simulated = input_check::fallback::simulated_pid(e).filter(|_| owner.is_none());
        #[cfg(not(debug_assertions))]
        let simulated: Option<u32> = None;
        let pinned = if let Some(pid) = simulated {
            Some(pid)
        } else if let Some(path) = &lab {
            if !cfg!(all(debug_assertions, target_os = "macos"))
                || owner.is_some()
                || std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("open-unity")
                || !path.join(".mags-disposable").is_file()
                || !path.join("Assets/Editor/PierLab.cs").is_file()
                || !path.join("Assets/North Pier.unity").is_file()
                || !e.connected
            {
                return;
            }
            let Some(pid) = std::env::var("MAGS_FOCUS_PID")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|&p| p > 0)
            else {
                return;
            };
            Some(pid)
        } else {
            None
        };
        let Some(root) = lab
            .clone()
            .or_else(|| owner.as_ref().map(|s| s.paths.root.clone()))
        else {
            return;
        };
        if e.link.as_ref().is_some_and(|link| link.root != root) {
            e.message = "Project changed. Reconnect before opening Unity.".into();
            cx.notify();
            return;
        }
        let expected = e.peer.clone();
        if e.connected && expected.is_none() {
            e.message = "Reconnect to verify the attached Editor.".into();
            cx.notify();
            return;
        }
        let session = e.keys.clone();
        let epoch = e.state["epoch"].as_str().map(str::to_owned);
        let connected = e.connected || pinned.is_some() || expected.is_some();
        let checked = expected.clone();
        e.opening_unity = true;
        #[cfg(debug_assertions)]
        {
            e.unity_focus_requests += 1;
        }
        e.message = "Checking the Unity project…".into();
        cx.notify();
        let backend = self.backend.clone();
        let original = owner.as_ref().map(Arc::downgrade);
        let path = root.clone();
        let check = backend.rt.spawn(async move {
            let canonical = path.canonicalize().map_err(|_| "Project unavailable.")?;
            let bridge = UnityBridge::new(&canonical, None);
            match route(&bridge, connected) {
                Route::Wait => {
                    Err("Unity may still be using this project. Wait for it to reconnect.")
                }
                Route::Attach => {
                    if checked
                        .as_ref()
                        .is_some_and(|peer| !expected_heartbeat(&bridge, peer))
                    {
                        return Err("Editor changed. Reconnect before switching.");
                    }
                    let editor = EditorSession::attach(&canonical).await.map_err(|_| {
                        "Unity is busy or its identity changed. Reconnect and try again."
                    })?;
                    if checked.as_ref().is_some_and(|peer| {
                        editor.pid != peer.pid
                            || editor.epoch != peer.epoch
                            || editor.version != peer.version
                    }) {
                        return Err("Editor changed. Reconnect before switching.");
                    }
                    Ok(Some((canonical, editor)))
                }
                Route::Launch => Ok(None),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let pending = this.update(cx, |app,cx| {
                if !Arc::ptr_eq(&session,&app.editor.keys) {return None;}
                let studio = app.backend.studio();
                let same=scene_dispatch::same_project(
                    &root,app.editor.lab.as_deref(),original.as_ref(),
                    studio.as_ref().map(|s|(s.paths.root.as_path(),s))
                );
                let card_current=current(app,cx,window);
                let e = &mut app.editor;
                e.opening_unity=false;
                cx.notify();
                if !card_current {
                    e.message="Inspector or focus changed. Reopen the field before switching.".into();
                    return None;
                }
                if !same || cx.active_window()!=Some(window)
                    || e.peer != expected || (connected && !e.connected)
                    || e.legacy || e.link.as_ref().is_some_and(|link|link.root!=root) {
                    e.message="Project or focus changed. Open Unity again when ready.".into();
                    return None;
                }
                match result {
                    Ok(Ok(Some((canonical,editor)))) => {
                        if !matches_session(&editor,epoch.as_deref(),pinned)
                            || e.state["epoch"].as_str()!=epoch.as_deref()
                            || root.canonicalize().ok().as_deref()!=Some(canonical.as_path()) {
                            e.message="Editor changed. Reconnect before switching.".into();
                            return None;
                        }
                        #[cfg(debug_assertions)]
                        if simulated.is_some() {
                            // Always consume a synthetic handoff here, even if the
                            // marker changed after verification. Never call the OS.
                            e.message="Fixture handoff verified · activation suppressed".into();
                            println!("MAGS_STILL_HANDOFF verified");
                            return None;
                        }
                        if let Err(err)=activate(editor.pid,&canonical) {
                            e.message=err.to_string();
                            return None;
                        }
                        e.opening_unity=true;
                        e.message="Switching to Unity…".into();
                        return Some(editor)
                    }
                    Ok(Ok(None)) if pinned.is_none() && route(&UnityBridge::new(&root,None),e.connected)==Route::Launch => {
                        let Some(project) = studio else {return None};
                        e.opening_unity=true;
                        e.message="Opening this project in Unity…".into();
                        let start=app.backend.rt.spawn(async move {project.open_in_unity(None,None).await.is_ok()});
                        let key=session.clone();
                        cx.spawn(async move |this,cx| {
                            let launched=matches!(start.await,Ok(true));
                            if launched {
                                cx.background_executor().timer(Duration::from_secs(5)).await;
                            }
                            let _=this.update(cx,|app,cx| {
                                let e = &mut app.editor;
                                if Arc::ptr_eq(&key,&e.keys) {
                                    e.opening_unity=false;
                                    if !e.connected {
                                        e.message = if launched {
                                            "Unity launch requested. Waiting for the project…"
                                        } else {
                                            "Unity could not open. Check the Editor and project version."
                                        }.into();
                                    }
                                    cx.notify();
                                }
                            });
                        }).detach();
                    }
                    Ok(Err(msg))=>e.message=msg.into(),
                    _=>e.message="Could not verify the project. Reconnect before opening Unity.".into(),
                }
                None
            });
            let Ok(Some(editor))=pending else {return};
            let mut confirmed=false;
            for _ in 0..25 {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                if active(editor.pid) {
                    confirmed=matches_session(&editor,epoch.as_deref(),pinned);
                    break;
                }
            }
            let _=this.update(cx, |app,cx| {
                let studio = app.backend.studio();
                let same=scene_dispatch::same_project(
                    &root,app.editor.lab.as_deref(),original.as_ref(),
                    studio.as_ref().map(|s|(s.paths.root.as_path(),s))
                );
                let e = &mut app.editor;
                if !Arc::ptr_eq(&session,&e.keys) {return;}
                e.opening_unity=false;
                e.message = if confirmed && same && e.peer==expected
                    && (!connected || e.connected) && e.state["epoch"].as_str()==epoch.as_deref() {
                    "Unity is active"
                } else {
                    "Switch not confirmed. Check the Unity window."
                }.into();
                cx.notify();
            });
        }).detach();
    }
}

#[test]
fn attached_missing_or_unverifiable_projects_never_launch_a_second_editor() {
    let dir = tempfile::tempdir().unwrap();
    let b = UnityBridge::new(dir.path(), None);
    assert_eq!(route(&b, false), Route::Launch);
    assert_eq!(route(&b, true), Route::Wait);
    std::fs::create_dir(dir.path().join("Temp")).unwrap();
    std::fs::write(dir.path().join("Temp/UnityLockfile"), []).unwrap();
    assert_eq!(route(&b, false), Route::Wait);
    std::fs::create_dir_all(b.mailbox()).unwrap();
    let heartbeat = b.mailbox().join("heartbeat.json");
    std::fs::write(&heartbeat, "broken").unwrap();
    assert_eq!(route(&b, false), Route::Wait);
    std::fs::write(
        &heartbeat,
        json!({"utcMs":now(),"pid":56,"protocol":1,"projectPath":"wrong"}).to_string(),
    )
    .unwrap();
    assert_eq!(route(&b, false), Route::Attach);
}

#[test]
fn legacy_handoff_rejects_a_changed_process_project_or_version_before_ping() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap();
    let b = UnityBridge::new(&project, None);
    let mut peer = Peer {
        project: project.clone(),
        pid: 23,
        version: "Fixture".into(),
        epoch: None,
        screenshot: false,
        shader_preview: false,
        shader_scene_mesh: false,
    };
    std::fs::create_dir_all(b.mailbox()).unwrap();
    assert!(!expected_heartbeat(&b, &peer));
    std::fs::write(
        b.mailbox().join("heartbeat.json"),
        json!({"protocol":1, "pid":23, "projectPath":project,
               "unityVersion":"Fixture", "utcMs":now()})
        .to_string(),
    )
    .unwrap();
    assert!(expected_heartbeat(&b, &peer));
    peer.pid += 1;
    assert!(!expected_heartbeat(&b, &peer));
    peer.pid -= 1;
    peer.version = "Other".into();
    assert!(!expected_heartbeat(&b, &peer));
    peer.version = "Fixture".into();
    peer.project.push("elsewhere");
    assert!(!expected_heartbeat(&b, &peer));
}
