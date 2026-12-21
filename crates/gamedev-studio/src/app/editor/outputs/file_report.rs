//! A file report describes the selected bytes. It never substitutes for
//! verified review data or imports a file. An explicit Blender handoff opens a verified copy.
use super::*;
use std::fs::{File, Metadata};
use std::sync::Weak;
mod blender;
#[cfg(debug_assertions)]
pub(super) mod input;
#[cfg(test)]
mod tests;

pub(super) const LIMIT_MIB: u64 = 512;
const MIB: u64 = 1024 * 1024;

pub(super) enum Selection {
    Loaded(Loaded),
    Oversized(u64),
}

pub(super) fn inspect_selection(item: &Item, active: impl Fn() -> bool) -> Result<Selection> {
    ensure!(active(), "Selection changed");
    // Only the selected file may provide its metadata. An oversized comparison
    // or sidecar must never supply a size for a different primary file.
    let meta = item.file()?.symlink_metadata()?;
    ensure!(meta.is_file(), "Unavailable file");
    if meta.len() > LIMIT_MIB * MIB {
        return Ok(Selection::Oversized(meta.len()));
    }
    inspect_active(item, active).map(Selection::Loaded)
}

pub(super) struct Snapshot {
    pub(super) path: PathBuf,
    pub(super) file: File,
    pub(super) bytes: u64,
    pub(super) input: Vec<u8>,
    pub(super) sha: String,
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec())
            != (b.dev(), b.ino(), b.ctime(), b.ctime_nsec())
        {
            return false;
        }
    }
    a.is_file()
        && b.is_file()
        && a.len() == b.len()
        && a.modified().ok() == b.modified().ok()
        && a.created().ok() == b.created().ok()
}

// Shared by preview decoding and explicit handoff. Recheck the descriptor
// against the in-root regular file before reading and after the last block.
pub(super) fn read(
    item: &Item,
    active: impl Fn() -> bool,
    limit_mib: u64,
    decode: bool,
) -> Result<Snapshot> {
    ensure!(active(), "Selection changed");
    let path = item.file()?;
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "Unavailable output");
    let bytes = meta.len();
    ensure!(
        bytes <= limit_mib * MIB,
        "Over {limit_mib} MiB · open in its authoring tool"
    );
    let mut file = File::open(&path)?;
    let check = |file: &File| -> Result<()> {
        ensure!(
            same_file(&meta, &file.metadata()?)
                && item.file()? == path
                && same_file(&meta, &path.symlink_metadata()?),
            "Output changed while reading"
        );
        Ok(())
    };
    check(&file)?;
    let exact_audio = decode && item.expected_sha.is_some() && item.category() == "Audio";
    ensure!(!exact_audio || bytes <= 16 * MIB, "Saved audio exceeds the 16 MiB preview limit");
    let keep = if exact_audio || bytes <= 4096 || (decode && item.category() == "Image" && bytes <= 64 * MIB) {
        bytes as usize
    } else if decode && crate::app::levelgen::is_saved_level(&item.rel) {
        if bytes <= crate::app::levelgen::SAVED_LEVEL_PREVIEW_LIMIT {
            bytes as usize
        } else {
            0
        }
    } else if decode && item.category() == "Text" {
        65536
    } else {
        0
    };
    let mut input = Vec::new();
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut seen = 0;
    loop {
        ensure!(active(), "Selection changed");
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        seen += n as u64;
        ensure!(seen <= bytes, "Output changed while reading");
        hash.update(&buf[..n]);
        input.extend_from_slice(&buf[..n.min(keep - input.len())]);
    }
    ensure!(seen == bytes, "Output changed while reading");
    check(&file)?;
    if bytes <= 4096 {
        if let Some((_, size)) = studio_core::gitops::inspection::lfs_pointer(&input) {
            anyhow::bail!("Git LFS pointer only · {size} bytes expected. Check Workspace → LFS, restore the file and refresh.");
        }
    }
    let sha: String = hash.finalize().iter().map(|v| format!("{v:02x}")).collect();
    ensure!(item.expected_sha.as_ref().is_none_or(|expected| *expected == sha),
        "Recorded capture file changed · generate a new preview to inspect it");

    Ok(Snapshot {
        path,
        file,
        bytes,
        input,
        sha,
    })
}

