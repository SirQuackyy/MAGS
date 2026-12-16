//! Filter the live draft by command, category or current shortcut. A text
//! search owns normal GPUI input, including marked text, until explicitly
//! handed back to the list. A hidden result is never an edit target.
use super::*;
use crate::widgets::TextInput;
use gpui::{Entity, EntityInputHandler};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Custom,
    Draft,
    Fixed,
}
#[derive(Default)]
pub(super) struct Search {
    pub(super) query: String,
    pub(super) scope: Filter,
    pub(super) field: Option<Entity<TextInput>>,
    #[cfg(debug_assertions)]
    targets: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<&'static str, gpui::Bounds<gpui::Pixels>>>,
    >,
}

fn normalized(text: &str) -> String {
    let mut s = text.to_lowercase();
    for (from, to) in [
        ("⌘", "ctrl+"),
        ("⌥", "alt+"),
        ("⇧", "shift+"),
        ("⌃", "ctrl+"),
        ("→", "right"),
        ("←", "left"),
        ("↑", "up"),
        ("↓", "down"),
        ("command+", "ctrl+"),
        ("cmd+", "ctrl+"),
        ("control+", "ctrl+"),
        ("option+", "alt+"),
    ] {
        s = s.replace(from, to);
    }
    s
}
fn chord_tokens(text: &str) -> Vec<String> {
    let mut keys = normalized(text)
        .split(['+', '-'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| {
            match v {
                "cmd" | "command" | "control" => "ctrl",
                "option" => "alt",
                _ => v,
            }
            .to_owned()
        })
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys
}
fn matches(query: &str, title: &str, group: &str, shortcut: &str) -> bool {
    if query.len() > 256 {
        return false;
    }
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    let canonical = normalized(query);
    if canonical.contains('+')
        || canonical.starts_with("ctrl-")
        || canonical.starts_with("cmd-")
        || canonical.starts_with("shift-")
        || canonical.starts_with("alt-")
        || canonical.chars().count() == 1
        || query.chars().count() == 1
    {
        return chord_tokens(query) == chord_tokens(shortcut);
    }
    let corpus = format!(
        "{} {} {}",
        title.to_lowercase(),
        group.to_lowercase(),
        shortcut
    );
    canonical
        .split_whitespace()
        .all(|word| corpus.contains(word))
}

impl Panel {
    pub(super) fn attach_search(&mut self, cx: &mut Context<StudioApp>) {
        if self.search.field.is_some() {
            return;
        }
        let hint = if cfg!(target_os = "macos") {
            "Find command or shortcut   ⌘F"
        } else {
            "Find command or shortcut   Ctrl+F"
        };
        let field = cx.new(|cx| TextInput::new(cx, hint, false));
        cx.observe(&field, |app, field, cx| {
            let Some(p) = app.editor.keyboard.as_mut() else {
                return;
            };
            if p.search.field.as_ref() != Some(&field) || p.stage != Stage::Browse || p.details {
                return;
            }
            let text = &field.read(cx).text;
            if text != &p.search.query {
                p.search.query = text.clone();
                p.note.clear();
                p.reconcile_search();
                cx.notify();
            }
        })
        .detach();
        self.search.field = Some(field);
    }

    pub(super) fn searching(&self) -> bool {
        self.search.scope != Filter::All || !self.search.query.trim().is_empty()
    }

    pub(super) fn matches_row(&self, i: usize) -> bool {
        let (cmd, title, before) = self.rows[i];
        let key = binding(&self.draft, before);
        let allowed = match self.search.scope {
            Filter::All => true,
            Filter::Custom => key != before,
            Filter::Draft => key != binding(&self.initial.effective, before),
            Filter::Fixed => fixed(before),
        };
        allowed && matches(&self.search.query, title, GROUPS[group(cmd)], key)
    }

    pub(super) fn results(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|i| self.matches_row(*i))
            .collect()
    }

    pub(super) fn reconcile_search(&mut self) {
        if !self.searching() {
            self.reveal_selected();
            return;
        }
        let results = self.results();
        if let Some(first) = results.first() {
            if !results.contains(&self.selected) {
                self.selected = *first;
            }
            self.reveal_selected();
        }
    }
    pub(super) fn reveal_selected(&self) {
        let g = group(self.rows[self.selected].0);
        let pos = (0..self.selected)
            .filter(|i| {
                if self.searching() {
                    self.matches_row(*i)
                } else {
                    group(self.rows[*i].0) == g
                }
            })
            .count();
        self.scroll.scroll_to_item(pos);
    }
    pub(super) fn move_result(&self, up: bool) -> Option<usize> {
        let rows = self.results();
        let pos = rows.iter().position(|i| *i == self.selected)?;
        let next = if up {
            (pos + rows.len() - 1) % rows.len()
        } else {
            (pos + 1) % rows.len()
        };
        Some(rows[next])
    }
    pub(super) fn change_filter(&mut self, scope: Filter) {
        self.search.scope = if self.search.scope == scope {
            Filter::All
        } else {
            scope
        };
        self.note.clear();
        self.reconcile_search();
    }
    pub(super) fn clear_search(&mut self, cx: &mut Context<StudioApp>) {
        self.search.query.clear();
        self.search.scope = Filter::All;
        if let Some(field) = &self.search.field {
            field.update(cx, |input, cx| {
                input.take();
                cx.notify();
            });
        }
        self.note.clear();
        self.reveal_selected();
    }
    pub(super) fn search_bar(&self, cx: &mut Context<StudioApp>) -> Div {
        let enabled = self.stage == Stage::Browse && self.picker.is_none();
        let mut bar = row().flex_none().flex_wrap().pb_2();
        if !enabled {
            return bar.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Finish the current change to search again."),
            );
        }
        if let Some(field) = &self.search.field {
            let input = div().flex_1().min_w(px(186.)).child(field.clone());
            #[cfg(debug_assertions)]
            let input = self.mark(input, "keys-find");
            bar = bar.child(input);
        }
        for (id, title, scope) in [
            ("keys-custom", "Custom", Filter::Custom),
            ("keys-draft", "In draft", Filter::Draft),
            ("keys-fixed", "Fixed", Filter::Fixed),
        ] {
            let filter = control(
                cx,
                id,
                title,
                Edit::Filter(scope),
                self.search.scope == scope,
            );
            #[cfg(debug_assertions)]
            let filter = self.mark(filter, id);
            bar = bar.child(filter);
        }
        if self.searching() {
            let clear = control(cx, "keys-clear", "Clear", Edit::Clear, false);
            #[cfg(debug_assertions)]
            let clear = self.mark(clear, "keys-clear");
            bar = bar.child(clear);
        }
        bar
    }
}

