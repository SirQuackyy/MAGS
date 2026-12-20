//! Unity thumbnail requests used by a planned Scene Dressing placement.
use super::*;

#[derive(Clone)]
pub(in crate::app) struct Source {
    root: PathBuf,
    epoch: String,
    connection: async_channel::WeakSender<(Operation, Instant)>,
}

impl Source {
    pub(in crate::app) fn current(&self, app: &StudioApp) -> bool {
        app.dressing_thumbnail_source(&self.root)
            .is_some_and(|now| {
                self.epoch == now.epoch
                    && self
                        .connection
                        .upgrade()
                        .zip(now.connection.upgrade())
                        .is_some_and(|(old, new)| old.same_channel(&new))
            })
    }

    pub(in crate::app) async fn fetch(
        self,
        prefab: PathBuf,
        request: std::sync::Weak<()>,
    ) -> Result<Arc<RenderImage>> {
        let active = || {
            request.strong_count() > 0
                && self
                    .connection
                    .upgrade()
                    .is_some_and(|send| !send.is_closed())
        };
        ensure!(active(), "Preview closed");
        ensure!(
            prefab
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("prefab")),
            "Expected a Unity prefab"
        );
        let guid = project::settings::identity(&self.root, &prefab)
            .ok_or_else(|| anyhow::anyhow!("Unity prefab identity unavailable"))?;
        let (image, _, _) =
            outputs::dock_thumbnail(self.root.clone(), self.epoch.clone(), prefab, guid, active)
                .await?;
        image.ok_or_else(|| anyhow::anyhow!("Unity prefab thumbnail unavailable"))
    }
}

impl StudioApp {
    pub(in crate::app) fn dressing_thumbnail_source(&self, root: &Path) -> Option<Source> {
        let editor = &self.editor;
        let link = editor.link.as_ref()?;
        if !editor.connected
            || link.send.is_closed()
            || link.root != root
            || editor.state["playing"] != false
            || editor.state["assetThumbnails"] != true
        {
            return None;
        }
        let epoch = editor.state["epoch"]
            .as_str()
            .filter(|value| !value.is_empty())?;
        Some(Source {
            root: root.to_owned(),
            epoch: epoch.to_owned(),
            connection: link.send.downgrade(),
        })
    }
}
