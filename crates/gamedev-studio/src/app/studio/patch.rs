//! Read-only rendering of an engine-produced repair. Nothing in this module can
//! select a subset for apply, load the checkout, or regenerate a patch.
use super::*;

const PAGE: usize = 14;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Page {
    index: usize,
    changes: bool,
}

#[derive(Default)]
pub(in crate::app) struct PatchPages {
    digest: String,
    filter: Option<(String, Entity<TextInput>)>,
    pages: std::collections::HashMap<usize, Page>,
}

impl PatchPages {
    fn get(&self, digest: &str, file: usize) -> Page {
        if self.digest == digest {
            self.pages.get(&file).copied().unwrap_or_default()
        } else {
            Page::default()
        }
    }

    fn set(&mut self, digest: &str, file: usize, page: Page) {
        if self.digest != digest {
            self.digest = digest.into();
            self.pages.clear();
        }
        self.pages.insert(file, page);
    }
}

#[derive(Debug, PartialEq)]
enum Kind {
    Header,
    Hunk,
    Add,
    Remove,
    Context,
    Note,
}

#[derive(Debug)]
struct Line<'a> {
    kind: Kind,
    text: &'a str,
    old: Option<usize>,
    new: Option<usize>,
}

fn number(token: &str, prefix: char) -> Option<usize> {
    token.strip_prefix(prefix)?.split(',').next()?.parse().ok()
}

fn take_line(n: &mut Option<usize>) -> Option<usize> {
    let current = *n;
    *n = current.and_then(|i| i.checked_add(1));
    current
}

fn lines(diff: &str) -> impl Iterator<Item = Line<'_>> {
    let (mut before, mut after, mut hunk) = (None, None, false);
    diff.lines().map(move |text| {
        let (kind, old, new) = if let Some(rest) = text.strip_prefix("@@ ") {
            let mut range = rest.split_whitespace();
            before = range.next().and_then(|v| number(v, '-'));
            after = range.next().and_then(|v| number(v, '+'));
            hunk = true;
            (Kind::Hunk, None, None)
        } else if !hunk {
            (Kind::Header, None, None)
        } else {
            match text.as_bytes().first() {
                Some(b'+') => (Kind::Add, None, take_line(&mut after)),
                Some(b'-') => (Kind::Remove, take_line(&mut before), None),
                Some(b' ') => (Kind::Context, take_line(&mut before), take_line(&mut after)),
                _ => (Kind::Note, None, None),
            }
        };
        Line {
            kind,
            text,
            old,
            new,
        }
    })
}

struct Preview<'a> {
    page: Vec<Line<'a>>,
    count: usize,
    added: usize,
    removed: usize,
}

fn preview(diff: &str, state: Page) -> Preview<'_> {
    let mut out = Preview {
        page: vec![],
        count: 0,
        added: 0,
        removed: 0,
    };
    for line in lines(diff) {
        match line.kind {
            Kind::Add => out.added += 1,
            Kind::Remove => out.removed += 1,
            Kind::Header | Kind::Context if state.changes => continue,
            _ => {}
        }
        if out.count / PAGE == state.index {
            out.page.push(line);
        }
        out.count += 1;
    }
    out
}

pub(super) struct Filter {
    pub bar: gpui::Div,
    pub active: bool,
    pub matches: Vec<usize>,
}

fn matching<'a>(paths: impl Iterator<Item = &'a str>, query: &str) -> Vec<usize> {
    let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    paths
        .enumerate()
        .filter_map(|(index, path)| {
            if words.is_empty() {
                return Some(index);
            }
            let name = path.to_lowercase();
            words
                .iter()
                .all(|word| name.contains(word))
                .then_some(index)
        })
        .collect()
}