impl Item {
    // Project has an existing catch-all Unity filter. Review names only
    // recognized Unity extensions as Unity assets.
    pub(super) fn display_kind(&self) -> &'static str {
        match self.category() {
            "Unity" => match self.extension().as_str() {
                "unity" | "unitypackage" | "prefab" | "asset" | "mat" | "anim" | "controller"
                | "overridecontroller" | "asmdef" | "shadergraph" | "vfx" | "playable" => "Unity",
                "blend" | "max" | "ma" | "mb" | "obj" | "dae" | "usd" | "usdz" => "3D source",
                "psd" | "psb" | "kra" | "ase" | "aseprite" | "clip" | "ai" | "svg" => "Art source",
                "als" | "flp" | "rpp" | "aif" | "aiff" | "mid" => "Audio source",
                _ => "File",
            },
            other => other,
        }
    }

    pub(super) fn can_render(&self, kind: AssetKind) -> bool {
        match kind {
            AssetKind::Model | AssetKind::Animation => self.category() == "3D",
            AssetKind::Audio => self.category() == "Audio",
            AssetKind::Sprite => false,
            AssetKind::Ui => self.review.as_ref().is_some_and(|r| {
                r.previews
                    .iter()
                    .any(|p| p.extension().is_some_and(|x| x == "png"))
            }),
            AssetKind::Vfx => self
                .review
                .as_ref()
                .is_some_and(|r| r.previews.first().is_some_and(|p| category(p) == "Image")),
        }
    }

    fn format(&self) -> String {
        let ext = self.extension();
        if !ext.is_empty() && ext.len() <= 24 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            format!("{}  ·  {}", self.display_kind(), ext.to_ascii_uppercase())
        } else {
            self.display_kind().to_owned()
        }
    }

    fn reason(&self) -> &'static str {
        match self.display_kind() {
            "3D source" => "This format has no geometry viewer. Export GLB, glTF or FBX for orbit and wireframe controls.",
            "Art source" => "This source format has no canvas preview. Export a PNG to inspect colors and transparency.",
            "Audio source" => "This format has no audio preview. Export a WAV to inspect the waveform and listen.",
            "Unity" if self.unity_thumbnail() => "A thumbnail needs the matching Unity Editor in Edit Mode with asset previews enabled.",
            "Unity" => "This Unity asset has no standalone preview. Inspect it in the project’s Unity Editor.",
            "Video" => "Frame sampling is unavailable for this format on this platform.",
            "Image" => "This image could not be decoded within the preview limits.",
            _ => "No preview decoder is available for this file type. Inspect it manually in a trusted application.",
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    #[cfg(debug_assertions)]
    painted: std::rc::Rc<std::cell::RefCell<Option<Value>>>,
    pub(super) oversized: Option<u64>,
    owner: Arc<()>,
    checking: bool,
    blender_open: bool,
    note: &'static str,
}

impl State {
    fn owns(&self, ticket: &Weak<()>) -> bool {
        ticket.ptr_eq(&Arc::downgrade(&self.owner))
    }
}

// Check exactly the path and bytes shown on the card. A same-size replacement,
// moved worktree, pointer or symlink must never be handed to the file manager.
fn verify(
    item: &Item,
    original: &Path,
    bytes: u64,
    sha: &str,
    active: impl Fn() -> bool,
) -> Result<PathBuf> {
    Ok(verified_snapshot(item, original, bytes, sha, active)?.path)
}

fn verified_snapshot(
    item: &Item,
    original: &Path,
    bytes: u64,
    sha: &str,
    active: impl Fn() -> bool,
) -> Result<Snapshot> {
    ensure!(
        item.file()? == original && original.symlink_metadata()?.len() == bytes,
        "The file changed"
    );
    let fresh = read(item, active, LIMIT_MIB, false)?;
    ensure!(
        fresh.path == original
            && fresh.bytes == bytes
            && fresh.sha == sha
            && fresh
                .path
                .to_str()
                .is_some_and(|p| !p.chars().any(char::is_control)),
        "Refresh the file report"
    );
    Ok(fresh)
}

fn included_image(item: &Item, data: &Loaded) -> Option<Item> {
    item.decision_target()?;
    let image = data.included.iter().find(|f| {
        let path = Path::new(&f.name);
        path.file_name()
            .is_some_and(|name| name == path.as_os_str())
            && !f.name.contains('\\')
            && category(path) == "Image"
            && f.bytes <= 64 * MIB
    })?;
    Some(item.attachment(image))
}

impl Browser {
    pub(super) fn show_file_report(&self) -> bool {
        !self.loading
            && !self.scan
            && self.viewer.is_none()
            && (self.report.oversized.is_some()
                || self
                    .loaded
                    .as_ref()
                    .is_some_and(|d| {
                        d.photo.is_none() && d.text.is_none() && d.json_report.is_none() && d.level.is_none()
                    }))
    }

