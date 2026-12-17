//! An in-process drag can only prefill the normal move form. The AssetDatabase
//! review and the explicit commit stay on the existing, receipt-bound path.
use super::*;
use gpui::{AppContext, Stateful};
use std::sync::Weak;

pub(in crate::app::editor::project) struct AssetDrag {
    source: PathBuf,
    preview: Weak<()>,
    epoch: String,
    revision: u64,
    channel: async_channel::WeakSender<(Operation, Instant)>,
    window: gpui::AnyWindowHandle,
}

struct Badge(String);
impl gpui::Render for Badge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
            .w(px(204.))
            .px_2()
            .py_1()
            .rounded_md()
            .shadow_md()
            .bg(rgb(0x284e9c))
            .text_color(rgb(0xffffff))
            .text_xs()
            .child(div().truncate().child(self.0.clone()))
            .child("Drop on a folder to review")
    }
}

fn proposal(source: &Path, folder: &Path) -> Option<PathBuf> {
    if !folder.starts_with("Assets")
        || !source.starts_with("Assets")
        || source.to_str().is_none()
        || folder.to_str().is_none()
    {
        return None;
    }
    let target = folder.join(source.file_name()?);
    // Reject normalization surprises (including literal backslashes on Unix).
    let checked = destination(source, &wire(&target)).ok()?;
    (checked == target).then_some(checked)
}

impl AssetDrag {
    pub(in crate::app::editor::project) fn source(e: &Editor, w: &Window) -> Option<Self> {
        let p = e.project.peek.as_ref()?;
        if !p.can_rename()
            || !e.project_move_available()
            || e.project.form.is_some()
            || e.capture
            || e.lower != Panel::Project
        {
            return None;
        }
        Some(Self {
            source: p.path.clone(),
            preview: Arc::downgrade(&p.request),
            epoch: e.asset_epoch()?,
            revision: e.state["assetRevision"].as_u64()?,
            channel: e.link.as_ref()?.send.downgrade(),
            window: w.window_handle(),
        })
    }
    fn current(&self, e: &Editor, w: &Window) -> bool {
        let Some(now) = Self::source(e, w) else {
            return false;
        };
        w.is_window_active()
            && now.window == self.window
            && self.source == now.source
            && self.preview.ptr_eq(&now.preview)
            && self.epoch == now.epoch
            && self.revision == now.revision
            && self.channel.upgrade().is_some_and(|old| {
                !old.is_closed()
                    && now
                        .channel
                        .upgrade()
                        .is_some_and(|new| old.same_channel(&new))
            })
    }
    pub(in crate::app::editor::project) fn tile(self, tile: Stateful<Div>) -> Stateful<Div> {
        tile.tooltip(crate::app::perf::tip(
            "Drag onto a folder to review a move".to_owned(),
        ))
        .on_drag(self, |value, _, _, cx| {
            cx.new(|_| {
                Badge(
                    value
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            })
        })
    }
    pub(in crate::app::editor::project) fn folder(
        tile: Stateful<Div>,
        folder: PathBuf,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        let over = folder.clone();
        tile.drag_over::<Self>(move |style, source, w, _| {
            if w.window_handle() == source.window && proposal(&source.source, &over).is_some() {
                style.bg(rgb(0x3465c7)).text_color(rgb(0xffffff))
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |s, source: &Self, w, cx| {
            if !s.editor_unobstructed() || s.tab != Tab::Home || !source.current(&s.editor, w) {
                return;
            }
            let Some(target) = proposal(&source.source, &folder) else {
                return;
            };
            s.open_asset_move(Some(target), w, cx);
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_valid_folder_drops_can_open_a_preserving_move() {
        let src = Path::new("Assets/Models/Pier mast.glb");
        for (folder, expected) in [
            ("Assets", "Assets/Pier mast.glb"),
            ("Assets/Models/V2", "Assets/Models/V2/Pier mast.glb"),
            ("Assets/灯", "Assets/灯/Pier mast.glb"),
        ] {
            assert_eq!(
                proposal(src, Path::new(folder)).as_deref(),
                Some(Path::new(expected))
            );
        }
        for folder in [
            "",
            "Assets/Models",
            "Assets/MODELS",
            "Assets/../Other",
            "Assets/.git",
            "Assets/hidden.",
            "Assets/Bad:Name",
            "Assets2",
            "/Assets",
            "Packages",
        ] {
            assert!(proposal(src, Path::new(folder)).is_none(), "{folder}");
        }
        for source in [
            "Packages/Prefab.prefab",
            "Assets/Code.cs",
            "Assets/Mat.mat.meta",
            "Assets/Scene.unity",
        ] {
            assert!(proposal(Path::new(source), Path::new("Assets/New")).is_none());
        }
    }
}
