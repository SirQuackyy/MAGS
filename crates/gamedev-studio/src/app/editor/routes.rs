//! Tool locations only. Search and navigation must never bypass the dispatcher's
//! trust, runtime, cost or role checks. Workflow instructions stay in app/path.
use super::*;
use crate::app::{nav, search};
use gpui::Div;
use std::sync::LazyLock;

#[cfg(debug_assertions)]
pub(in crate::app) fn recorded_capture_enabled() -> bool {
    matches!(
        std::env::var("MAGS_WORKFLOW_RECORDED_CAPTURE").as_deref(),
        Ok("1" | "cutscene" | "upscale" | "shader" | "terrain" | "motion" | "golden" | "accessibility" | "sketch" | "ui-matrix" | "ui-screen")
    )
}

pub(in crate::app) fn title(tab: Tab) -> &'static str {
    match tab {
        Tab::Ship => "Build Profiles",
        Tab::Workspace => "Workspace",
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
pub(in crate::app) fn lookup(id: &str) -> Option<(Tab, &'static str)> {
    ROUTES.iter().find_map(|r| {
        r.tools
            .split_ascii_whitespace()
            .find(|n| *n == id)
            .map(|name| (r.tab, name))
    })
}

// Static review prompts are guidance only. They cannot grant access, load
// project data or create a result. Normalize once for search as the user types.
struct ReviewGuide {
    text: &'static str,
    terms: String,
}

static GUIDES: LazyLock<std::collections::HashMap<&str, ReviewGuide>> = LazyLock::new(|| {
    include_str!("tool-review.tsv")
        .lines()
        .map(|row| {
            let (id, text) = row.split_once('\t').expect("tool review row");
            (id, ReviewGuide { text, terms: text.to_lowercase() })
        })
        .collect()
});

pub(super) fn review_tip(id: &str) -> &'static str {
    GUIDES.get(id).map_or("", |guide| guide.text)
}

pub(super) fn tool_hint(tab: Tab, id: &str) -> String {
    format!("{} · Inspect {id}\n{}", title(tab), review_tip(id))
}

fn aliases(id: &str) -> &'static str {
    match id {
        "lighting_bake" => "lightmap lightmaps global illumination bake gi",
        "unity_scene_graph" => "hierarchy objects outliner",
        "lighting_snapshot" => "capture lighting reference still",
        "unity_run_tests" => "editmode playmode test runner",
        "unity_console" => "logs errors warnings stack trace",
        "unity_screenshot" => "screen grab still frame capture",
        "unity_blockout" => "greybox graybox level layout",
        "asset_library_search" => "find assets library models",
        "sprite_frames_generate" => "2d animation frames",
        "spritesheet_pack" => "sprite sheet atlas packing",
        "auto_rig" => "skeleton rigging bones",
        "retarget" => "transfer animation skeleton",
        "sfx_generate" => "sound effect foley",
        "vfx_preview" => "particle effects preview",
        "shader_check" => "shader errors validation",
        "dialogue_lines" => "conversation script narrative",
        "l10n_visual_qa" => "translation overflow localization",
        "camera_rig_preview" => "shot framing viewfinder",
        "submit_for_review" => "stage asset approval",
        "unity_input_replay" => "playback recording controls",
        "build_size_report" => "player disk footprint breakdown",
        "perf_audit" => "performance frame time fps",
        _ => "",
    }
}
pub(in crate::app) fn locations(query: &str) -> Vec<search::Item> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    // Short review prompts often share vocabulary with established aliases.
    // Preserve the exact candidate set (and ranking) for existing queries.
    let direct = matching_locations(&q, false);
    if direct.is_empty() {
        matching_locations(&q, true)
    } else {
        direct
    }
}

fn matching_locations(q: &str, use_guides: bool) -> Vec<search::Item> {
    ROUTES
        .iter()
        .flat_map(|r| {
            r.tools.split_ascii_whitespace().filter_map(move |id| {
                let readable = format!(
                    "{} {} {} {}",
                    id.replace('_', " "),
                    title(r.tab).to_lowercase(),
                    aliases(id),
                    if r.tab == Tab::Workspace { "projects" } else { "" }
                );
                let title = title(r.tab);
                let (keywords, detail) = if !use_guides {
                    if !q.split_whitespace().all(|w| id.contains(w) || readable.contains(w)) {
                        return None;
                    }
                    (readable, format!("Open {}  /  {title}", r.group))
                } else {
                    // A partial result term must start a word. Short abbreviations
                    // still work via names and aliases without flooding the picker.
                    let guide = GUIDES.get(id)?;
                    let matches = q.split_whitespace().all(|w| {
                        id.contains(w) || readable.contains(w)
                            || (w.len() >= 3 && guide.terms.split(|c: char| !c.is_alphanumeric())
                                .any(|term| term.starts_with(w)))
                    });
                    if !matches {
                        return None;
                    }
                    (format!("{readable} {}", guide.terms), format!("{title} · {}", guide.text))
                };
                Some(search::Item {
                    kind: search::Kind::Tool,
                    label: id.into(),
                    detail,
                    keywords,
                    keys: String::new(),
                    cmd: palette::Cmd::Editor(Command::Locate(r.tab, id)),
                })
            })
        })
        .collect()
}

