//! Narrative tab: ink dialogue lints + knot graph, line ids, character bibles, subtitles,
//! "Generate voices" (plan → explicit confirmation of the count and character total → ElevenLabs)
//! and "Write dialogue…" (the 2D / UI Design agent in narrative mode, Quick-Edit review path).

use super::graph_view::graph_view;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::sync::Arc;
use studio_core::events::Level;
use studio_core::narrative::graph::{Finding, Severity};
use studio_core::narrative::lines::LineKind;
use studio_core::narrative::voice::{self, VoicePlan};
use studio_core::narrative::{self, characters, NarrativeReport};

mod line_ids;
mod playback;
#[cfg(debug_assertions)]
mod replay;
mod takes;

#[derive(Default)]
pub struct NarrativeUi {
    ids: line_ids::State,
    #[cfg(debug_assertions)]
    replay_started: bool,
    voice_take: takes::State,
    playback: playback::State,
    report: Option<NarrativeReport>,
    loaded: bool,
    scanning: bool,
    story: usize,
    selected: Option<String>,
    selected_finding: Option<Finding>,
    brief: Option<Entity<TextInput>>,
    new_char: Option<Entity<TextInput>>,
    /// Set by "Generate voices…": shown for confirmation, nothing is sent before Confirm.
    plan: Option<VoicePlan>,
    generating: bool,
    status: Option<String>,
}

pub(super) fn severity_color(s: Severity) -> u32 {
    match s {
        Severity::Error => ERR,
        Severity::Warning => WARN,
        Severity::Info => MUTED,
    }
}

pub(super) fn finding_row(ix: usize, f: &Finding) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("fnd-{ix}")))
        .flex()
        .flex_col()
        .pl_1()
        .child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(chip(f.severity.label(), severity_color(f.severity)))
                .child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).child(f.kind.clone()))
                .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(f.message.clone())),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("{}{}", if f.location().is_empty() { String::new() } else { format!("{} · ", f.location()) }, f.hint)))
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, multiline: bool) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, multiline))
}

fn dialogue_lines<'a>(
    report: &'a NarrativeReport,
    story: &'a narrative::StorySummary,
    section: &'a str,
) -> impl Iterator<Item = &'a narrative::lines::DialogueLine> + Clone {
    report.lines.iter().filter(move |line| {
        line.section == section && story.files.contains(&line.file)
    })
}

/// Only lints whose subject represents a section can select a graph node.
fn finding_story(report: &NarrativeReport, finding: &Finding) -> Option<usize> {
    if !matches!(
        finding.kind.as_str(),
        "unknown-target" | "no-start" | "unused-function" | "unreachable"
            | "choice-nowhere" | "loose-end" | "duplicate-id"
    ) {
        return None;
    }
    let file = finding.file.as_ref()?;
    finding.line?;
    let mut owners = report.stories.iter().enumerate().filter(|(_, story)| story.files.contains(file));
    let (index, _) = owners.next()?;
    if owners.next().is_some() {
        return None;
    }
    report.graphs.get(index)?.nodes.iter().any(|node| node.id == finding.subject).then_some(index)
}

fn dialogue_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    color: u32,
    _group: &'static str,
    _index: usize,
    _cx: &mut Context<StudioApp>,
) -> gpui::Stateful<gpui::Div> {
    let button = button(id, label, color);
    #[cfg(debug_assertions)]
    if std::env::var("MAGS_CHECK_DIALOGUE_BRANCHES").as_deref() == Ok("1") {
        return replay::measure(button, _group, _index, _cx);
    }
    button
}

