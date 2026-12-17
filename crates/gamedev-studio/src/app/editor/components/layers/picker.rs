//! Stage changes locally. Apply (or Enter) sends the entire reviewed mask
//! through the same ticket, exact component and revision as other fields.
use super::*;

pub(in crate::app::editor::components) fn picker(
    draft: &field::Draft,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Div> {
    let command = &draft.command;
    if command["kind"] != KIND {
        return None;
    }
    let names = table(command)?;
    let before = signed(&command["previousMask"])? as u32;
    let staged = parse(&draft.input.read(cx).text).ok().map(|v| v as u32);
    let mut controls = shell::row().child(div().flex_1().min_w_0().truncate().text_xs().child(
        staged.map_or_else(
            || "Check layer numbers".to_string(),
            |mask| format!("{} of 32   ·   0x{mask:08X}", mask.count_ones()),
        ),
    ));
    for (id, title, action) in [
        ("component-layers-all", "All 32", Pick::All),
        ("component-layers-none", "None", Pick::None),
    ] {
        let field = draft.input.clone();
        controls =
            controls.child(button(id, title, MUTED).on_click(
                cx.listener(move |s, _, _, cx| s.stage_component_layer(&field, action, cx)),
            ));
    }
    let mut list = div()
        .id("component-layer-options")
        .flex()
        .flex_col()
        .max_h(px(200.))
        .overflow_y_scroll();
    for (bit, name) in names.iter().enumerate() {
        let name = name.as_str()?;
        let label = if name.is_empty() { "Unnamed" } else { name };
        let on = staged.map(|mask| mask & (1u32 << bit) != 0);
        let field = draft.input.clone();
        let was_on = before & (1u32 << bit) != 0;
        let entry = shell::row()
            .id(("component-layer-option", bit))
            .flex_none()
            .h(px(25.))
            .px_2()
            .rounded_sm()
            .when(on == Some(true), |d| d.bg(rgb(0x304d79)))
            .tooltip(crate::app::perf::tip(format!("Layer {bit}  ·  {label}")))
            .child(div().w(px(18.)).child(match on {
                Some(true) => "✓",
                Some(false) => "–",
                None => "?",
            }))
            .child(shell::label(format!("#{bit}")).w(px(32.)))
            .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
            .when(on.is_some_and(|now| now != was_on), |d| {
                d.child(shell::label(if was_on { "Remove" } else { "Add" }).text_color(rgb(ACCENT)))
            });
        let entry = if on.is_some() {
            entry
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x385789)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.stage_component_layer(&field, Pick::Bit(bit), cx)
                }))
        } else {
            entry.opacity(0.55)
        };
        list = list.child(entry);
    }
    Some(div().flex().flex_col().gap_1().child(controls).child(list))
}
