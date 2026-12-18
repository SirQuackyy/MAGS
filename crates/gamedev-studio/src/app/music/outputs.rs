//! The Inspector follows the selected source, never a rendered mix or a different project.
use super::{editor::waveform, MusicProject, Sel, StudioApp};
use crate::app::editor::PreviewScope;
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, TEXT},
};
use gpui::{div, prelude::*, rgb, Context, Div};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) struct Sources {
    pub files: Vec<PathBuf>,
    pub focus: Option<usize>,
    pub caption: String,
}

fn relative_audio(file: &str) -> Option<PathBuf> {
    let path = Path::new(file);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    (matches!(ext.as_str(), "wav" | "mp3" | "ogg" | "flac")
        && studio_core::music::audio_binding(file))
    .then(|| path.to_owned())
}

fn sources(
    project: &MusicProject,
    cue: Option<&str>,
    selection: &Sel,
    root: &Path,
) -> Option<Sources> {
    let mut files = vec![];
    let mut focus = None;
    let mut omitted = 0;
    let (title, target, entries) = match selection {
        Sel::Stinger(id) => {
            let mut matches = project.stingers.iter().filter(|s| s.id == *id);
            let sound = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            (
                format!("Stinger · {id}"),
                Some(id),
                vec![(&sound.id, &sound.file)],
            )
        }
        _ => {
            let (id, layer) = match selection {
                Sel::Layer(id, layer) => (id.as_str(), Some(layer)),
                Sel::Cue(id) => (id.as_str(), None),
                _ => (cue?, None),
            };
            let mut matches = project.cues.iter().filter(|c| c.id == id);
            let cue = matches.next()?;
            if matches.next().is_some()
                || layer
                    .is_some_and(|target| cue.layers.iter().filter(|l| l.id == *target).count() > 1)
            {
                return None;
            }
            (
                format!("Cue · {id}"),
                layer,
                cue.layers.iter().map(|l| (&l.id, &l.file)).collect(),
            )
        }
    };
    let mut linked = std::collections::HashMap::new();
    for (id, file) in entries {
        let Some(rel) = relative_audio(file) else {
            omitted += 1;
            continue;
        };
        let index = *linked.entry(rel.clone()).or_insert_with(|| {
            files.push(root.join(rel));
            files.len() - 1
        });
        if target == Some(id) {
            focus = Some(index);
        }
    }
    let mut caption = title;
    if let Some(target) = target.filter(|_| !matches!(selection, Sel::Stinger(_))) {
        caption.push_str(&format!(" / {target}"));
    } else if target.is_none() && !files.is_empty() {
        focus = Some(0);
    }
    if omitted > 0 {
        caption.push_str(&format!(" · {omitted} unlinked or unsupported"));
    }
    if let Some(i) = focus {
        let name = files[i].file_name()?.to_string_lossy();
        caption.push_str(&format!("\n{name} · original audio"));
    } else {
        caption.push_str(if matches!(selection, Sel::Stinger(_)) {
            "\nLink this stinger to WAV, OGG, MP3 or FLAC."
        } else {
            "\nSelect a layer linked to WAV, OGG, MP3 or FLAC."
        });
    }
    // Do not substitute another stem when the requested one is outside the viewer limit.
    if files.len() > 512 {
        if let Some(i) = focus.filter(|i| *i >= 512) {
            files.swap(511, i);
            focus = Some(511);
        }
        files.truncate(512);
        caption.push_str(" · first 512 including selection");
    }
    Some(Sources {
        files,
        focus,
        caption,
    })
}

impl super::MusicUi {
    pub(in crate::app) fn review_sources(&self, root: &Path) -> Option<Sources> {
        if self.loaded_root.as_deref() != Some(root) {
            return None;
        }
        sources(self.project.as_ref()?, self.cue.as_deref(), &self.sel, root)
    }
}

impl super::StudioApp {
    // Re-check the current document, layer and project just before crossing panels.
    pub(in crate::app) fn inspect_music_source(
        &mut self,
        expected: &Sources,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.tab != crate::app::Tab::Music || !self.editor_visible() {
            return;
        }
        self.inspect_current_music_source(expected, cx);
    }