pub(super) fn filter<'a>(
    app: &StudioApp,
    digest: &str,
    paths: impl ExactSizeIterator<Item = &'a str>,
    cx: &mut Context<StudioApp>,
) -> Filter {
    let total = paths.len();
    let field = app
        .nav
        .patch_pages
        .filter
        .as_ref()
        .filter(|(key, _)| key == digest)
        .map(|(_, f)| f.clone());
    let active = field.is_some();
    let query = field
        .as_ref()
        .map(|f| f.read(cx).text.as_str())
        .unwrap_or("");
    let matches = matching(paths, query);
    let mut bar = div().flex().items_center().flex_wrap().gap_2();
    if total > 1 {
        if let Some(field) = field {
            bar = bar
                .child(div().min_w(px(115.)).flex_1().child(field))
                .child(hint(format!("{} of {total}", matches.len())));
        }
        let key = digest.to_string();
        let name = if active {
            "Show all files"
        } else {
            "Find file"
        };
        let b = button(SharedString::from(format!("find-{digest}")), name, ACCENT).on_click(
            cx.listener(move |s, _, w, cx| {
                s.nav.repair_confirm = None;
                s.nav.patch_pages.filter = None;
                if !active {
                    let input =
                        cx.new(|cx| TextInput::new(cx, "Filter by path or extension", false));
                    cx.observe(&input, |app, field, cx| {
                        if app
                            .nav
                            .patch_pages
                            .filter
                            .as_ref()
                            .is_some_and(|(_, f)| f == &field)
                        {
                            cx.notify();
                        }
                    })
                    .detach();
                    cx.subscribe(&input, |app, field, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Cancel)
                            && app
                                .nav
                                .patch_pages
                                .filter
                                .as_ref()
                                .is_some_and(|(_, f)| f == &field)
                        {
                            app.nav.patch_pages.filter = None;
                            cx.notify();
                        }
                    })
                    .detach();
                    w.focus(&input.read(cx).focus_handle(), cx);
                    s.nav.patch_pages.filter = Some((key.clone(), input));
                }
                cx.notify();
            }),
        );
        bar = bar.child(measure(app, b, name));
    }
    Filter {
        bar,
        active,
        matches,
    }
}

