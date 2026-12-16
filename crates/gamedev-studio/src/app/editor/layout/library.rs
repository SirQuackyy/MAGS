//! Named snapshots live beside the v1 presets. Older installations can still
//! read the presets and cannot overwrite the user's named copies.
use super::*;
#[cfg(debug_assertions)]
mod replay;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, WARN},
    InputEvent, TextInput,
};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const MAX_SAVES: usize = 24;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Snapshot {
    name: String,
    mode: Mode,
    ratios: Ratios,
    tool: tool_dock::Placement,
    windows: [Option<floating::Placement>; 3],
}
impl Snapshot {
    fn new(name: String, prefs: Layouts) -> Self {
        let i = prefs.active as usize;
        Self {
            name,
            mode: prefs.active,
            ratios: prefs.current(),
            tool: prefs.tools[i],
            windows: prefs.windows[i],
        }
    }
    fn apply(&self, prefs: &mut Layouts) {
        let i = self.mode as usize;
        prefs.ratios[i] = self.ratios;
        prefs.tools[i] = self.tool;
        prefs.windows[i] = self.windows;
        prefs.active = self.mode;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shelf {
    version: u8,
    rows: Vec<Snapshot>,
}
impl Default for Shelf {
    fn default() -> Self {
        Self {
            version: 1,
            rows: vec![],
        }
    }
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= 40
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '/' | '\\' | ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !matches!(
            name.to_lowercase().as_str(),
            "studio" | "playtest" | "review" | "." | ".."
        )
}
impl Shelf {
    fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unsupported saved layout version");
        ensure!(self.rows.len() <= MAX_SAVES, "Saved layout limit reached");
        let mut names = std::collections::HashSet::new();
        for r in &self.rows {
            ensure!(
                valid_name(&r.name),
                "Use a new name of 1–40 characters without path separators"
            );
            ensure!(
                names.insert(r.name.to_lowercase()),
                "A layout with that name already exists"
            );
            ensure!(
                r.ratios.valid() && r.tool.valid(),
                "Layout proportions out of range"
            );
        }
        Ok(())
    }
    fn load(path: &Path) -> Result<Self> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(m) if m.is_file() && m.len() <= 65_536 => (),
            _ => anyhow::bail!("Invalid saved layout file"),
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?.take(65537).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65536, "Saved layouts too large");
        let value: Self = serde_json::from_slice(&bytes)?;
        value.validate()?;
        Ok(value)
    }
    fn commit(&self, path: &Path, next: &Self) -> Result<()> {
        next.validate()?;
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Invalid preferences folder"))?;
        fs::create_dir_all(dir)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Layouts are being saved. Reopen the list."))?;
        ensure!(
            Self::load(path)?.eq(self),
            "Saved layouts changed. Reopen the list."
        );
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec_pretty(next)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::app::editor) struct Library {
    form: Option<Form>,
    previous: Option<Snapshot>,
}
struct Form {
    input: Entity<TextInput>,
    shelf: Option<Shelf>,
    selected: usize,
    rename: Option<usize>,
    remove: Option<usize>,
    scroll: gpui::ScrollHandle,
    error: Option<String>,
    focus: bool,
}
impl Library {
    pub(in crate::app::editor) fn open(&self) -> bool {
        self.form.is_some()
    }
    fn path() -> Option<PathBuf> {
        Layouts::path().map(|p| p.with_file_name("editor-named-layouts.json"))
    }
}
#[derive(Clone, Copy)]
enum Action {
    Save,
    Rename(usize),
    ReviewRemoval(usize),
    ConfirmRemoval(usize),
    Apply(usize),
    Preset(Mode),
    Revert,
    Reset,
    Cancel,
}
impl StudioApp {
    pub(in crate::app) fn layout_picker_open(&self) -> bool {
        self.editor.library.open()
    }
    pub(in crate::app::editor) fn open_layouts(&mut self, cx: &mut Context<Self>) {
        if !self.editor_visible()
            || self.editor.capture
            || self.editor.resizing.is_some()
            || self.editor.drag.is_some()
            || self.layout_picker_open()
        {
            return;
        }
        let input = cx.new(|cx| TextInput::new(cx, "Name this layout…", false));
        cx.subscribe(&input, |app, field, ev: &InputEvent, cx| {
            let Some(form) = app
                .editor
                .library
                .form
                .as_mut()
                .filter(|f| f.input == field)
            else {
                return;
            };
            // Confirmation is pointer-explicit. A repeated Enter from the name
            // field must never commit a removal or load another snapshot.
            if form.remove.is_some() && !matches!(ev, InputEvent::Cancel) {
                return;
            }
            let action = match ev {
                InputEvent::Cancel => Action::Cancel,
                InputEvent::Nav(delta) => {
                    let n = form.shelf.as_ref().map_or(0, |s| s.rows.len());
                    if form.rename.is_some() {
                        return;
                    }
                    if n > 0 {
                        form.selected =
                            (form.selected as i32 + delta).rem_euclid(n as i32) as usize;
                        form.scroll.scroll_to_item(form.selected);
                    }
                    cx.notify();
                    return;
                }
                InputEvent::Submit(_)
                    if field.read(cx).text.trim().is_empty() && form.rename.is_none() =>
                {
                    Action::Apply(form.selected)
                }
                InputEvent::Submit(_) => Action::Save,
                _ => return,
            };
            app.layout_action(action, cx);
        })
        .detach();
        let shelf = Library::path().and_then(|p| Shelf::load(&p).ok());
        let error = shelf
            .is_none()
            .then(|| "Cannot read saved layouts. Your file is untouched.".into());
        self.editor.library.form = Some(Form {
            input,
            shelf,
            selected: 0,
            rename: None,
            remove: None,
            scroll: gpui::ScrollHandle::new(),
            error,
            focus: true,
        });
        cx.notify();
    }

