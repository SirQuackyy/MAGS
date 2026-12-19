//! The same destinations as the palette. These controls only navigate.
//! A preview must never construct a second form or submit work on another tab.
use super::*;

fn ordered(route: &routes::Route, tools: &tool_list::Tools) -> Vec<&'static str> {
    let mut ids: Vec<_> = route.tools.split_ascii_whitespace().collect();
    // Stable order within each section, including unpinned tools.
    ids.sort_by_key(|id| !tools.pinned(id));
    ids
}

fn link(
    scope: &PreviewScope,
    title: String,
    hint: String,
    command: Command,
    key: &'static str,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let scope = scope.clone();
    shell::row()
        .id((key, scope.group as usize))
        .tab_index(0)
        .h(px(28.))
        .flex_none()
        .px_2()
        .rounded_md()
        .bg(rgb(0x292f3a))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x354868)))
        .focus(|style| style.bg(rgb(0x2858c9)))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(div().text_color(rgb(0x98baff)).child("↗"))
        .tooltip(crate::app::perf::tip(hint))
        .on_click(cx.listener(move |app, _, w, cx| {
            if scope.current(app, w, cx) {
                w.focus(&app.pane_focus(w), cx);
                app.editor_command(command, cx);
            }
        }))
}

pub(super) fn panel(
    scope: &PreviewScope,
    tools: &tool_list::Tools,
    show_context: bool,
    cx: &mut Context<StudioApp>,
) -> Option<Div> {
    let route = routes::route(scope.tab)?;
    let mut panel = div().flex().flex_col().min_w_0().gap_1();
    if show_context {
        panel = panel
            .child(shell::label("Start with"))
            .child(div().child(route.selection))
            .child(shell::label("Inspect").pt_1())
            .child(div().child(route.inspector));
    }
    let ids = ordered(route, tools);
    if !ids.is_empty() {
        panel = panel.child(shell::label("Tool controls").pt_2());
    }
    for id in ids {
        let name = id.replace('_', " ");
        let prefix = if tools.pinned(id) { "★  " } else { "" };
        panel = panel.child(link(
            scope,
            format!("{prefix}{name}"),
            format!("Inspect {id} in {}", routes::title(scope.tab)),
            Command::Locate(scope.tab, id),
            id,
            cx,
        ));
    }
    panel = panel.child(shell::label("Related panels").pt_2());
    for (tab, key) in route
        .next
        .into_iter()
        .zip(["dock-related-first", "dock-related-second"])
    {
        let title = routes::title(tab);
        panel = panel.child(link(
            scope,
            title.to_owned(),
            format!("Open {title}"),
            Command::Page(tab),
            key,
            cx,
        ));
    }
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::nav;
    #[test]
    fn pinned_shortcuts_keep_every_registered_tool_in_its_own_panel() {
        let mut tools = tool_list::Tools::default();
        let mut count = 0;
        for &tab in nav::ALL {
            if tab == Tab::Home {
                continue;
            }
            let route = routes::route(tab).unwrap();
            let original: Vec<_> = route.tools.split_ascii_whitespace().collect();
            assert!(!route.selection.is_empty() && !route.inspector.is_empty());
            if let Some(last) = original.last() {
                tools.favorites.push(last.to_string());
                let ids = ordered(route, &tools);
                assert_eq!(ids.first(), Some(last));
                assert_eq!(ids[1..], original[..original.len() - 1]);
                for id in ids {
                    assert_eq!(routes::lookup(id), Some((tab, id)));
                    count += 1;
                }
            }
        }
        assert_eq!(
            count,
            include_str!("../../tool-inputs.tsv")
                .lines()
                .skip(1)
                .count()
                - routes::route(Tab::Home)
                    .unwrap()
                    .tools
                    .split_ascii_whitespace()
                    .count()
        );
    }
}
