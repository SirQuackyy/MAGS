//! A second disposable editor inserts, replaces and removes a staged row while
//! the first editor compares it. All user actions go through GPUI, including
//! activation of a focused Resume control with Enter and Space.
use super::*;

pub(super) const WEST: &str = "Assets/West/Lantern.glb";
pub(super) const STEPS: &[&str] = &[
    "forge",
    "next-staged",
    "next-staged",
    "next-staged",
    "next-staged",
    "next-staged",
    "next-staged",
    "next-staged",
    "next-staged",
    "resume-last",
    "back-to-staged",
    "resume",
    "back-to-staged",
    "resume",
    "back-to-staged",
    "finish",
];

pub(super) fn fixture(root: &Path) -> bool {
    root.join(".mags-disposable").is_file()
        && root.join(".git/mags-allow-forge").is_file()
        && root.join(".git/mags-catalog-fixture").is_file()
        && root.join(".git/mags-restore-fixture").is_file()
        && !root.join("ProjectSettings").exists()
        && root.file_name().is_some_and(|n| n == "Project")
        && std::env::current_dir().is_ok_and(|out| out.join("Project") == root)
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
}

fn populate(root: &Path) -> anyhow::Result<()> {
    ensure!(fixture(root), "Expected a new offline shelf fixture");
    let rows = forge::pending_sources(root)?;
    ensure!(
        rows.len() == 1 && rows[0].0.source == Path::new(WEST),
        "Expected only West"
    );
    let seed = forge::history(root, Path::new(WEST))?
        .pending
        .ok_or_else(|| anyhow::anyhow!("Missing preview seed"))?;
    let bytes = forge::staged_preview(root, &seed)?;
    // The fixture supplies byte-identical sources, so the real staging gate
    // can reuse the one GPUI-generated take without creating mock DB rows.
    for i in 0..26 {
        let origin = forge::Origin {
            source: format!("Assets/District-{i:02}/Lantern.glb").into(),
            ..seed.origin.clone()
        };
        forge::stage(root, &origin, AssetKind::Model, &bytes, &seed.item.sha256)?;
    }
    ensure!(
        forge::pending_sources(root)?.len() == 27,
        "Incomplete shelf fixture"
    );
    Ok(())
}

pub(super) async fn prepare(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> bool {
    let Ok(Some(root)) = this.update(cx, |app, _| app.editor.lab.clone()) else {
        return false;
    };
    match cx
        .background_executor()
        .spawn(async move { populate(&root) })
        .await
    {
        Ok(()) => true,
        Err(_) => {
            println!("MAGS_RESTORE_SETUP_FAILED");
            false
        }
    }
}

pub(super) async fn wait(index: usize, cx: &mut gpui::AsyncApp) -> bool {
    let action = match index {
        10 => "insert",
        12 => "replace",
        14 => "remove",
        _ => return false,
    };
    let signal = PathBuf::from(format!("restore-{action}-ready"));
    if signal.exists() {
        return false;
    }
    println!("MAGS_RESTORE_WAIT {action}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    for _ in 0..900 {
        if signal.is_file() {
            return true;
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
    false
}

pub(super) async fn resume(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    index: usize,
) -> bool {
    let key = match index {
        11 => "enter",
        13 => "space",
        _ => return false,
    };
    let Ok(Some((window, focus))) = this.update(cx, |app, _| {
        let e = &app.editor;
        let shelf = e.variants.shelf.as_ref()?;
        Some((e.windows.main?, shelf.restore_focus.clone()?))
    }) else {
        return false;
    };
    if cx
        .update_window(window, |_, w, cx| w.focus(&focus, cx))
        .is_err()
    {
        return false;
    }
    // GPUI installs the focused control's keyboard click handler on paint.
    cx.background_executor()
        .timer(Duration::from_millis(200))
        .await;
    cx.update_window(window, |_, w, cx| {
        if !focus.is_focused(w) {
            return false;
        }
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        w.dispatch_event(
            PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
        println!("MAGS_RESTORE_KEY {index} {key}");
        true
    })
    .unwrap_or(false)
}