    fn layout_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let Some(form) = e.library.form.as_mut() else {
            return;
        };
        cx.notify();
        if form.remove.is_some() && !matches!(action, Action::Cancel | Action::ConfirmRemoval(_)) {
            return;
        }
        match action {
            Action::Cancel => (),
            Action::ReviewRemoval(i) => {
                if form.rename.is_none()
                    && form.shelf.as_ref().is_some_and(|s| s.rows.get(i).is_some())
                {
                    form.remove = Some(i);
                    form.error = None;
                }
                return;
            }
            Action::ConfirmRemoval(i) => {
                let Some(shelf) = form.shelf.as_ref() else {
                    return;
                };
                if form.remove != Some(i) || shelf.rows.get(i).is_none() {
                    return;
                }
                let mut next = shelf.clone();
                next.rows.remove(i);
                if !Library::path().is_some_and(|p| shelf.commit(&p, &next).is_ok()) {
                    form.error = Some("Cannot remove. Reopen Layouts to check for changes.".into());
                    return;
                }
                e.message = "Saved copy removed. Current layout retained.".into();
            }
            Action::Save => {
                let Some(shelf) = &form.shelf else { return };
                let mut next = shelf.clone();
                let name = form.input.read(cx).text.trim().to_owned();
                if let Some(i) = form.rename {
                    let Some(row) = next.rows.get_mut(i) else {
                        return;
                    };
                    row.name = name;
                } else {
                    next.rows.push(Snapshot::new(name, e.layouts));
                }
                if let Err(err) = next.validate() {
                    form.error = Some(err.to_string());
                    return;
                }
                if !Library::path().is_some_and(|path| shelf.commit(&path, &next).is_ok()) {
                    form.error = Some("Cannot save. Reopen Layouts to check for changes.".into());
                    return;
                }
                e.message = if form.rename.is_some() {
                    "Layout renamed"
                } else {
                    "Layout saved"
                }
                .into();
            }
            Action::Rename(i) => {
                let Some(row) = form.shelf.as_ref().and_then(|s| s.rows.get(i)) else {
                    return;
                };
                form.input.update(cx, |f, cx| {
                    f.text = row.name.clone();
                    cx.notify();
                });
                form.rename = Some(i);
                form.focus = true;
                form.selected = i;
                form.error = None;
                return;
            }
            Action::Apply(_) | Action::Revert | Action::Preset(_) | Action::Reset => {
                let old = Snapshot::new(String::new(), e.layouts);
                let target = match action {
                    Action::Apply(i) => form.shelf.as_ref().and_then(|s| s.rows.get(i)).cloned(),
                    Action::Revert => e.library.previous.clone(),
                    Action::Preset(mode) => Some(Snapshot::new(
                        String::new(),
                        Layouts {
                            active: mode,
                            ..e.layouts
                        },
                    )),
                    Action::Reset => Some(Snapshot::new(
                        String::new(),
                        Layouts {
                            active: e.mode,
                            ..Default::default()
                        },
                    )),
                    _ => None,
                };
                let Some(target) = target else {
                    form.error = Some("Enter a name to save this layout".into());
                    return;
                };
                let changed = old.mode != target.mode;
                // Recreate any already-open floating panes at the restored bounds,
                // even when restoring a different snapshot of the same mode.
                e.reconcile(false, cx);
                target.apply(&mut e.layouts);
                e.switch_layout(target.mode, false);
                e.library.previous = if matches!(action, Action::Revert) {
                    None
                } else {
                    Some(old)
                };
                if changed || matches!(action, Action::Preset(_)) {
                    e.panel = if e.mode == Mode::Playtest {
                        Panel::Game
                    } else {
                        Panel::Scene
                    };
                    self.go_tab(if target.mode == Mode::Review {
                        Tab::Review
                    } else {
                        Tab::Home
                    });
                }
            }
        }
        self.editor.library.form = None;
        self.palette_pending_blur = true;
    }
}