    pub(super) fn file_report(
        &self,
        item: &Item,
        width: f32,
        local_actions: bool,
        blender_available: bool,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Stateful<Div> {
        let data = self.loaded.as_ref();
        let bytes = self
            .report
            .oversized
            .or_else(|| data.map(|d| d.bytes))
            .unwrap_or_default();
        let kind = item.format();
        let length = format!("{bytes} bytes");
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .max_w(px(456.))
            .mx_auto()
            .rounded_md()
            .bg(rgb(0x272d38))
            .p_3()
            .child(label("FILE REPORT"))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(kind.clone()),
            )
            .child(length.clone());
        if let Some(data) = data {
            let grouping = if width > 330. {
                32
            } else if width > 195. {
                16
            } else {
                8
            };
            let lines = data
                .sha
                .as_bytes()
                .chunks(grouping)
                .map(|line| String::from_utf8_lossy(line).into_owned())
                .collect::<Vec<_>>();
            let digest = div()
                .font_family("Menlo")
                .text_xs()
                .children(lines.iter().map(|line| div().child(line.clone())));
            #[cfg(debug_assertions)]
            let digest = input::observe(
                digest,
                &self.report,
                kind,
                length,
                lines,
                item.reason(),
                local_actions,
            );
            card = card
                .child(label(item.reason()))
                .child(label("SHA-256 of the inspected file"))
                .child(digest);
            let owner = Arc::downgrade(&self.report.owner);
            let copy = owner.clone();
            let mut actions =
                row()
                    .flex_wrap()
                    .child(
                        tool("output-copy-hash", "Copy SHA-256", false).on_click(cx.listener(
                            move |s, _, _, cx| {
                                if !s.owns_report(&copy) || s.editor.lab.is_some() {
                                    return;
                                }
                                let b = &mut s.editor.outputs;
                                if let Some(file) = &b.loaded {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        file.sha.clone(),
                                    ));
                                    b.report.note = "Copied the snapshot digest.";
                                    cx.notify();
                                }
                            },
                        )),
                    );
            if self.report.checking {
                actions = actions.child(label("Rechecking the file…"));
            } else if data.archive.is_none() && self.error.is_none() && !self.confirm && self.pending.is_none() {
                let title = if cfg!(target_os = "macos") {
                    "Show in Finder"
                } else {
                    "Copy file path"
                };
                if item.extension() == "blend" {
                    if self.report.blender_open {
                        actions = actions.child(label("Review copy open in Blender"));
                    } else if blender_available {
                        let check = owner.clone();
                        actions = actions.child(
                            tool("output-open-blender", "Open copy in Blender", true)
                                .tooltip(crate::app::perf::tip("Use Save As in Blender to retain edits"))
                                .on_click(cx.listener(move |s, _, _, cx| s.open_report_in_blender(&check, cx))),
                        );
                    }
                }
                let check = owner.clone();
                actions =
                    actions
                        .child(tool("output-reveal", title, true).on_click(
                            cx.listener(move |s, _, _, cx| s.handoff_report(&check, cx)),
                        ));
            }
            if local_actions && !self.confirm && self.pending.is_none() {
                card = card.child(actions);
            }
            // Only offer an image in the verified import set. Never infer a
            // render from a neighboring name or open a report-supplied path.
            if let Some(selected) =
                included_image(item, data).filter(|_| !self.confirm && self.pending.is_none())
            {
                card = card.child(repeat::measure(
                    "output-report-image",
                    tool("output-report-image", "Inspect included image", false)
                        .tooltip(crate::app::perf::tip(selected.name()))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.owns_report(&owner) {
                                s.select_output(selected.clone(), cx);
                            }
                        })),
                    cx,
                ));
            }
        } else {
            card = card.child(div().text_color(rgb(WARN))
                .child(format!("Above the {LIMIT_MIB} MiB preview limit. Size only. Contents and SHA-256 unchecked.")));
        }
        if !self.report.note.is_empty() {
            card = card.child(label(self.report.note));
        }
        div()
            .id("output-file-report")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .child(card)
    }
}

impl StudioApp {
    fn owns_report(&self, owner: &Weak<()>) -> bool {
        let b = &self.editor.outputs;
        self.tab == Tab::Review
            && self.editor_visible()
            && self.editor_unobstructed()
            && b.root.is_some()
            && b.root == self.output_root()
            && b.report.owns(owner)
            && b.show_file_report()
            && b.loaded.is_some()
            && !b.confirm
            && b.pending.is_none()
    }

