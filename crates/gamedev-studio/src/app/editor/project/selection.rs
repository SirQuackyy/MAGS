//! A Project group is read-only. The existing Peek owns the one primary
//! asset and all preview resources. Keep paths, never page-relative indices.
use super::*;
use std::collections::HashSet;

#[cfg(debug_assertions)]
mod replay;

pub(super) struct Group {
    anchor: PathBuf,
    paths: HashSet<PathBuf>,
}

impl Group {
    pub(super) fn contains(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }
}

// Returns a position in the filtered view, and a group only when at least
// two files remain. A Shift gesture always starts from the original anchor.
fn choose(
    files: &[PathBuf],
    visible: &[usize],
    current: Option<&Path>,
    group: Option<Group>,
    pos: usize,
    extend: bool,
    toggle: bool,
) -> (Option<usize>, Option<Group>) {
    let file = |n: usize| &files[visible[n]];
    let index = |path: &Path| visible.iter().position(|&i| files[i] == path);
    let single = (Some(pos), None);
    if !extend && !toggle {
        return single;
    }
    let Some(primary) = current.and_then(index) else {
        return single;
    };
    let mut group = group.unwrap_or_else(|| Group {
        anchor: file(primary).clone(),
        paths: HashSet::from([file(primary).clone()]),
    });
    let mut next = pos;
    if extend {
        let anchor = index(&group.anchor).unwrap_or(primary);
        if !toggle {
            group.paths.clear();
        }
        group.anchor = file(anchor).clone();
        group
            .paths
            .extend((anchor.min(pos)..=anchor.max(pos)).map(|n| file(n).clone()));
    } else {
        if group.paths.remove(file(pos)) {
            if primary != pos {
                next = primary;
            } else if let Some(nearest) = (0..visible.len())
                .filter(|&n| group.contains(file(n)))
                .min_by_key(|n| n.abs_diff(pos))
            {
                next = nearest;
            } else {
                return (None, None);
            }
        } else {
            group.paths.insert(file(pos).clone());
        }
        group.anchor = file(next).clone();
    }
    (Some(next), (group.paths.len() > 1).then_some(group))
}

fn all_matches(files: &[PathBuf], visible: &[usize], primary: &Path) -> Option<Group> {
    if visible.len() < 2 {
        return None;
    }
    let paths: HashSet<_> = visible.iter().map(|&i| files[i].clone()).collect();
    (paths.len() > 1 && paths.contains(primary)).then(|| Group {
        anchor: primary.to_owned(),
        paths,
    })
}

impl Browser {
    pub(in crate::app::editor) fn can_change_selection(&self) -> bool {
        self.form.is_none() && self.moving.is_none() && self.refreshing.is_none()
    }

    pub(in crate::app::editor) fn select_all(&mut self, files: &[PathBuf], visible: &[usize]) {
        self.group = self
            .selected()
            .and_then(|path| all_matches(files, visible, path));
    }

    pub(in crate::app::editor) fn multiple(&self) -> bool {
        self.group.is_some()
    }

    pub(in crate::app::editor) fn page_changed(&mut self, cx: &mut Context<StudioApp>) {
        if self.form.is_some() {
            self.close_preview(cx);
        }
    }

    pub(in crate::app::editor) fn keep_primary(&mut self) {
        self.group = None;
    }

    pub(super) fn selection_badge(&self, bar: Div, cx: &mut Context<StudioApp>) -> Div {
        let Some(group) = &self.group else {
            return bar;
        };
        bar.child(
            div()
                .id("project-selection")
                .px_1()
                .flex_none()
                .cursor_pointer()
                .rounded_sm()
                .text_xs()
                .bg(rgb(0x274877))
                .text_color(rgb(0xcce4ff))
                .hover(|d| d.bg(rgb(0x395e9b)))
                .tooltip(crate::app::perf::tip(
                    "Only the highlighted file is previewed. Click to keep just that file.",
                ))
                .child(format!("{} selected  ×", group.paths.len()))
                .on_click(cx.listener(|app, _, w, cx| {
                    app.editor.project.keep_primary();
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                })),
        )
    }
}