impl StudioApp {
    /// Return true when the search field owns the event. Ordinary text and
    /// IME events bubble to the field. Modal commands stop here.
    pub(in crate::app) fn keyboard_search_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(p) = self.editor.keyboard.as_ref() else {
            return false;
        };
        if p.stage != Stage::Browse || p.details || p.picker.is_some() {
            return false;
        }
        let Some(field) = p.search.field.clone() else {
            return false;
        };
        let focus = field.read(cx).focus_handle();
        let typing = focus.is_focused(w);
        if typing && field.update(cx, |input, cx| input.marked_text_range(w, cx).is_some()) {
            return true;
        }
        let chord = normalize(&ev.keystroke);
        let key = chord.as_deref().unwrap_or("");
        if ev.prefer_character_input
            && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.alt)
        {
            return typing;
        }
        match key {
            "ctrl-f" => w.focus(&focus, cx),
            "ctrl-1" | "ctrl-2" | "ctrl-3" => {
                if !ev.is_held {
                    let scope = match key {
                        "ctrl-1" => Filter::Custom,
                        "ctrl-2" => Filter::Draft,
                        _ => Filter::Fixed,
                    };
                    self.edit_key(Edit::Filter(scope), cx);
                }
            }
            "escape" if typing || p.searching() => {
                if !ev.is_held {
                    w.focus(&self.focus, cx);
                    self.edit_key(Edit::Clear, cx);
                }
            }
            "tab" | "shift-tab" if typing => w.focus(&self.focus, cx),
            "enter" | "ctrl-s" | "ctrl-r" | "ctrl-i" if typing => {
                if !ev.is_held && (key != "enter" || p.matches_row(p.selected)) {
                    w.focus(&self.focus, cx);
                }
                return false;
            }
            "up" | "down" => return false,
            _ => return typing,
        }
        cx.stop_propagation();
        cx.notify();
        true
    }
}

#[cfg(debug_assertions)]
impl Panel {
    fn mark<T: gpui::ParentElement + gpui::Styled>(&self, d: T, id: &'static str) -> T {
        if std::env::var("MAGS_KEY_PHASE").as_deref() != Ok("find") {
            return d;
        }
        let targets = self.search.targets.clone();
        d.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    targets.borrow_mut().insert(id, bounds);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
    pub(in crate::app::editor::profile) fn search_field(&self) -> Option<Entity<TextInput>> {
        self.search.field.clone()
    }
    pub(in crate::app::editor::profile) fn target(
        &self,
        id: &str,
    ) -> Option<gpui::Point<gpui::Pixels>> {
        self.search.targets.borrow().get(id).map(|b| b.center())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chord_ownership_handles_aliases_without_partial_chords() {
        for q in [
            "Cmd+Shift+S",
            "shift + ctrl + s",
            "⌘⇧S",
            "Control+Shift+S",
            "ctrl-shift-s",
        ] {
            assert!(matches(q, "Save scene as…", "Edit", "ctrl-shift-s"), "{q}");
            assert!(!matches(q, "Save scene", "Edit", "ctrl-s"));
        }
        assert!(matches("w", "Move", "Scene", "w"));
        assert!(!matches("w", "View", "Scene", "q"));
        assert!(matches("⌘⌥P", "Step", "Play & tools", "ctrl-alt-p"));
        assert!(matches("←", "Previous frame", "Navigation", "left"));
    }
    #[test]
    fn text_and_filter_intersection_uses_the_current_draft() {
        let mut p = Panel::new();
        p.search.query = "unity undo".into();
        p.reconcile_search();
        assert_eq!(p.rows[p.selected].2, "ctrl-z");
        p.change_filter(Filter::Custom);
        assert_eq!(p.move_result(false), None);
        p.search.query = "i".into();
        p.draft.insert("w".into(), "i".into());
        p.reconcile_search();
        assert_eq!(p.rows[p.selected].2, "w");
        p.search.query = "w".into();
        assert!(p.results().is_empty());
        p.search.query.clear();
        p.change_filter(Filter::Draft);
        assert_eq!(p.results(), vec![p.selected]);
        p.draft.insert("e".into(), "o".into());
        assert_eq!(p.move_result(false), p.move_result(true));
    }
}
