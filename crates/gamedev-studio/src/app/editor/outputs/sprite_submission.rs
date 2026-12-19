//! Submit the selected recorded image with its assigned blueprint asset.
use super::*;

impl StudioApp {
    pub(in crate::app) fn set_recorded_sprite_task(
        &mut self,
        task: Option<studio_core::engine::recorded_sprite::SpriteTask>,
        cx: &mut Context<Self>,
    ) {
        self.editor.outputs.sprite_task = task;
        cx.notify();
    }
}

impl Browser {
    pub(super) fn sprite_submission_controls(
        &self,
        item: &Item,
        scope: &Option<OutputScope>,
        owner: Option<crate::app::decisions::Owner>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let b = self;
        let task = b.sprite_task.as_ref()?;
        let index = b.files.iter().position(|shown| shown.same(item))?;
        task.source(index)?;
        let expected_sha = item.expected_sha.as_ref()?;
        let mut footer = col()
            .flex_none()
            .border_t_1()
            .border_color(rgb(LINE))
            .p_2()
            .gap_1()
            .child(section("SUBMIT FOR REVIEW"));
        if b.pending.is_some() {
            return Some(footer.child(label("Waiting for submission receipt…")));
        }
        if !b
            .loaded
            .as_ref()
            .is_some_and(|loaded| &loaded.sha == expected_sha)
            || b.loading
        {
            return Some(footer.child(label("Verify the selected sprite before submitting.")));
        }

        let owner = Arc::new(owner?);
        let visit = Arc::downgrade(&b.decision_visit);
        footer = footer.child(label("Choose the blueprint asset this sprite fulfills."));
        let mut choices = col()
            .id("sprite-submission-options")
            .gap_1()
            .max_h(px(110.))
            .overflow_y_scroll();
        for (asset, title) in task.assets() {
            let item = item.clone();
            let asset = asset.clone();
            let visit = visit.clone();
            let owner = owner.clone();
            let button = crate::widgets::primary(
                SharedString::from(format!("submit-recorded-sprite-{asset}")),
                format!("Submit · {title} ({asset})"),
                BLUE,
            )
            .text_color(rgb(crate::widgets::theme::TEXT));
            choices = choices.child(button.on_click(OutputScope::click(
                scope,
                cx,
                move |app, window, cx| {
                    if !window.is_window_active()
                        || cx.active_window() != Some(window.window_handle())
                        || window.pending_input().is_some()
                        || !app.editor_unobstructed()
                    {
                        return;
                    }
                    if let Some(studio) = owner.resolve(app) {
                        app.submit_sprite_output(studio, &item, &visit, index, &asset, cx);
                    }
                },
            )));
        }
        Some(footer.child(choices))
    }
}

impl StudioApp {
    fn submit_sprite_output(
        &mut self,
        studio: Arc<studio_core::engine::Studio>,
        shown: &Item,
        visit: &std::sync::Weak<()>,
        index: usize,
        asset: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let b = &mut self.editor.outputs;
        let Some(task) = b.sprite_task.clone() else {
            return;
        };
        let Some(sha) = shown.expected_sha.clone() else {
            return;
        };
        if b.pending.is_some()
            || b.loading
            || !visit.ptr_eq(&Arc::downgrade(&b.decision_visit))
            || !b.chosen.as_ref().is_some_and(|item| item.same(shown))
            || !b.loaded.as_ref().is_some_and(|loaded| loaded.sha == sha)
            || !b.files.get(index).is_some_and(|item| item.same(shown))
        {
            return;
        }
        let path = shown.rel.clone();
        let asset = asset.to_owned();
        let token = Arc::new(());
        b.pending = Some(token.clone());
        b.decision_notice = None;
        let work = self.backend.rt.spawn(async move {
            studio
                .submit_recorded_sprite(&task, index, &asset, (&path, &sha))
                .await
        });
        let visit = visit.clone();
        cx.notify();
        cx.spawn(async move |app, cx| {
            let result = work.await.unwrap_or_else(|error| Err(error.into()));
            let _ = app.update(cx, |app, cx| {
                if !scope.reviewing(app) {
                    return;
                }
                let b = &mut app.editor.outputs;
                if !b
                    .pending
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &token))
                {
                    return;
                }
                b.pending = None;
                match result {
                    Ok(item) if visit.ptr_eq(&Arc::downgrade(&b.decision_visit)) => {
                        app.inspect_submission(item, cx);
                    }
                    Ok(item) => {
                        b.decision_notice = Some(format!("Submission #{} saved in Review", item.id))
                    }
                    Err(error) => b.decision_notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
