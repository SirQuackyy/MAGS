//! Passive bounds and redacted, digest-only observations for the disconnected
//! Review replay. No text, paths, raw headers or hidden fields go into its log.
use super::*;
use gpui::{canvas, px, Bounds, Pixels, Stateful};
use studio_core::golden::sha256_hex;

pub(super) fn measure(
    control: Stateful<Div>,
    action: Action,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    if std::env::var("MAGS_CHECK_JSON_REPORT").as_deref() != Ok("1") {
        return control;
    }
    let id = match action {
        Action::First => "json-first",
        Action::Last => "json-last",
        Action::Next => "json-next",
        Action::Root => "json-root",
        Action::Json => "json-switch",
        Action::Up => "json-up",
        Action::Open(index) if index % ROWS == 0 => "json-field",
        _ => return control,
    };
    let owner = cx.entity().downgrade();
    control.relative().child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, w, cx| {
                let mask = w.content_mask().bounds;
                let Some(entity) = owner.upgrade() else {
                    return;
                };
                let app = entity.read(cx);
                if app.editor.lab.is_some()
                    && app.backend.studio().is_none()
                    && !app.editor.connected
                    && bounds.size.width >= px(10.)
                    && bounds.size.height >= px(10.)
                    && bounds.origin.x + px(1.) >= mask.origin.x
                    && bounds.origin.y + px(1.) >= mask.origin.y
                    && bounds.origin.x + bounds.size.width
                        <= mask.origin.x + mask.size.width + px(1.)
                    && bounds.origin.y + bounds.size.height
                        <= mask.origin.y + mask.size.height + px(1.)
                {
                    app.editor.lab_targets.borrow_mut().insert(id, bounds);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl Document {
    pub(in crate::app::editor) fn lab_first_field(&self) -> Request {
        self.request(Action::Open(0))
    }

    pub(in crate::app::editor) fn lab_receipt(&self) -> Value {
        let normalized = self.current().0.to_string();
        let chunk = self
            .json
            .as_ref()
            .map(|pages| sha256_hex(pages[self.page].as_bytes()));
        serde_json::json!({
            "path": self.path, "page": self.page, "pages":self.pages(),
            "json":self.json.is_some(), "hidden": self.hidden,
            "valueSha256":sha256_hex(normalized.as_bytes()), "chunkSha256":chunk,
        })
    }
}