impl StudioApp {
    fn narrative_rescan(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.narrative_ui.scanning {
            return;
        }
        self.narrative_ui.scanning = true;
        let owner = Arc::downgrade(&s);
        let root = s.paths.root.clone();
        self.run_bg("narrative", async move {
            Ok(tokio::task::spawn_blocking(move || narrative::analyze(&root)).await)
        }, cx, move |app, result| {
            if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) {
                return;
            }
            let ui = &mut app.narrative_ui;
            ui.scanning = false;
            match result {
                Ok(report) => {
                    let previous = ui.report.as_ref().and_then(|r| r.stories.get(ui.story));
                    let next = previous.and_then(|story| {
                        report.stories.iter().position(|s| s.main_file == story.main_file)
                    });
                    if next.is_none() { ui.playback = Default::default(); }
                    ui.story = next.unwrap_or_default();
                    let node = next.and(ui.selected.take()).filter(|node| {
                        report.graphs.get(ui.story).is_some_and(|g| g.nodes.iter().any(|n| n.id == *node))
                    });
                    ui.selected = node.or_else(|| report.graphs.get(ui.story)?.nodes.first().map(|n| n.id.clone()));
                    ui.voice_take = Default::default();
                    ui.selected_finding = None;
                    ui.report = Some(report);
                }
                Err(error) => app.backend.log(Level::Error, "narrative", format!("Dialogue scan failed: {error}")),
            }
        });
    }

    fn select_dialogue_node(&mut self, node: String) {
        self.narrative_ui.selected = Some(node);
        self.narrative_ui.selected_finding = None;
        self.narrative_ui.voice_take = Default::default();
    }

    pub(super) fn narrative_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if self.narrative_ui.brief.is_none() {
            self.narrative_ui.brief = Some(input(cx, "Scene brief, e.g. \"Ann meets the player at the docks; she wants the map but won't say why\"", true));
            self.narrative_ui.new_char = Some(input(cx, "New character name", false));
        }
        self.scope_line_ids();
        if !self.narrative_ui.loaded {
            self.narrative_ui.loaded = true;
            self.narrative_rescan(cx);
        }
        #[cfg(debug_assertions)]
        self.check_dialogue_branches(cx);
        let ui = &self.narrative_ui;
        let has_project = self.backend.studio().is_some();
        let report = ui.report.clone().unwrap_or_default();
        let errors = report.errors();
        let warnings = report.findings.iter().filter(|f| f.severity == Severity::Warning).count();
        let lines = report.lines.iter().filter(|l| l.kind == LineKind::Line).count();
        let no_id = report.lines.iter().filter(|l| l.kind == LineKind::Line && l.id.is_none()).count();
        let story_ix = ui.story.min(report.stories.len().saturating_sub(1));
        let selected = ui.selected.clone();
        let selected_finding = ui.selected_finding.clone();
        let story = report.stories.get(story_ix);
        let graph = report.graphs.get(story_ix);
        let plan = ui.plan.clone();
        let generating = ui.generating;
        let scanning = ui.scanning;
        let status = ui.status.clone();
        let brief = ui.brief.clone();
        let new_char = ui.new_char.clone();

        let mut root = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "ink scripts (any .ink under Assets/, written to {}) · character bibles in {} · ids are the shared key for voice clips (<id>.wav) and the `{}` subtitle table. See docs/narrative.md.",
                narrative::NARRATIVE_DIR,
                characters::CHARACTERS_DIR,
                narrative::SUBTITLE_TABLE
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(chip(format!("{} stor{}", report.stories.len(), if report.stories.len() == 1 { "y" } else { "ies" }), ACCENT))
                    .child(chip(format!("{lines} line(s)"), MUTED))
                    .when(errors > 0, |d| d.child(chip(format!("{errors} error(s)"), ERR)))
                    .when(warnings > 0, |d| d.child(chip(format!("{warnings} warning(s)"), WARN)))
                    .when(no_id > 0, |d| d.child(chip(format!("{no_id} without #id"), WARN)))
                    .child(div().flex_1())
                    .child(button("nv-rescan", if self.narrative_ui.scanning { "Scanning…" } else { "Re-scan" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.narrative_rescan(cx);
                        cx.notify();
                    })))
                    .children(self.line_id_button(cx))
                    .when(!self.editor_visible(), |d| d.child(button("nv-ids", "Add missing line ids", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let root = s.paths.root.clone();
                            this.run_bg("narrative", async move { tokio::task::spawn_blocking(move || narrative::write_missing_ids(&root)).await? }, cx, |app, e: narrative::lines::IdEdit| {
                                app.backend.log(Level::Info, "narrative", format!("added {} line id(s) in {} file(s){}", e.inserted.len(), e.files.len(), if e.manual.is_empty() { String::new() } else { format!("; {} line(s) need an id by hand (choices / gathers with diverts)", e.manual.len()) }));
                                app.narrative_ui.loaded = false;
                            });
                        }
                        cx.notify();
                    }))))
                    .child(button("nv-subs", "Sync subtitles", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            this.run_bg("narrative", async move { s.narrative_sync_subtitles().await }, cx, |app, n: usize| app.narrative_ui.status = Some(format!("{n} subtitle line(s) written to the {} table", narrative::SUBTITLE_TABLE)));
                        }
                        cx.notify();
                    })))
                    .child(button("nv-voices", "Generate voices…", if generating { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        if let (Some(s), false) = (this.backend.studio(), this.narrative_ui.generating) {
                            let root = s.paths.root.clone();
                            let owner = Arc::downgrade(&s);
                            this.run_bg("narrative", async move { Ok(tokio::task::spawn_blocking(move || crate::backend::narrative::plan(&root, vec![])).await?) }, cx, move |app, p: VoicePlan| {
                                if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) {
                                    return;
                                }
                                if p.jobs.is_empty() {
                                    app.narrative_ui.status = Some(format!("nothing to generate — {}", voice::summary(&p)));
                                    app.narrative_ui.plan = None;
                                } else {
                                    app.narrative_ui.plan = Some(p);
                                }
                            });
                        }
                        cx.notify();
                    }))),
            );
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }
        if let Some(p) = plan {
            let n = p.jobs.len();
            let speakers: std::collections::BTreeSet<&str> = p.jobs.iter().map(|j| j.speaker.as_str()).collect();
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Send {n} line(s) to ElevenLabs text-to-speech?")))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(voice::summary(&p)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Speakers: {} · clips go to {}/<id>.wav (uncommitted changes in your project) · uses ELEVENLABS_API_KEY from Settings → API keys", speakers.into_iter().collect::<Vec<_>>().join(", "), voice::VOICE_DIR)))
                    .children(p.jobs.iter().take(8).map(|j| div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("{} · {}: {}", j.line_id, j.speaker, j.text))))
                    .when(n > 8, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… and {} more", n - 8))))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(primary("nv-confirm", format!("Generate {n} clip(s)"), OK).on_click(cx.listener(|this, _, _, cx| {
                                let (Some(s), Some(p)) = (this.backend.studio(), this.narrative_ui.plan.take()) else { return };
                                this.narrative_ui.generating = true;
                                let owner = Arc::downgrade(&s);
                                let fut = this.backend.generate_voices(s.paths.root.clone(), p);
                                this.run_bg("narrative", fut, cx, move |app, r: crate::backend::narrative::VoiceRun| {
                                    if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) {
                                        return;
                                    }
                                    app.narrative_ui.generating = false;
                                    let msg = format!("generated {} voice clip(s) in {}{}", r.generated.len(), r.folder, if r.failed.is_empty() { String::new() } else { format!("; {} failed: {}", r.failed.len(), r.failed.first().map(|f| f.1.clone()).unwrap_or_default()) });
                                    app.backend.log(if r.failed.is_empty() { Level::Info } else { Level::Warn }, "narrative", msg.clone());
                                    app.narrative_ui.status = Some(msg);
                                });
                                cx.notify();
                            })))
                            .child(button("nv-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.narrative_ui.plan = None;
                                cx.notify();
                            }))),
                    ),
            );
        }
        if generating {
            root = root.child(div().text_xs().text_color(rgb(ACCENT)).child("Generating voice clips… (the log shows progress and errors)"));
        }
        if let Some(st) = status {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(st));
        }

        root = root.children(self.line_id_review(cx));

        root = root.child(desk.heading("Dialogue graph", "Browse the Ink script"));
        if report.stories.len() > 1 {
            root = root.child(div().flex().flex_wrap().gap_1().children(report.stories.iter().enumerate().map(|(i, story)| {
                let label = story.main_file.strip_prefix("Assets/").unwrap_or(&story.main_file).to_owned();
                dialogue_button(("nv-story", i as u64), label, if i == story_ix { ACCENT } else { MUTED }, "story", i, cx)
                    .tab_index(0)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let ui = &mut app.narrative_ui;
                        if ui.story != i { ui.playback = Default::default(); }
                        ui.story = i;
                        ui.selected = ui.report.as_ref()
                            .and_then(|r| r.graphs.get(i))
                            .and_then(|g| g.nodes.first())
                            .map(|n| n.id.clone());
                        ui.voice_take = Default::default();
                        ui.selected_finding = None;
                        cx.notify();
                    }))
            })));
        }
        if let Some(story) = story.filter(|_| self.editor_visible()) {
            root = root.child(self.ink_preview(&story.main_file, cx));
        }
        if let (Some(story), Some(graph), Some(sel)) = (story, graph, selected.as_deref()) {
            let start = graph.nodes.first().map(|n| n.id.clone()).filter(|id| id != sel);
            let belongs = |file: &str| story.files.iter().any(|f| f == file);
            let here = report.findings.iter().filter(|f| {
                f.subject == sel && f.file.as_deref().is_some_and(belongs)
                    && selected_finding.as_ref() != Some(*f)
            });
            let lines = dialogue_lines(&report, story, sel);
            let line_count = lines.clone().count();
            root = root
                .child(div().text_xs().text_color(rgb(MUTED)).child(story.main_file.clone()))
                .child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{sel} · {line_count} script lines")))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Static script branch map"))
                .when_some(selected_finding.as_ref().filter(|f| f.subject == sel), |d, finding| {
                    let exact_line = lines.clone().find(|line| {
                        finding.file.as_deref() == Some(line.file.as_str()) && finding.line == Some(line.line)
                    });
                    d.child(div()
                        .id("nv-finding-source")
                        .p_2().rounded_md().bg(rgb(PANEL2))
                        .flex().flex_col().gap_1()
                        .child(div().text_xs().text_color(rgb(severity_color(finding.severity))).child(finding.message.clone()))
                        .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(finding.location()))
                        .when_some(exact_line, |d, line| {
                            d.child(div().text_xs().text_color(rgb(TEXT)).child(line.text.clone()))
                        })
                        .child(div().text_xs().text_color(rgb(TEXT)).child(finding.hint.clone())))
                })
                .child(div().flex().flex_wrap().gap_1()
                    .when_some(start, |row, start| row.child(
                        dialogue_button("nv-story-start", "Story start", MUTED, "start", 0, cx)
                            .tab_index(0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.select_dialogue_node(start.clone());
                                cx.notify();
                            })),
                    ))
                    .children(graph.edges.iter().enumerate().filter(|(_, edge)| edge.from == sel && edge.to != sel)
                        .map(|(i, edge)| {
                            let target = edge.to.clone();
                            let label = if edge.weak { format!("Reference · {target}") } else { format!("Branch · {target}") };
                            dialogue_button(("nv-branch", i as u64), label, ACCENT, "branch", i, cx)
                                .tab_index(0)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.select_dialogue_node(target.clone());
                                    cx.notify();
                                }))
                        }),
                ))
                .when(line_count > 0, |d| d.child(div()
                    .id("nv-transcript")
                    .max_h(gpui::px(145.))
                    .overflow_y_scroll()
                    .children(lines.take(40).map(|line| self.dialogue_voice_line(line, cx)))
                    .when(line_count > 40, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Showing the first 40 script lines."))),
                ))
                .children(here.enumerate().map(|(i, f)| finding_row(10_000 + i, f)))
                .child(graph_view("nv-graph", graph, 260.0, Some(sel), StudioApp::select_dialogue_node, cx));
        } else if !scanning {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "No Ink scripts found. Add {}/main.ink or use Write dialogue.", narrative::NARRATIVE_DIR
            )));
        }
        if let Some(takes) = self.voice_take_review(cx) {
            root = root.child(desk.heading("Voice takes", "Recorded voice takes")).child(takes);
        }

        // findings
        root = root.child(desk.heading("Findings", SharedString::from(format!("FINDINGS ({})", report.findings.len()))));
        if report.findings.is_empty() && !report.stories.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(OK)).child("dialogue_check is clean."));
        }
        let owner = self.backend.studio().map(|studio| Arc::downgrade(&studio));
        root = root.children(report.findings.iter().take(200).enumerate().map(|(i, finding)| {
            let row = div().flex().items_start().gap_2()
                .child(div().flex_1().min_w_0().child(finding_row(i, finding)));
            if scanning || finding_story(&report, finding).is_none() {
                return row;
            }
            let finding = finding.clone();
            let owner = owner.clone();
            row.child(dialogue_button(("nv-finding", i as u64), "Show branch", ACCENT, "finding", i, cx)
                .flex_shrink_0()
                .tab_index(0)
                .on_click(cx.listener(move |app, _, window, cx| {
                    let ui = &app.narrative_ui;
                    if ui.scanning || !owner.as_ref().zip(app.backend.studio()).is_some_and(|(owner, studio)| {
                        owner.ptr_eq(&Arc::downgrade(&studio))
                    }) {
                        return;
                    }
                    let Some(report) = &ui.report else { return };
                    if report.findings.get(i) != Some(&finding) {
                        return;
                    }
                    let Some(story) = finding_story(report, &finding) else { return };
                    app.select_dialogue_node(finding.subject.clone());
                    if app.narrative_ui.story != story { app.narrative_ui.playback = Default::default(); }
                    app.narrative_ui.story = story;
                    app.narrative_ui.selected_finding = Some(finding.clone());
                    if let Some(anchor) = app.nav.sections.anchor("Dialogue graph") {
                        anchor.scroll_to(window, cx);
                    }
                    cx.notify();
                })))
        }));

        // characters
        root = root.child(desk.heading("Characters", SharedString::from(format!("CHARACTERS ({})", report.characters.len()))));
        root = root.children(report.characters.iter().map(|c| {
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().text_xs().text_color(rgb(TEXT)).child(c.name.clone()))
                .child(chip(if c.voice_id.is_some() { "voice set" } else { "no voiceId" }, if c.voice_id.is_some() { OK } else { WARN }))
                .child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).truncate().child(c.path.clone()))
        }));
        if !report.unknown_speakers.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(WARN)).child(format!("Speakers without a bible: {}", report.unknown_speakers.join(", "))));
        }
        root = root.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .when_some(new_char, |d, e| d.child(div().w(gpui::px(260.)).child(e)))
                .child(button("nv-newchar", "New character", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let name = this.narrative_ui.new_char.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
                    if let (Some(s), false) = (this.backend.studio(), name.is_empty()) {
                        match characters::create(&s.paths.root, &name) {
                            Ok(rel) => {
                                this.backend.log(Level::Info, "narrative", format!("created {rel} — fill in Voice / Vocabulary / Goals (and voiceId for voice lines)"));
                                if let Some(e) = &this.narrative_ui.new_char {
                                    e.update(cx, |t, _| t.text.clear());
                                }
                                this.narrative_ui.loaded = false;
                            }
                            Err(e) => this.backend.log(Level::Error, "narrative", format!("{e:#}")),
                        }
                    }
                    cx.notify();
                }))),
        );

        // writer
        root.child(desk.heading("Write dialogue", "WRITE DIALOGUE (2D / UI Design agent, narrative mode — you review the diff)"))
            .when_some(brief, |d, e| d.child(e))
            .child(
                div().flex().gap_1().child(primary("nv-write", "Write dialogue…", OK).on_click(cx.listener(|this, _, _, cx| {
                    let brief = this.narrative_ui.brief.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default();
                    if let Some(s) = this.backend.studio() {
                        if let Some(e) = &this.narrative_ui.brief {
                            e.update(cx, |t, _| t.text.clear());
                        }
                        this.run_bg("narrative", async move { s.narrative_write(&brief) }, cx, |app, idea: String| {
                            app.backend.log(Level::Info, "narrative", format!("{idea}: the writer is on it (the Quick Edit card shows the result)"));
                        });
                    }
                    cx.notify();
                }))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finding_selects_only_the_story_owning_its_source_section() {
        let report = narrative::analyze_files(
            &[
                ("Assets/A.ink".into(), "-> harbor\n=== harbor ===\n-> missing\n".into()),
                ("Assets/B.ink".into(), "-> harbor\n=== harbor ===\n-> END\n".into()),
            ],
            vec![],
        );
        let finding = report.findings.iter().find(|f| f.kind == "unknown-target").unwrap();
        assert_eq!(finding_story(&report, finding), Some(0));
        let mut unrelated = finding.clone();
        unrelated.kind = "unused-variable".into();
        assert_eq!(finding_story(&report, &unrelated), None);
        let mut no_location = finding.clone();
        no_location.line = None;
        assert_eq!(finding_story(&report, &no_location), None);
        let mut ambiguous = report.clone();
        ambiguous.stories[1].files.push(finding.file.clone().unwrap());
        assert_eq!(finding_story(&ambiguous, finding), None);
    }
}
