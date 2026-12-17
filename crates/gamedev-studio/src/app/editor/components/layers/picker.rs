//! Stage changes locally. Apply (or Enter) sends the entire reviewed mask
//! through the same ticket, exact component and revision as other fields.
use super::*;

pub(in crate::app::editor::components) fn picker(
    draft: &field::Draft,
    cx: &mut Context<StudioApp>,
) -> Option<gpui::Div> {
    let command = &draft.command;
    let text = &draft.input.read(cx).text;
    let flags = command["kind"] == flags::KIND;
    let rendering = command["kind"] == render_mask::KIND;
    let named_only = flags || rendering;
    let (names, before, editable, staged) = if named_only {
        let table = if rendering {
            render_mask::mapping(&command["renderingReview"])?
        } else {
            flags::mapping(&command["flagEdit"])?
        };
        (
            table.slots,
            table.before,
            table.named,
            table.parse(text).ok(),
        )
    } else if command["kind"] == KIND {
        (
            table(command)?,
            signed(&command["previousMask"])? as u32,
            u32::MAX,
            parse(text).ok().map(|v| v as u32),
        )
    } else {
        return None;
    };
    let pair = collision::read(command, before as i32);
    let mut controls = shell::row().child(div().flex_1().min_w_0().truncate().text_xs().child(
        staged.map_or_else(
            || {
                if flags {
                    "Check flag numbers"
                } else {
                    "Check layer numbers"
                }
                .to_string()
            },
            |mask| {
                format!(
                    "{} of {}   ·   0x{mask:08X}",
                    (mask & editable).count_ones(),
                    editable.count_ones()
                )
            },
        ),
    ));
    for (id, title, action) in [
        (
            "component-layers-all",
            if named_only { "All named" } else { "All 32" },
            Pick::All,
        ),
        (
            "component-layers-none",
            if named_only { "Clear named" } else { "None" },
            Pick::None,
        ),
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
    if flags && command["flagEdit"]["version"] == 2 {
        let table = flags::mapping(&command["flagEdit"])?;
        for index in 0..table.groups.len() {
            let (name, combined) = table.group(index)?;
            let count = combined.count_ones();
            let selected = staged.map(|mask| (mask & combined).count_ones());
            let members = names
                .iter()
                .enumerate()
                .filter(|(bit, _)| combined & (1u32 << bit) != 0)
                .filter_map(|(_, member)| member.as_str())
                .collect::<Vec<_>>()
                .join(" + ");
            let field = draft.input.clone();
            let entry = shell::row()
                .id(("component-flag-group", index))
                .flex_none()
                .h(px(25.))
                .px_2()
                .rounded_sm()
                .when(selected == Some(count), |d| d.bg(rgb(0x304d79)))
                .tooltip(crate::app::perf::tip(format!("{name} · {members}")))
                .child(div().w(px(18.)).child(match selected {
                    Some(n) if n == count => "✓",
                    Some(0) => "–",
                    Some(_) => "◩",
                    None => "?",
                }))
                .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                .child(shell::label(match selected {
                    Some(n) if n == count => format!("{n}/{count} · Clear"),
                    Some(n) => format!("{n}/{count} · Set all"),
                    None => "Check flags".into(),
                }));
            #[cfg(debug_assertions)]
            let entry = replay_hit(entry, draft, index == 0 && selected.is_some());
            list = list.child(if selected.is_some() {
                entry
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x385789)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.stage_component_layer(&field, Pick::Group(index, combined), cx)
                    }))
            } else {
                entry.opacity(0.55)
            });
        }
    }
    for (bit, name) in names.iter().enumerate() {
        let name = name.as_str()?;
        if named_only && name.trim().is_empty() {
            continue;
        }
        let label = if name.is_empty() { "Unnamed" } else { name };
        let on = staged.map(|mask| mask & (1u32 << bit) != 0);
        let field = draft.input.clone();
        let was_on = before & (1u32 << bit) != 0;
        let on_other = pair.filter(|p| p.other() & (1u32 << bit) != 0);
        let entry = shell::row()
            .id(("component-layer-option", bit))
            .flex_none()
            .h(px(25.))
            .px_2()
            .rounded_sm()
            .when(on == Some(true), |d| d.bg(rgb(0x304d79)))
            .tooltip(crate::app::perf::tip(format!(
                "{} {bit}  ·  {label}",
                if flags {
                    "Bit"
                } else if rendering {
                    "Rendering layer"
                } else {
                    "Layer"
                }
            )))
            .child(div().w(px(18.)).child(match on {
                Some(true) => "✓",
                Some(false) => "–",
                None => "?",
            }))
            .child(shell::label(format!("#{bit}")).w(px(32.)))
            .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
            .when_some(on_other, |d, p| {
                let overlap = on == Some(true);
                d.child(
                    shell::label(if overlap { "Both" } else { p.side(false) })
                        .text_color(rgb(if overlap { WARN } else { MUTED })),
                )
            })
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
        #[cfg(debug_assertions)]
        let entry = replay_hit(
            entry,
            draft,
            bit == 5 && on.is_some() && (!flags || command["flagEdit"]["version"] == 1),
        );
        list = list.child(entry);
    }
    let keep = before & !editable;
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(pair, |panel, p| {
                let other = p.other();
                let overlap = staged.map(|bits| p.overlap(bits)).unwrap_or(0);
                panel
                    .child(shell::label(match p.priority {
                        Some(priority) => {
                            format!("Physics · {} · Priority {priority}", p.side(true))
                        }
                        None => format!("Rigidbody · {} · All attached colliders", p.side(true)),
                    }))
                    .child(
                        shell::label(format!("{} unchanged · 0x{other:08X}", p.side(false)))
                            .text_xs(),
                    )
                    .when(overlap != 0, |d| {
                        d.child(
                            shell::label(format!(
                                "Both masks · {} overlapping · 0x{overlap:08X}",
                                overlap.count_ones()
                            ))
                            .text_color(rgb(WARN))
                            .text_xs(),
                        )
                    })
            })
            .child(controls)
            .when(keep != 0, |panel| {
                panel.child(
                    shell::label(format!("Unlisted bits preserved · 0x{keep:08X}")).text_xs(),
                )
            })
            .child(list),
    )
}

#[cfg(debug_assertions)]
fn replay_hit(
    entry: gpui::Stateful<gpui::Div>,
    draft: &field::Draft,
    wanted: bool,
) -> gpui::Stateful<gpui::Div> {
    let Some(hit) = draft.enum_hit.clone().filter(|_| wanted) else {
        return entry;
    };
    entry.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let at = bounds.center();
                if window.content_mask().bounds.contains(&at) {
                    hit.set(Some(at));
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}