    fn handoff_report(&mut self, owner: &Weak<()>, cx: &mut Context<Self>) {
        if !self.owns_report(owner) || self.editor.lab.is_some() || cfg!(test) {
            return;
        }
        let b = &mut self.editor.outputs;
        if b.report.checking || b.error.is_some() {
            return;
        }
        let (Some(item), Some(file)) = (b.chosen.clone(), b.loaded.as_ref()) else {
            return;
        };
        let (path, bytes, sha) = (file.path.clone(), file.bytes, file.sha.clone());
        b.report.checking = true;
        b.report.note = "";
        cx.notify();
        let token = owner.clone();
        let worker = token.clone();
        cx.spawn(async move |this, cx| {
            let checked = cx
                .background_executor()
                .spawn(
                    async move { verify(&item, &path, bytes, &sha, || worker.strong_count() > 0) },
                )
                .await;
            let _ = this.update(cx, |s, cx| {
                if !s.editor.outputs.report.owns(&token) {
                    return;
                }
                s.editor.outputs.report.checking = false;
                cx.notify();
                if !s.owns_report(&token)
                    || s.editor.lab.is_some()
                    || s.editor.outputs.error.is_some()
                {
                    return;
                }
                let b = &mut s.editor.outputs;
                match checked {
                    Ok(path) => {
                        // macOS selects the file without opening it. Other
                        // platforms may log the full path on reveal failure.
                        #[cfg(target_os = "macos")]
                        cx.reveal_path(&path);
                        #[cfg(not(target_os = "macos"))]
                        {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                path.to_string_lossy().into_owned(),
                            ));
                            b.report.note = "Copied the verified file location.";
                        }
                    }
                    Err(_) => {
                        b.report.note = "File changed or unavailable. Refresh and review it again.";
                        b.error = Some(b.report.note.into());
                    }
                }
            });
        })
        .detach();
    }
}

impl StudioApp {
    pub(super) fn review_blender(&self) -> Option<&Path> {
        self.toolchain.as_ref()?.path_of("blender")
    }

    fn open_report_in_blender(&mut self, owner: &Weak<()>, cx: &mut Context<Self>) {
        if !self.owns_report(owner) || self.editor.lab.is_some() || cfg!(test) {
            return;
        }
        let Some(executable) = self.review_blender().map(Path::to_path_buf) else {
            return;
        };
        let b = &mut self.editor.outputs;
        if b.report.checking || b.report.blender_open || b.error.is_some() {
            return;
        }
        let (Some(item), Some(file)) = (b.chosen.clone(), b.loaded.as_ref()) else {
            return;
        };
        if item.extension() != "blend" || file.archive.is_some() {
            return;
        }
        let (path, bytes, sha) = (file.path.clone(), file.bytes, file.sha.clone());
        b.report.checking = true;
        b.report.note = "";
        cx.notify();
        let ticket = owner.clone();
        let active = ticket.clone();
        let copy = cx.background_executor().spawn(async move {
            blender::ReviewCopy::prepare(&item, &path, bytes, &sha, || active.strong_count() > 0)
        });
        cx.spawn(async move |this, cx| {
            let ready = copy.await;
            let process = this.update(cx, |s, cx| {
                if !s.editor.outputs.report.owns(&ticket) {
                    return None;
                }
                s.editor.outputs.report.checking = false;
                cx.notify();
                if !s.owns_report(&ticket) || s.editor.outputs.error.is_some() || s.review_blender() != Some(executable.as_path()) {
                    return None;
                }
                let b = &mut s.editor.outputs;
                let Ok(copy) = ready else {
                    b.report.note = "Unable to make a verified copy. Refresh and review the source.";
                    return None;
                };
                let runtime = &s.backend.rt;
                let _entered = runtime.enter();
                match copy.command(&executable).spawn() {
                    Ok(mut child) => {
                        b.report.blender_open = true;
                        b.report.note = "Use Save As in Blender to retain edits.";
                        Some(runtime.spawn(async move {
                            let result = child.wait().await.is_ok_and(|status| status.success());
                            drop(copy);
                            result
                        }))
                    }
                    Err(_) => {
                        b.report.note = "Could not open the Blender review copy.";
                        None
                    }
                }
            });
            let Ok(Some(process)) = process else { return };
            let success = process.await.unwrap_or(false);
            let _ = this.update(cx, |s, cx| {
                let report = &mut s.editor.outputs.report;
                if report.owns(&ticket) {
                    report.blender_open = false;
                    report.note = if success { "" } else { "Blender could not finish the review copy." };
                    cx.notify();
                }
            });
        }).detach();
    }
}