impl StudioApp {
    pub(super) fn choose_project_tile(
        &mut self,
        path: &Path,
        pos: usize,
        event: &gpui::ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = &self.editor;
        if e.lower != Panel::Project || e.capture || e.project.moving.is_some() {
            return;
        }
        let visible = e.lower_matches();
        if visible
            .get(pos)
            .and_then(|&i| e.files.get(i))
            .map(PathBuf::as_path)
            != Some(path)
        {
            return;
        }
        let keys = event.modifiers();
        let toggle = keys.platform || keys.control;
        let extend = keys.shift;
        // A range gesture never discards an open move draft.
        if (toggle || extend) && e.project.form.is_some() {
            return;
        }
        w.focus(&self.pane_focus(w), cx);
        let e = &mut self.editor;
        e.panel = Panel::Project;
        let old = e.project.group.take();
        if !toggle && !extend && event.click_count() >= 2 && e.project.selected() == Some(path) {
            e.search.select_asset(pos);
            e.search.to_review = true;
            self.show_outputs(Some(path.to_owned()), cx);
            return;
        }
        let (primary, group) = choose(
            &e.files,
            &visible,
            e.project.selected(),
            old,
            pos,
            extend,
            toggle,
        );
        if let Some(next) = primary {
            e.search.select_asset(next);
            let path = &e.files[visible[next]];
            if e.project.selected() != Some(path) {
                e.inspect_asset(path.clone(), cx);
            }
            if e.project.selected().is_some() {
                e.project.group = group;
            }
        } else {
            e.project.close_preview(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_selection_waits_for_moves_and_refreshes() {
        let mut browser = Browser::default();
        assert!(browser.can_change_selection());
        browser.moving = Some(Arc::new(()));
        assert!(!browser.can_change_selection());
        browser.moving = None;
        browser.refreshing = Some(Arc::new(()));
        assert!(!browser.can_change_selection());
    }

    #[test]
    fn select_all_uses_every_filtered_page_and_keeps_the_preview_as_range_anchor() {
        let files: Vec<_> = (0..180)
            .map(|i| PathBuf::from(format!("Assets/{i}")))
            .collect();
        let visible: Vec<_> = (0..180).step_by(2).collect();
        let group = all_matches(&files, &visible, &files[164]).unwrap();
        assert_eq!(group.paths.len(), 90);
        assert_eq!(group.anchor, files[164]);
        assert!(group.contains(&files[0]));
        assert!(group.contains(&files[178]));
        assert!(!group.contains(&files[163]));
        let (_, group) = choose(
            &files,
            &visible,
            Some(&files[164]),
            Some(group),
            79,
            true,
            false,
        );
        assert_eq!(group.unwrap().paths.len(), 4);
        assert!(all_matches(&files, &visible, &files[163]).is_none());
        assert!(all_matches(&files, &[0], &files[0]).is_none());
        assert!(all_matches(&files, &[], &files[0]).is_none());
    }

    #[test]
    fn ranges_follow_filtered_order_across_pages_and_shrink_around_anchor() {
        let files: Vec<_> = (0..180)
            .map(|i| PathBuf::from(format!("Assets/{i}")))
            .collect();
        let visible: Vec<_> = (0..180).step_by(2).collect();
        let (primary, group) = choose(&files, &visible, Some(&files[156]), None, 82, true, false);
        assert_eq!(primary, Some(82));
        let group = group.unwrap();
        assert_eq!(group.paths.len(), 5);
        assert!(!group.contains(&files[157]));
        assert!(group.contains(&files[160]));
        let (primary, group) = choose(
            &files,
            &visible,
            Some(&files[164]),
            Some(group),
            77,
            true,
            false,
        );
        assert_eq!(primary, Some(77));
        let group = group.unwrap();
        assert_eq!(group.anchor, files[156]);
        assert_eq!(
            group.paths,
            HashSet::from([files[154].clone(), files[156].clone()])
        );
        let (_, group) = choose(
            &files,
            &visible,
            Some(&files[154]),
            Some(group),
            78,
            true,
            false,
        );
        assert!(group.is_none());
    }

    #[test]
    fn toggles_reassign_preview_and_can_clear_the_last_file() {
        let files = ["A", "B", "C", "D", "E"].map(PathBuf::from);
        let visible = [0, 1, 2, 3, 4];
        let click = |current: usize, group, pos, shift| {
            choose(
                &files,
                &visible,
                Some(&files[current]),
                group,
                pos,
                shift,
                true,
            )
        };
        let (n, group) = click(0, None, 4, false);
        assert_eq!(n, Some(4));
        let (n, group) = click(4, group, 2, true);
        assert_eq!(n, Some(2));
        let group = group.unwrap();
        assert_eq!(group.paths.len(), 4);
        assert!(!group.contains(&files[1]));
        let (n, group) = click(2, Some(group), 2, false);
        assert_eq!(n, Some(3));
        let (n, group) = click(3, group, 4, false);
        assert_eq!(n, Some(3));
        let (n, group) = click(3, group, 3, false);
        assert_eq!(n, Some(0));
        assert!(group.is_none());
        let (n, group) = click(0, group, 0, false);
        assert!(n.is_none() && group.is_none());
    }

    #[test]
    fn missing_anchor_and_plain_click_start_a_fresh_selection() {
        let files = ["A", "B", "C"].map(PathBuf::from);
        let visible = [0, 2];
        for (current, shift, toggle) in [
            (Some(files[1].as_path()), true, false),
            (None, false, true),
            (Some(files[2].as_path()), false, false),
        ] {
            let (n, group) = choose(&files, &visible, current, None, 0, shift, toggle);
            assert_eq!(n, Some(0));
            assert!(group.is_none());
        }
    }
}