impl Editor {
    pub(in crate::app) fn palette_tools(&self, query: &str) -> Vec<search::Item> {
        tool_matches(&self.tool_list, query)
    }
}

fn tool_matches(tools: &tool_list::Tools, query: &str) -> Vec<search::Item> {
    if !query.trim().is_empty() {
        let mut hits = locations(query);
        for hit in &mut hits {
            if tools.pinned(&hit.label) {
                hit.detail.insert_str(0, "★  ");
            }
        }
        return hits;
    }
    let mut found = Vec::new();
    for (kind, ids, limit) in [
        (search::Kind::FavoriteTool, &tools.favorites, 4),
        (search::Kind::RecentTool, &tools.recent, 3),
    ] {
        for (tab, id) in ids
            .iter()
            .filter(|id| kind != search::Kind::RecentTool || !tools.pinned(id))
            .filter_map(|id| lookup(id))
            .take(limit)
        {
            found.push(search::Item {
                kind,
                label: id.replace('_', " "),
                detail: format!("Open {}", title(tab)),
                keywords: String::new(),
                keys: String::new(),
                cmd: palette::Cmd::Editor(Command::Locate(tab, id)),
            });
        }
    }
    found
}

pub(in crate::app) fn measure_tool(
    _name: &'static str,
    _first: bool,
    row: gpui::Stateful<gpui::Div>,
    _cx: &mut Context<StudioApp>,
) -> gpui::Stateful<gpui::Div> {
    #[cfg(debug_assertions)]
    if _first && matches!(_name, "combat-example" | "combat-level" | "form-view")
        && favorite_check::access::enabled()
    {
        return favorite_check::access::target(_name, row, _cx);
    }
    #[cfg(debug_assertions)]
    if _first && matches!(_name, "form-open" | "form-view") && favorite_check::sound::enabled() {
        return favorite_check::sound::target(_name, row, _cx);
    }
    #[cfg(debug_assertions)]
    let capture_control = matches!(_name,
        "refresh-output" | "saved-vfx-sample" | "saved-upscale-comparison" | "saved-motion-sheet" | "play-vfx-samples" | "vfx-sample-rate"
        | "saved-golden-actual" | "saved-golden-difference"
        | "saved-ui-matrix-4k" | "saved-ui-matrix-ultrawide" | "saved-ui-matrix-tall"
        | "vfx-sample-sheet" | "play-animation" | "next-animation"
        | "motion-loop" | "motion-angle-second" | "motion-sample-fourth" | "motion-full-sheet" | "motion-sheet-canvas" | "motion-time-ruler"
        | "motion-loop-seam" | "motion-root-displacement" | "motion-root-path-toggle"
        | "mark-motion-note" | "jump-motion-note" | "save-motion-note")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workflow-tasks")
        && recorded_capture_enabled();
    #[cfg(debug_assertions)]
    let direct_shader = matches!(_name, "project-open-shader-preview" | "form-open" | "form-shader-material" | "form-shader-render"
        | "form-shader-baseline" | "form-shader-compare" | "refresh-output" | "shader-a" | "shader-wipe" | "shader-b"
        | "project-open-shader-check" | "project-file" | "form-shader-check")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("direct-shader");
    #[cfg(debug_assertions)]
    if _first && (matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("favorite-tools" | "music-sources"))
        || matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("materials"))
            && (matches!(_name, "material-sample" | "material-normal" | "material-inspect" | "refresh-output" | "project-outputs")
                || _name.starts_with("manual-upscale-") && std::env::var_os("MAGS_CHECK_MANUAL_UPSCALE").is_some())
        || matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("vfx-preview" | "vfx-dock"))
            && matches!(_name, "vfx-frame" | "refresh-output" | "vfx-playback" | "vfx-sample" | "vfx-double-speed")
        || capture_control || direct_shader) {
        let app = _cx.entity().downgrade();
        return row.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    if let Some(app) = app.upgrade() {
                        let studio = app.read(cx);
                        let offline_capture = capture_control && studio.backend.studio().is_some_and(
                            |owner| studio.offline_lab_window(&owner.paths.root).is_some()
                        );
                        if studio.editor.lab.is_some() && (studio.backend.studio().is_none() || offline_capture) {
                            let mut marks = studio.editor.lab_targets.borrow_mut();
                            if (_name.starts_with("rig-") || _name == "project-file"
                                || _name.starts_with("material-") || _name.starts_with("manual-upscale-") || _name.starts_with("vfx-") || capture_control || direct_shader || matches!(_name, "refresh-output" | "project-outputs"))
                                && window.content_mask().bounds.intersect(&bounds) != bounds
                            {
                                // Refuse a clipped control even if a previous paint exposed it.
                                marks.remove(_name);
                                return;
                            }
                            marks.insert(_name, bounds);
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    row
}

pub(super) fn rail(
    tab: Tab,
    open: Option<(Tab, &'static str)>,
    tools: &tool_list::Tools,
    mut keyboard: Option<&mut layout::rail::Rows>,
    cx: &mut Context<StudioApp>,
) -> Div {
    use super::shell::{col, label, row};
    use layout::rail::Entry;
    let mut list = div()
        .id("studio-tools-tree")
        .when_some(keyboard.as_ref(), |d, nav| d.track_scroll(&nav.scroll))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_1();
    let expanded = open
        .filter(|(t, _)| *t == tab)
        .map(|(_, g)| g)
        .or_else(|| route(tab).map(|r| r.group))
        .unwrap_or("");
    for (group, ids) in [("Favorites", &tools.favorites), ("Recent", &tools.recent)] {
        let mut header = false;
        for (i, id) in ids.iter().enumerate() {
            if group == "Recent" && tools.pinned(id) {
                continue;
            }
            let Some((target, name)) = lookup(id) else {
                continue;
            };
            if !header {
                if let Some(nav) = &mut keyboard {
                    nav.heading();
                }
                list = list.child(label(group).px_2().pt_1());
                header = true;
            }
            let cursor = keyboard
                .as_mut()
                .is_some_and(|nav| nav.push(Entry::Tool(target, name)));
            list = list.child(measure_tool(
                group,
                i == 0,
                row()
                    .id((group, i))
                    .when(cursor, |d| d.bg(rgb(0x345764)))
                    .h(px(26.))
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x374767)))
                    .child(label(if group == "Favorites" { "★" } else { "↗" }))
                    .child(div().min_w_0().truncate().child(name.replace('_', " ")))
                    .tooltip(crate::app::perf::tip(tool_hint(target, name)))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        w.focus(&app.pane_focus(w), cx);
                        app.editor_command(Command::Locate(target, name), cx);
                    })),
                cx,
            ));
        }
    }
    let mut prior = "";
    for (i, r) in ROUTES.iter().enumerate() {
        let group = r.group;
        if group == "Tools" {
            continue;
        }
        if group != prior {
            prior = group;
            let selected = group == expanded;
            let cursor = keyboard
                .as_mut()
                .is_some_and(|nav| nav.push(Entry::Family(group, selected)));
            let count = ROUTES.iter().filter(|v| v.group == group).count();
            list = list.child(
                row()
                    .id(("tool-family", i))
                    .when(cursor, |d| d.bg(rgb(0x345764)))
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
            let cursor = keyboard
                .as_mut()
                .is_some_and(|nav| nav.push(Entry::Page(target)));
            list = list.child(
                row()
                    .id(("tool-page", i))
                    .h(px(28.))
                    .pl_4()
                    .pr_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(tab == target, |d| d.bg(rgb(0x284e9c)))
                    .when(cursor, |d| d.bg(rgb(0x345764)))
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
    fn every_registered_tool_has_a_unique_review_prompt() {
        let ids: BTreeSet<_> = ROUTES.iter().flat_map(|r| r.tools.split_ascii_whitespace()).collect();
        assert_eq!(ids, GUIDES.keys().copied().collect());
        assert_eq!(ids.len(), include_str!("tool-review.tsv").lines().count());
        let mut text = BTreeSet::new();
        for id in ids {
            let tip = review_tip(id);
            assert!(tip.ends_with('.') && tip.len() <= 96 && !tip.contains('\t'), "{id}");
            assert!(text.insert(tip), "{id}");
            assert!(tool_hint(lookup(id).unwrap().0, id).ends_with(tip));
        }
        assert_eq!(review_tip("removed-tool"), "");
    }

    #[test]
    fn build_search_keeps_the_build_profiles_tab_beside_matching_tools() {
        for query in ["build", "build profiles"] {
            let mut items = locations(query);
            if query == "build" {
                assert!(items.len() > 6, "build should exceed the tool group limit");
            }
            items.extend(search::tab_items(true));
            items.extend(search::doc_items("example/mags"));
            let hits = search::rank(&items, query, 6, 24);
            let build_tab = hits
                .iter()
                .find(|hit| hit.item.cmd == palette::Cmd::Tab(Tab::Ship))
                .expect("Build Profiles should remain visible");
            assert_eq!(build_tab.item.kind, search::Kind::Tab);
            assert!(build_tab.item.label.ends_with("Build Profiles"));
            assert!(hits.iter().any(|hit| hit.item.kind == search::Kind::Tool));
        }
    }

    #[test]
    fn result_words_find_tools_without_dispatching_or_hiding_aliases() {
        for (phrase, id) in [
            ("clipped subtitle", "l10n_visual_qa"),
            ("loop seam camera angles", "animation_contact_sheet_renderer"),
            ("foley abrupt tails", "sfx_generate"),
            ("lightmap estimated cost", "lighting_bake"),
            ("joint weights", "mesh_budget_and_rig_auditor"),
            ("missing assertions", "coverage_gaps"),
        ] {
            let (tab, name) = lookup(id).unwrap();
            let items = locations(phrase);
            let hits = search::rank(&items, phrase, 6, 24);
            let first = &hits.first().expect(phrase).item;
            assert_eq!(first.cmd, palette::Cmd::Editor(Command::Locate(tab, name)), "{phrase}");
            assert!(first.detail.contains(review_tip(id)));
        }
        assert!(!locations("stack trace").iter().any(|h| h.label == "crash_list"));
        assert!(!locations("ipped subtitle").iter().any(|h| h.label == "l10n_visual_qa"));
        assert!(locations("clipped nonexistentword").is_empty());
    }

    #[test]
    fn workspace_editor_title_keeps_legacy_name_and_route() {
        assert_eq!(title(Tab::Workspace), "Workspace");
        assert_eq!(nav::meta(Tab::Workspace).label, "Projects");
        assert_eq!(nav::parse("workspace"), Some(Tab::Workspace));
        assert!(locations("projects").iter().any(|item|
            item.cmd == palette::Cmd::Editor(Command::Locate(Tab::Workspace, "shared_kits_list"))
        ));
    }
    #[test]
    fn user_language_finds_registered_tools_and_never_runs_them() {
        for (phrase, id) in [
            ("GI lightmap", "lighting_bake"),
            ("graybox level", "unity_blockout"),
            ("sound foley", "sfx_generate"),
            ("stack trace", "unity_console"),
            ("frame time", "perf_audit"),
            ("stage asset approval", "submit_for_review"),
        ] {
            let (tab, name) = lookup(id).unwrap();
            let hit = search::rank(&locations(phrase), phrase, 6, 24);
            assert_eq!(
                hit[0].item.cmd,
                palette::Cmd::Editor(Command::Locate(tab, name))
            );
        }
    }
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

#[cfg(test)]
mod palette_tests {
    use super::*;
    #[test]
    fn empty_palette_is_bounded_deduplicated_and_only_navigates() {
        let tools = tool_list::Tools {
            favorites: [
                "lighting_apply",
                "sfx_generate",
                "material_generate",
                "unity_console",
                "unity_screenshot",
            ]
            .map(String::from)
            .to_vec(),
            recent: ["invalid", "sfx_generate", "vfx_preview", "lighting_bake"]
                .map(String::from)
                .to_vec(),
        };
        let hits = tool_matches(&tools, " ");
        assert_eq!(hits.len(), 6);
        assert!(hits
            .iter()
            .all(|h| matches!(h.cmd, palette::Cmd::Editor(Command::Locate(..)))));
        assert_eq!(hits[0].kind, search::Kind::FavoriteTool);
        assert_eq!(hits[4].kind, search::Kind::RecentTool);
        assert_eq!(hits[4].label, "vfx preview");
        let matched = tool_matches(&tools, "material_generate");
        assert_eq!(matched.len(), 1);
        assert!(matched[0].detail.starts_with('★'));
    }
}
