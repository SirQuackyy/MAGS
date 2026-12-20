use super::*;
use crate::app::editor::prefab_thumbnail::Source;
use crate::app::nav::Tab;

pub(super) struct Request {
    token: Arc<()>,
    source: Source,
    result: Option<Result<Arc<RenderImage>>>,
}

impl SceneDressingUi {
    pub(super) fn clear_prefab_preview(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(Ok(image)) = self.prefab_preview.take().and_then(|p| p.result) {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }

    fn active_prefab(&self) -> Option<&str> {
        let index = self.selected.unwrap_or(0);
        Some(&self.plan.as_ref()?.placements.get(index)?.prefab)
    }

    fn is_current_map(&self, expected: &Weak<RenderImage>) -> bool {
        self.map
            .as_ref()
            .is_some_and(|now| expected.ptr_eq(&Arc::downgrade(now)))
    }
}

impl StudioApp {
    pub(super) fn dressing_prefab_card(
        &self,
        prefab: &str,
        dock: Option<&PreviewScope>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let map = Arc::downgrade(self.dressing.map.as_ref()?);
        let owner = self.dressing_owner()?;
        let source = self.dressing_thumbnail_source(&owner.paths.root);
        let preview = self
            .dressing
            .prefab_preview
            .as_ref()
            .filter(|p| p.source.current(self));
        let Some(source) = source else {
            return Some(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Prefab preview needs the current Unity bridge in Edit Mode."),
            );
        };
        let prefab = prefab.to_owned();
        let dock = dock.cloned();
        let (label, id) = match preview.and_then(|p| p.result.as_ref()) {
            Some(Ok(_)) => ("Close prefab preview", "dr-close-prefab"),
            Some(Err(_)) => ("Retry prefab preview", "dr-retry-prefab"),
            None if preview.is_some() => ("Cancel preview", "dr-cancel-prefab"),
            None => ("Preview prefab", "dr-preview-prefab"),
        };
        let close = preview.is_some_and(|p| !matches!(p.result, Some(Err(_))));
        let rendered_request = self
            .dressing
            .prefab_preview
            .as_ref()
            .map(|p| Arc::downgrade(&p.token));
        let action = button(id, label, ACCENT).tab_index(0).on_click(cx.listener(
            move |app, _, window, cx| {
                let ui = &app.dressing;
                let right_view = dock
                    .as_ref()
                    .map_or(app.tab == Tab::SceneDressing, |scope| {
                        scope.current(app, window, cx)
                    });
                let same_request = match (&rendered_request, &ui.prefab_preview) {
                    (None, None) => true,
                    (Some(old), Some(now)) => old.ptr_eq(&Arc::downgrade(&now.token)),
                    _ => false,
                };
                if !right_view
                    || !window.is_window_active()
                    || cx.active_window() != Some(window.window_handle())
                    || !app.editor_unobstructed()
                    || !same_request
                    || !source.current(app)
                    || !app
                        .dressing_owner()
                        .is_some_and(|now| Arc::ptr_eq(&owner, &now))
                    || !ui.matches_probe(ui.target.read(cx).text.trim())
                    || !ui.is_current_map(&map)
                    || ui.active_prefab() != Some(prefab.as_str())
                {
                    return;
                }
                app.dressing.clear_prefab_preview(cx);
                if !close {
                    app.dressing_fetch_prefab(
                        source.clone(),
                        PathBuf::from(&prefab),
                        map.clone(),
                        cx,
                    );
                }
                cx.notify();
            },
        ));
        let card = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().flex_wrap().child(action));
        Some(match preview.map(|p| &p.result) {
            Some(Some(Ok(image))) => card
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("Unity prefab thumbnail"),
                )
                .child(dressing_image(image.clone(), 130.)),
            Some(Some(Err(_))) => {
                card.child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Unity could not preview this prefab. Its planned placement is unchanged.",
                ))
            }
            Some(None) => card.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Loading Unity thumbnail…"),
            ),
            None => card,
        })
    }

    fn dressing_fetch_prefab(
        &mut self,
        source: Source,
        path: PathBuf,
        map: Weak<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let token = Arc::new(());
        let ticket = Arc::downgrade(&token);
        let task = self
            .backend
            .rt
            .spawn(source.clone().fetch(path, ticket.clone()));
        self.dressing.prefab_preview = Some(Request {
            token,
            source,
            result: None,
        });
        cx.spawn(async move |app, cx| {
            let result = task.await.unwrap_or_else(|err| Err(err.into()));
            let _ = app.update(cx, |app, cx| {
                let ui = &app.dressing;
                let Some(p) = ui
                    .prefab_preview
                    .as_ref()
                    .filter(|p| ticket.ptr_eq(&Arc::downgrade(&p.token)))
                else {
                    return;
                };
                let current = p.source.current(app)
                    && ui.is_current_map(&map)
                    && app
                        .dressing_owner()
                        .is_some_and(|owner| ui.owner.ptr_eq(&Arc::downgrade(&owner)))
                    && ui.matches_probe(ui.target.read(cx).text.trim());
                if current {
                    if let Some(p) = app.dressing.prefab_preview.as_mut() {
                        p.result = Some(result);
                    }
                } else {
                    app.dressing.clear_prefab_preview(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