impl StudioApp {
    fn layout_target(
        &self,
        _name: &'static str,
        button: gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        #[cfg(debug_assertions)]
        if self.editor.lab.is_some()
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("layout-library")
        {
            let hit = self.editor.lab_targets.clone();
            return button.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hit.borrow_mut().insert(_name, bounds);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        button
    }
    pub(in crate::app::editor) fn layout_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        use shell::{label, row};
        let form = self.editor.library.form.as_mut()?;
        if std::mem::take(&mut form.focus) {
            w.focus(&form.input.read(cx).focus_handle(), cx);
        }
        let selected = form.selected;
        let rename = form.rename;
        let remove = form.remove;
        let scroll = form.scroll.clone();
        let input = form.input.clone();
        let error = form.error.clone();
        let entries = form
            .shelf
            .as_ref()
            .map(|s| s.rows.clone())
            .unwrap_or_default();
        let action_button = |id: &'static str,
                             title: &'static str,
                             tint: u32,
                             act: Action,
                             cx: &mut Context<Self>| {
            self.layout_target(id, button(id, title, tint))
                .on_click(cx.listener(move |s, _, _, cx| s.layout_action(act, cx)))
        };
        let mut items = div()
            .id("named-layout-list")
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .overflow_y_scroll();
        if entries.is_empty() {
            items = items.child(label("Save your first layout below.").text_sm().py_2());
        }
        for (i, r) in entries.iter().enumerate() {
            let floats = r.windows.iter().flatten().count();
            items = items.child(
                row()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .id(("apply-named-layout", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_2()
                            .px_2()
                            .cursor_pointer()
                            .rounded_md()
                            .when(i == selected, |d| d.bg(rgb(0x244778)))
                            .hover(|d| d.bg(rgb(0x354868)))
                            .child(div().flex_1().min_w_0().truncate().child(r.name.clone()))
                            .child(
                                label(format!(
                                    "{:?} · {} · {floats} floating",
                                    r.mode,
                                    if r.tool.below { "Below" } else { "Beside" }
                                ))
                                .text_xs(),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.layout_action(Action::Apply(i), cx)
                            })),
                    )
                    .child(
                        self.layout_target(
                            if i == 0 {
                                "rename-first"
                            } else {
                                "rename-other"
                            },
                            button(("rename-layout", i), "Rename", MUTED),
                        )
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.layout_action(Action::Rename(i), cx)),
                        ),
                    ),
            );
        }
        let mut presets = row();
        for (id, mode) in [
            ("layout-studio", Mode::Studio),
            ("layout-playtest", Mode::Playtest),
            ("layout-review", Mode::Review),
        ] {
            let active = self.editor.mode == mode;
            presets = presets.child(
                self.layout_target(
                    id,
                    button(id, format!("{mode:?}"), if active { ACCENT } else { MUTED }),
                )
                .on_click(
                    cx.listener(move |s, _, _, cx| s.layout_action(Action::Preset(mode), cx)),
                ),
            );
        }
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .w(px(466.))
            .max_w_full()
            .max_h(px((f32::from(w.viewport_size().height) - 58.).max(130.)))
            .bg(rgb(0x20242c))
            .border_1()
            .border_color(rgb(0x465269))
            .rounded_lg()
            .shadow_lg()
            .text_sm()
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Layouts"),
                    )
                    .child(action_button(
                        "close-layouts",
                        "Close",
                        MUTED,
                        Action::Cancel,
                        cx,
                    )),
            )
            .child(presets)
            .child(
                row()
                    .child(label("SAVED ON THIS DEVICE").text_xs().flex_1())
                    .child(label(format!("{} / {MAX_SAVES}", entries.len())).text_xs()),
            )
            .child(items)
            .when_some(
                remove.and_then(|i| entries.get(i).map(|row| (i, row))),
                |d, (i, row)| {
                    d.child(div().text_sm().text_color(rgb(WARN)).child(format!(
                        "Remove “{}” from this device? Your current layout will stay open.",
                        row.name
                    )))
                    .child(
                        shell::row()
                            .child(action_button(
                                "cancel-removal",
                                "Keep layout",
                                MUTED,
                                Action::Cancel,
                                cx,
                            ))
                            .child(action_button(
                                "confirm-removal",
                                "Remove saved copy",
                                WARN,
                                Action::ConfirmRemoval(i),
                                cx,
                            )),
                    )
                },
            )
            .when(remove.is_none(), |d| {
                d.child(
                    row()
                        .child(div().flex_1().min_w_0().child(input))
                        .child(action_button(
                            "save-layout",
                            if rename.is_some() {
                                "Rename"
                            } else {
                                "Save as"
                            },
                            ACCENT,
                            Action::Save,
                            cx,
                        )),
                )
            })
            .when_some(error, |d, text| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(text))
            })
            .when(remove.is_none(), |d| {
                d.child(
                    label(
                        "↑ ↓ select · Enter opens a saved layout or saves a new name · Esc closes",
                    )
                    .text_xs(),
                )
                .child(
                    row()
                        .child(action_button(
                            "reset-layout",
                            "Reset current",
                            MUTED,
                            Action::Reset,
                            cx,
                        ))
                        .when(self.editor.library.previous.is_some(), |d| {
                            d.child(action_button(
                                "undo-layout",
                                "Undo layout change",
                                ACCENT,
                                Action::Revert,
                                cx,
                            ))
                        })
                        .when(!entries.is_empty() && rename.is_none(), |d| {
                            d.child(div().flex_1()).child(action_button(
                                "remove-layout",
                                "Remove…",
                                WARN,
                                Action::ReviewRemoval(selected),
                                cx,
                            ))
                        }),
                )
            });
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(40.))
                .pr_2()
                .flex()
                .justify_end()
                .items_start()
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_layouts_preserve_other_modes_and_never_rewrite_a_stale_shelf() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        let empty = Shelf::load(&p).unwrap();
        let mut prefs = Layouts::default();
        prefs.tools[0].below = true;
        prefs.ratios[0].left = 0.24;
        let mut one = empty.clone();
        one.rows.push(Snapshot::new("Lighting".into(), prefs));
        empty.commit(&p, &one).unwrap();
        let read = Shelf::load(&p).unwrap();
        assert_eq!(read, one);
        let mut other = Layouts::default();
        other.ratios[2].right = 0.22;
        read.rows[0].apply(&mut other);
        assert_eq!(other.tools[0], prefs.tools[0]);
        assert_eq!(other.ratios[0], prefs.ratios[0]);
        assert_eq!(other.ratios[2].right, 0.22);
        let mut renamed = one.clone();
        renamed.rows[0].name = "Lighting study".into();
        one.commit(&p, &renamed).unwrap();
        assert!(one.commit(&p, &empty).is_err());
        assert_eq!(Shelf::load(&p).unwrap(), renamed);
        let mut duplicate = renamed.clone();
        duplicate
            .rows
            .push(Snapshot::new("LIGHTING STUDY".into(), prefs));
        assert!(renamed.commit(&p, &duplicate).is_err());
        assert_eq!(Shelf::load(&p).unwrap(), renamed);
    }
    #[test]
    fn reject_incompatible_or_corrupt_layouts_without_clobbering_them() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        for bad in [
            "",
            "Review",
            "studio",
            "a/b",
            "a\\b",
            "A\nB",
            "..",
            "a:b",
            "\u{202e}name",
        ] {
            assert!(!valid_name(bad));
        }
        assert!(valid_name("3D · 照明"));
        for data in [r#"{"version":2,"rows":[]}"#, "{"] {
            fs::write(&p, data).unwrap();
            assert!(Shelf::load(&p).is_err());
            assert!(Shelf::default().commit(&p, &Shelf::default()).is_err());
            assert_eq!(fs::read_to_string(&p).unwrap(), data);
        }
    }
}
