//! Tool locations only. Search and navigation must never bypass the dispatcher's
//! trust, runtime, cost or role checks. Workflow instructions stay in app/path.
use super::*;
use crate::app::{nav, search};
use gpui::Div;
use std::sync::LazyLock;

pub(in crate::app) fn title(tab: Tab) -> &'static str {
    match tab {
        Tab::Ship => "Build Profiles",
        _ => nav::meta(tab).label,
    }
}

pub(in crate::app) struct Route {
    pub tab: Tab,
    pub group: &'static str,
    pub selection: &'static str,
    pub canvas: &'static str,
    pub inspector: &'static str,
    pub next: [Tab; 2],
    pub tools: &'static str,
}
static ROUTES: LazyLock<Vec<Route>> = LazyLock::new(|| {
    include_str!("tool-map.tsv")
        .lines()
        .skip(1)
        .map(|line| {
            let mut cols = line.split('\t');
            let tab = nav::parse(cols.next().unwrap()).unwrap();
            let group = cols.next().unwrap();
            let selection = cols.next().unwrap();
            let canvas = cols.next().unwrap();
            let inspector = cols.next().unwrap();
            let mut next = cols.next().unwrap().split_ascii_whitespace();
            let next = [
                nav::parse(next.next().unwrap()).unwrap(),
                nav::parse(next.next().unwrap()).unwrap(),
            ];
            let tools = cols.next().unwrap_or_default();
            Route {
                tab,
                group,
                selection,
                canvas,
                inspector,
                next,
                tools,
            }
        })
        .collect()
});

pub(in crate::app) fn route(tab: Tab) -> Option<&'static Route> {
    ROUTES.iter().find(|r| r.tab == tab)
}
pub(in crate::app) fn locations(query: &str) -> Vec<search::Item> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    ROUTES
        .iter()
        .flat_map(|r| {
            let q = q.clone();
            r.tools.split_ascii_whitespace().filter_map(move |id| {
                let readable = id.replace('_', " ");
                if !q
                    .split_whitespace()
                    .all(|word| id.contains(word) || readable.contains(word))
                {
                    return None;
                }
                let title = title(r.tab);
                Some(search::Item {
                    kind: search::Kind::Tab,
                    label: id.into(),
                    detail: format!("Open {}  /  {title}", r.group),
                    keywords: readable,
                    keys: String::new(),
                    cmd: palette::Cmd::Editor(Command::Locate(r.tab, id)),
                })
            })
        })
        .collect()
}

pub(super) fn rail(
    tab: Tab,
    open: Option<(Tab, &'static str)>,
    cx: &mut Context<StudioApp>,
) -> Div {
    use super::shell::{col, label, row};
    let mut list = div()
        .id("studio-tools-tree")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_1();
    let expanded = open
        .filter(|(t, _)| *t == tab)
        .map(|(_, g)| g)
        .or_else(|| route(tab).map(|r| r.group))
        .unwrap_or("");
    let mut prior = "";
    for (i, r) in ROUTES.iter().enumerate() {
        let group = r.group;
        if group == "Tools" {
            continue;
        }
        if group != prior {
            prior = group;
            let selected = group == expanded;
            let count = ROUTES.iter().filter(|v| v.group == group).count();
            list = list.child(
                row()
                    .id(("tool-family", i))
                    .h(px(27.))
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x343a45)))
                    .child(if selected { "⌄" } else { "›" })
                    .child(group)
                    .child(div().flex_1())
                    .child(label(count.to_string()))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.open_family = Some((tab, if selected { "" } else { group }));
                        cx.notify()
                    })),
            );
        }
        if group == expanded {
            let target = r.tab;
            let (icon, tint) = nav::symbol(target);
            list = list.child(
                row()
                    .id(("tool-page", i))
                    .h(px(28.))
                    .pl_4()
                    .pr_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(tab == target, |d| d.bg(rgb(0x284e9c)))
                    .hover(|d| d.bg(rgb(0x374767)))
                    .tooltip(crate::app::perf::tip(format!(
                        "{}  ·  {}\n{}\n{}",
                        r.group, r.selection, r.canvas, r.inspector
                    )))
                    .child(icon.draw(tint, 15.))
                    .child(div().min_w_0().truncate().child(title(target)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.open_family = None;
                        s.editor_command(Command::Page(target), cx);
                    })),
            );
        }
    }
    col()
        .flex_1()
        .child(
            row()
                .id("tool-search")
                .mx_1()
                .my_1()
                .px_2()
                .h(px(26.))
                .flex_none()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(0x151920))
                .child(label("Find tool"))
                .child(div().flex_1())
                .child(label(format!("{} K", palette::MOD_LABEL)))
                .on_click(cx.listener(|s, _, w, cx| s.open_palette(w, cx))),
        )
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn each_tool_opens_one_existing_home_without_dispatch() {
        let expected: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../docs/editor/role-inventory.json"
        ))
        .unwrap();
        assert_eq!(ROUTES.len(), nav::ALL.len());
        let mut tools = BTreeSet::new();
        for &tab in nav::ALL {
            let page = route(tab).expect("every fixed destination");
            assert!(page.next[0] != page.next[1] && !page.next.contains(&tab));
            assert!(page.next.iter().all(|&id| route(id).is_some()));
            for id in page.tools.split_ascii_whitespace() {
                assert!(tools.insert(id), "duplicate tool {id}");
                let hits = search::rank(&locations(id), id, 6, 24);
                assert_eq!(hits[0].item.label, id);
                assert_eq!(
                    hits[0].item.cmd,
                    palette::Cmd::Editor(Command::Locate(tab, id))
                );
            }
        }
        assert_eq!(
            tools,
            expected["tools"]
                .as_object()
                .unwrap()
                .keys()
                .map(|id| id.as_str())
                .collect()
        );
        assert!(locations("  ").is_empty());
        assert_eq!(
            locations("lighting bake")[0].cmd,
            palette::Cmd::Editor(Command::Locate(Tab::Lighting, "lighting_bake"))
        );
    }
}