pub(in crate::app) fn measure(
    _app: &StudioApp,
    button: gpui::Stateful<gpui::Div>,
    _name: &'static str,
) -> gpui::Stateful<gpui::Div> {
    #[cfg(debug_assertions)]
    if _app.editor.patch_sample {
        let hit = _app.editor.lab_targets.clone();
        return button.relative().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    hit.borrow_mut().insert(_name, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    button
}

fn gutter(n: Option<usize>) -> String {
    n.map(|v| v.to_string()).unwrap_or_default()
}

pub(super) fn view(
    app: &StudioApp,
    idea: Option<&str>,
    digest: &str,
    index: usize,
    diff: &str,
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    let page = app.nav.patch_pages.get(digest, index);
    let data = preview(diff, page);
    let total = data.count.div_ceil(PAGE).max(1);
    let control = |name: &'static str, next: Page, cx: &mut Context<StudioApp>| {
        let digest = digest.to_owned();
        let button = button(
            SharedString::from(format!("patch-{digest}-{index}-{name}")),
            name,
            ACCENT,
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            // A display change cannot carry a staged confirmation forward.
            app.nav.repair_confirm = None;
            app.nav.patch_pages.set(&digest, index, next);
            cx.notify();
        }));
        measure(app, button, name)
    };
    let mut bar = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .p_1()
        .child(chip(format!("+{}", data.added), OK))
        .child(chip(format!("−{}", data.removed), ERR))
        .child(control(
            if page.changes {
                "Full patch"
            } else {
                "Changes only"
            },
            Page {
                changes: !page.changes,
                index: 0,
            },
            cx,
        ))
        .child(div().flex_1());
    let draft = idea.map(str::to_owned);
    let expected = digest.to_owned();
    let split = app.nav.window_width >= 1050.;
    let expand = button(
        SharedString::from(format!("draft-preview-{digest}-{index}")),
        "Compare code",
        ACCENT,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        this.nav.repair_confirm = None;
        this.nav.repair_preview = draft.as_deref().and_then(|id| {
            let plan = this.backend.studio()?.repair_view(id).ok()?;
            if plan.digest() != expected {
                return None;
            }
            crate::app::repair_diff::Preview::new(&plan, index, split)
        });
        #[cfg(debug_assertions)]
        if draft.is_none() && this.editor.patch_sample && this.backend.studio().is_none() {
            this.nav.repair_preview = crate::app::repair_diff::Preview::sample(EXAMPLE);
        }
        if this.nav.repair_preview.is_some() {
            window.focus(&this.focus, cx);
        }
        cx.notify();
    }));
    bar = bar.child(measure(app, expand, "Compare code"));
    if page.index > 0 {
        bar = bar.child(control(
            "Previous",
            Page {
                index: page.index - 1,
                ..page
            },
            cx,
        ));
    }
    if total > 1 {
        bar = bar.child(hint(format!("{} / {total}", page.index + 1)));
    }
    if page.index + 1 < total {
        bar = bar.child(control(
            "Next",
            Page {
                index: page.index + 1,
                ..page
            },
            cx,
        ));
    }
    let scroll = SharedString::from(format!(
        "patch-lines-{digest}-{index}-{}-{}",
        page.index, page.changes
    ));
    let mut body = div()
        .id(scroll)
        .min_w_0()
        .overflow_x_scroll()
        .flex()
        .flex_col()
        .text_xs()
        .font_family(MONO);
    for line in data.page {
        let (bg, fg) = match line.kind {
            Kind::Add => (tint(OK), OK),
            Kind::Remove => (tint(ERR), ERR),
            Kind::Hunk => (SELECTED, ACCENT),
            Kind::Header | Kind::Note => (BG, MUTED),
            Kind::Context => (BG, TEXT),
        };
        let code = format!(
            "{:>4} {:>4}  {}",
            gutter(line.old),
            gutter(line.new),
            line.text
        );
        body = body.child(
            div()
                .flex_none()
                .px_2()
                .py(px(2.))
                .whitespace_nowrap()
                .bg(rgb(bg))
                .text_color(rgb(fg))
                .child(code),
        );
    }
    div()
        .min_w_0()
        .rounded_md()
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(BORDER))
        .child(bar)
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unified_patch_counts_lines_and_ignores_headers_and_missing_newline_marker() {
        let text="--- a/f\n+++ b/f\n@@ -2,2 +8,2 @@ fn\n same\n---value\n\\ No newline at end of file\n+++value\n@@ -0,0 +15 @@\n+added\n";
        let full = preview(text, Page::default());
        assert_eq!((full.added, full.removed), (2, 1));
        assert_eq!((full.page[3].old, full.page[3].new), (Some(2), Some(8)));
        assert_eq!(full.page[4].old, Some(3));
        assert_eq!(full.page[6].new, Some(9));
        assert_eq!(full.page[8].new, Some(15));
        let changes = preview(
            text,
            Page {
                changes: true,
                index: 0,
            },
        );
        assert_eq!(changes.count, 6);
        assert_eq!(changes.page[2].kind, Kind::Note);
    }

    #[test]
    fn every_line_remains_reachable_and_the_page_is_bounded() {
        let text = format!("@@ -1 +1,5000 @@\n{}", "+é 測試\n".repeat(5000));
        let mut count = 0;
        for index in 0..5001usize.div_ceil(PAGE) {
            let p = preview(
                &text,
                Page {
                    changes: false,
                    index,
                },
            );
            assert!(p.page.len() <= PAGE);
            count += p.page.len();
            assert_eq!(p.added, 5000);
        }
        assert_eq!(count, 5001);
    }

    #[test]
    fn filter_keeps_original_indices_and_supports_multilingual_paths() {
        let paths = [
            "Assets/Light.cs",
            "Assets/UI/燈光.mat",
            "Assets/UI/Light.cs",
        ];
        assert_eq!(matching(paths.into_iter(), " UI  .cs "), vec![2]);
        assert_eq!(matching(paths.into_iter(), "燈光"), vec![1]);
        assert_eq!(matching(paths.into_iter(), "  "), vec![0, 1, 2]);
        assert!(matching(paths.into_iter(), "not-here").is_empty());
    }

    #[test]
    fn cursor_is_scoped_to_reviewed_digest_and_file() {
        let mut pages = PatchPages::default();
        let changed = Page {
            index: 2,
            changes: true,
        };
        pages.set("a", 0, changed);
        assert_eq!(pages.get("a", 0), changed);
        assert_eq!(pages.get("a", 1), Page::default());
        assert_eq!(pages.get("b", 0), Page::default());
        pages.set("b", 1, changed);
        assert_eq!(pages.get("a", 0), Page::default());
    }
}