    fn inspect_current_music_source(&mut self, expected: &Sources, cx: &mut Context<Self>) {
        if self.music_ui.confirm.is_some()
            || self.music_ui.editing.is_some()
            || self.music_ui.busy.is_some()
            || (self.backend.studio().is_some() && self.music_session().is_none())
        {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let Some(current) = self.music_ui.review_sources(&root) else {
            return;
        };
        if current != *expected || current.focus.is_none() {
            return;
        }
        self.music_stop();
        self.inspect_tool_files_at(current.files, current.focus, "Music stems", cx);
    }
}

impl StudioApp {
    pub(in crate::app) fn music_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let hint = |text: &'static str| div().text_xs().text_color(rgb(MUTED)).child(text);
        let ui = &self.music_ui;
        let Some((root, project)) = self.output_root().zip(ui.project.as_ref()) else {
            return hint("Open Music controls to choose a cue.");
        };
        let Some(current) = ui.review_sources(&root) else {
            return hint("Open Music controls to choose a source.");
        };
        let cue_id = match &ui.sel {
            Sel::Layer(cue, _) | Sel::Cue(cue) => Some(cue.as_str()),
            Sel::Stinger(_) => None,
            _ => ui.cue.as_deref(),
        };
        let layers = cue_id
            .and_then(|id| project.cue(id))
            .map(|cue| {
                cue.layers
                    .iter()
                    .filter(|layer| relative_audio(&layer.file).is_some())
                    .map(|layer| {
                        (
                            Sel::Layer(cue.id.clone(), layer.id.clone()),
                            layer.file.as_str(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let focused = current.focus.and_then(|index| current.files.get(index));
        let selected = layers
            .iter()
            .position(|(sel, _)| sel == &ui.sel)
            .or_else(|| {
                (!matches!(ui.sel, Sel::Layer(_, _)))
                    .then(|| {
                        layers.iter().position(|(_, file)| {
                            relative_audio(file)
                                .is_some_and(|path| focused == Some(&root.join(path)))
                        })
                    })
                    .flatten()
            });
        let mut controls = div().flex().flex_wrap().items_center().gap_1();
        let revision = ui.revision.receipt();
        let original_selection = &ui.sel;
        if let Some(selected) = selected {
            for (id, title, index) in [
                (
                    "music-dock-previous",
                    "Previous layer",
                    selected.checked_sub(1),
                ),
                (
                    "music-dock-next",
                    "Next layer",
                    (selected + 1 < layers.len()).then_some(selected + 1),
                ),
            ] {
                let Some(index) = index else { continue };
                let selection = layers[index].0.clone();
                let scope = scope.clone();
                let original_selection = original_selection.clone();
                let revision = revision.clone();
                let root = root.clone();
                controls = controls.child(button(id, title, ACCENT).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if scope.current(app, w, cx)
                            && app.music_dock_current(&root, &revision, &original_selection)
                        {
                            app.music_ui.sel = selection.clone();
                            cx.notify();
                        }
                    },
                )));
            }
        }
        let chart = selected.map(|index| {
            let file = layers[index].1;
            match ui.waves.peaks(file) {
                Some(peaks) => div()
                    .flex()
                    .child(waveform(peaks, 4, 20, None, ACCENT, true, 62.)),
                None => div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(ui.waves.status(file)),
            }
        });
        if let Some(index) = selected.filter(|_| self.music_session().is_some()) {
            let file = layers[index].1.to_owned();
            let scope = scope.clone();
            let root = root.clone();
            let revision = revision.clone();
            let original_selection = original_selection.clone();
            controls = controls.child(
                button("music-dock-refresh", "Refresh waveform", MUTED).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if scope.current(app, w, cx)
                            && app.music_dock_current(&root, &revision, &original_selection)
                        {
                            app.music_ui.waves.forget(&file);
                            app.music_ensure_peaks(cx);
                            cx.notify();
                        }
                    },
                )),
            );
        }
        if current.focus.is_some() {
            let scope = scope.clone();
            let root = root.clone();
            let original_selection = original_selection.clone();
            let expected = Sources {
                files: current.files.clone(),
                focus: current.focus,
                caption: current.caption.clone(),
            };
            controls = controls.child(
                button("music-dock-inspect", "Inspect source", ACCENT).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if scope.current(app, w, cx)
                            && app.music_dock_current(&root, &revision, &original_selection)
                        {
                            app.inspect_current_music_source(&expected, cx);
                        }
                    },
                )),
            );
        }
        let mut lines = current.caption.lines();
        let heading = lines.next().unwrap_or("Music source").to_owned();
        let details = lines.next().unwrap_or_default().to_owned();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .text_xs()
            .child(div().truncate().text_color(rgb(TEXT)).child(heading))
            .child(div().truncate().text_color(rgb(MUTED)).child(details))
            .child(controls)
            .children(chart)
    }

    fn music_dock_current(
        &self,
        root: &Path,
        revision: &super::session::Receipt,
        selection: &Sel,
    ) -> bool {
        let ui = &self.music_ui;
        self.output_root().as_deref() == Some(root)
            && ui.loaded_root.as_deref() == Some(root)
            && (self.backend.studio().is_none() || self.music_session().is_some())
            && ui.sel == *selection
            && ui.revision.accepts(revision)
            && ui.busy.is_none()
            && ui.editing.is_none()
            && ui.confirm.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::music::{template, Template};

    #[test]
    fn cue_preview_opens_the_chosen_stem_even_when_another_layer_shares_it() {
        let mut p = template(Template::Action, "Lab");
        let cue = &mut p.cues[0];
        let mut layer = cue.layers[0].clone();
        cue.layers.clear();
        for (name, file) in [
            ("pad", "Assets/Pad.wav"),
            ("bass", "Assets/Bass.WAV"),
            ("echo", "Assets/Pad.wav"),
            ("bad", "../Other.wav"),
            ("todo", ""),
        ] {
            layer.id = name.into();
            layer.file = file.into();
            cue.layers.push(layer.clone());
        }
        let id = cue.id.clone();
        let selected = |key: &str| {
            sources(
                &p,
                None,
                &Sel::Layer(id.clone(), key.into()),
                Path::new("Project"),
            )
            .unwrap()
        };
        let bass = selected("bass");
        assert_eq!(
            bass.files,
            vec![
                PathBuf::from("Project/Assets/Pad.wav"),
                PathBuf::from("Project/Assets/Bass.WAV")
            ]
        );
        assert_eq!(bass.focus, Some(1));
        assert!(bass.caption.contains("2 unlinked"));
        assert_eq!(selected("echo").focus, Some(0));
        for missing in ["bad", "todo", "deleted"] {
            assert_eq!(selected(missing).focus, None);
        }
        assert!(sources(
            &p,
            Some(&id),
            &Sel::Stinger("deleted".into()),
            Path::new("Project")
        )
        .is_none());
    }

    #[test]
    fn repeated_ids_are_not_a_stable_review_target() {
        let mut p = template(Template::Action, "Lab");
        let mut dupe = p.cues[0].layers[0].clone();
        let selection = Sel::Layer(p.cues[0].id.clone(), dupe.id.clone());
        dupe.file = "Assets/Different.wav".into();
        p.cues[0].layers.push(dupe);
        assert!(sources(&p, None, &selection, Path::new("Project")).is_none());
        let mut sound = p.stingers[0].clone();
        let selection = Sel::Stinger(sound.id.clone());
        let empty = sources(&p, None, &selection, Path::new("Project")).unwrap();
        assert!(empty.caption.contains("Link this stinger"));
        assert!(empty.focus.is_none());
        sound.file = "Assets/Alert.wav".into();
        p.stingers.push(sound);
        assert!(sources(&p, None, &selection, Path::new("Project")).is_none());
    }

    #[test]
    fn invalid_or_external_bindings_never_point_at_other_project_files() {
        for file in [
            "",
            "a.toml",
            "/else.wav",
            "../outside.ogg",
            "./outside.mp3",
            "A/../../B.wav",
            "C:/other.wav",
            "Assets\\other.wav",
            "Assets/a.aiff",
        ] {
            assert_eq!(relative_audio(file), None, "{file}");
        }
    }
}