#[cfg(debug_assertions)]
impl PatchPages {
    pub(in crate::app) fn sample_filter(&self) -> Option<Entity<TextInput>> {
        self.filter.as_ref().map(|(_, f)| f.clone())
    }
    pub(in crate::app) fn sample_position(&self) -> (usize, bool) {
        let page = self.get("offline-example", 0);
        (page.index, page.changes)
    }
}

#[cfg(debug_assertions)]
// A unified diff between two local test files. No repair request or apply action.
const EXAMPLE: &str = concat!(
    "diff --git a/Assets/Lighting/PierLight.cs b/Assets/Lighting/PierLight.cs\n",
    "index 53378c9..d2ccc8b 100644\n",
    "--- a/Assets/Lighting/PierLight.cs\n",
    "+++ b/Assets/Lighting/PierLight.cs\n",
    "@@ -3,16 +3,17 @@ using UnityEngine;\n",
    " public sealed class PierLight : MonoBehaviour\n",
    " {\n",
    "     [SerializeField] Light lamp;\n",
    "-    [SerializeField] float intensity = 4f;\n",
    "+    [SerializeField] float intensity = 2.5f;\n",
    " \n",
    "     void OnEnable()\n",
    "     {\n",
    "+        if (lamp == null) return;\n",
    "         lamp.enabled = true;\n",
    "-        lamp.intensity = intensity;\n",
    "+        lamp.intensity = Mathf.Max(0f, intensity);\n",
    "     }\n",
    " \n",
    "     void OnDisable()\n",
    "     {\n",
    "-        lamp.enabled = false;\n",
    "+        if (lamp != null) lamp.enabled = false;\n",
    "     }\n",
    " }\n",
);

#[cfg(debug_assertions)]
pub(super) fn sample(app: &StudioApp, cx: &mut Context<StudioApp>) -> gpui::Div {
    let paths = [
        "Assets/Lighting/PierLight.cs",
        "Assets/Lighting/LanternSettings.cs",
    ];
    let files = filter(app, "offline-example", paths.into_iter(), cx);
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(chip("Offline example", WARN))
                .child(title("Review proposed changes"))
                .child(div().flex_1())
                .child(files.bar),
        )
        .child(hint(
            "Read-only sample  ·  No workflow or approval is connected.",
        ));
    if files.matches.is_empty() {
        return panel.child(hint("No matching files."));
    }
    for index in files.matches {
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(chip(
                    if index == 0 { "Combined" } else { "Keep task" },
                    BLUE,
                ))
                .child(paths[index]),
        );
        panel = if index == 0 {
            panel
                .child(hint(
                    "Reduce the lantern intensity and handle a missing Light component.",
                ))
                .child(view(app, None, "offline-example", index, EXAMPLE, cx))
        } else {
            panel.child(hint("Both versions match."))
        };
    }
    panel
}
