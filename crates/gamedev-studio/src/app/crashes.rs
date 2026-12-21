//! Crashes tab: import player logs, Windows crash folders, macOS crash reports and testers'
//! zips (local files only — nothing is uploaded), browse deduplicated crash groups and file them
//! as backlog bugs; plus the local multiplayer test launcher (host + N clients on 127.0.0.1).

use super::{
    StudioApp,
    editor::{OutputScope, PreviewScope},
    workspace::draft_owner::Owner,
};
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{Context, Div, PathPromptOptions, SharedString, div, prelude::*, rgb};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use studio_core::crashes::{self, CrashGroup, CrashKind};
use studio_core::{engine::Studio, events::Level};

#[derive(Default)]
pub(super) struct CrashesUi {
    owner: Owner<Studio>,
    groups: Vec<CrashGroup>,
    selected: Option<String>,
    show_ignored: bool,
    last: Option<String>,
    import: Option<Arc<()>>,
}

fn age_label(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Files worth importing from a drop (logs, crash reports, zips, folders).
pub(super) fn is_crash_input(p: &Path) -> bool {
    if p.is_dir() {
        return !p.join("Assets").is_dir(); // a Unity project folder opens the project instead
    }
    let n = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    n.ends_with(".log")
        || n.ends_with(".ips")
        || n.ends_with(".crash")
        || n.ends_with(".zip")
        || n == crashes::BUILD_INFO_FILE
}

impl StudioApp {
    fn bind_crashes(&mut self, studio: Option<&Arc<Studio>>) {
        if !self.crashes.owner.owns(studio) {
            self.crashes = CrashesUi::default();
            self.crashes.owner.bind(studio);
        }
    }

    pub(super) fn refresh_crashes(&mut self) {
        let active = self.backend.studio();
        self.bind_crashes(active.as_ref());
        let Some(s) = active else { return };
        match crashes::groups(&s.db, None) {
            Ok(g) => self.crashes.groups = g,
            Err(e) => self.backend.log(Level::Error, "crashes", format!("{e:#}")),
        }
    }

    /// Parse + ingest on a background thread, then refresh the list.
    pub(super) fn crashes_import(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            self.backend.log(
                Level::Warn,
                "crashes",
                "open or initialize a project first (Setup tab)",
            );
            return;
        };
        self.bind_crashes(Some(&s));
        if paths.is_empty() || self.crashes.import.is_some() {
            return;
        }
        let request = Arc::new(());
        self.crashes.import = Some(request.clone());
        let (db, root) = (s.db.clone(), s.paths.root.clone());
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { crashes::import_paths(&db, &root, &paths) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !app.crashes.owner.owns(app.backend.studio().as_ref())
                    || !app
                        .crashes
                        .import
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                app.crashes.import = None;
                match r {
                    Ok(sum) => {
                        let msg = format!(
                            "{} file(s): {} new report(s) in {} group(s), {} already imported{}{}",
                            sum.files,
                            sum.new_reports,
                            sum.groups.len(),
                            sum.duplicates,
                            if sum.dumps > 0 {
                                format!(", {} crash.dmp (not symbolicated)", sum.dumps)
                            } else {
                                String::new()
                            },
                            if sum.skipped.is_empty() {
                                String::new()
                            } else {
                                format!(", {} skipped", sum.skipped.len())
                            }
                        );
                        app.backend.log(Level::Info, "crashes", msg.clone());
                        for s in sum.skipped.iter().take(8) {
                            app.backend
                                .log(Level::Debug, "crashes", format!("skipped {s}"));
                        }
                        app.crashes.last = Some(msg);
                    }
                    Err(e) => app.backend.log(Level::Error, "crashes", format!("{e:#}")),
                }
                app.refresh_crashes();
                cx.notify();
            });
        })
        .detach();
    }

    fn crashes_pick(&mut self, folders: bool, cx: &mut Context<Self>) {
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: true,
            prompt: Some(if folders {
                "Import crash folders / log folders".into()
            } else {
                "Import logs, crash reports or zips".into()
            }),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    if app.tab == super::Tab::Crashes && scope.current(app) {
                        app.crashes_import(paths, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Drop handler while the Crashes tab is open; `false` when nothing was importable.
    pub(super) fn crashes_drop(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> bool {
        let take: Vec<PathBuf> = paths
            .iter()
            .filter(|p| is_crash_input(p))
            .cloned()
            .collect();
        if take.is_empty() {
            return false;
        }
        self.crashes_import(take, cx);
        true
    }

    fn crashes_scan_machine(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            return;
        };
        let found = crashes::local_log_locations(&s.paths.root);
        if found.is_empty() {
            self.backend.log(Level::Info, "crashes", "no player logs or crash reports for this game on this machine yet (run a build first; Company/Product names come from Player Settings)");
            return;
        }
        self.backend.log(
            Level::Info,
            "crashes",
            format!(
                "scanning {}",
                found
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
        self.crashes_import(found, cx);
    }

    fn crash_create_bug(&mut self, sig: &str) {
        let Some(s) = self
            .backend
            .studio()
            .filter(|s| self.crashes.owner.owns(Some(s)))
        else {
            return;
        };
        match s.enqueue_crash_bug(sig) {
            Ok(Some((id, g))) => {
                self.backend.log(
                    Level::Info,
                    "crashes",
                    format!(
                        "queued backlog bug #{id} for {} (owner: {})",
                        g.title,
                        g.suggested_role.dir()
                    ),
                );
            }
            Ok(None) => {}
            Err(e) => self.backend.log(Level::Error, "crashes", format!("{e:#}")),
        }
        self.refresh_crashes();
        self.refresh_backlog();
    }

    fn crash_set_ignored(&mut self, sig: &str, ignored: bool) {
        if let Some(s) = self
            .backend
            .studio()
            .filter(|s| self.crashes.owner.owns(Some(s)))
        {
            let result = if ignored {
                crashes::ignore_open(&s.db, sig)
            } else {
                crashes::reopen_ignored(&s.db, sig)
            };
            if let Err(e) = result {
                self.backend.log(Level::Error, "crashes", format!("{e:#}"));
            }
        }
        self.refresh_crashes();
    }

    /// Start the last build as host + `clients` clients (all on 127.0.0.1, tiled windows).
    pub(super) fn launch_multiplayer(&mut self, clients: usize, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            return;
        };
        let Some(exe) = self.model.build_output.clone() else {
            self.backend.log(Level::Warn, "multiplayer", format!("no build yet — {} first (the game needs the multiplayer starter kit's NetworkBootstrap)", crate::app::BUILD_LABEL));
            return;
        };
        let root = s.paths.root.clone();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { studio_core::netcode::launch_instances(Path::new(&exe), clients, &root) }).await;
            let _ = this.update(cx, |app, _| match r {
                Ok(plan) => app.backend.log(
                    Level::Info,
                    "multiplayer",
                    format!("started host + {} client(s) on 127.0.0.1:{} — logs in Logs/Multiplayer/ (import them on the Crashes tab)", plan.len() - 1, studio_core::netcode::DEFAULT_PORT),
                ),
                Err(e) => app.backend.log(Level::Error, "multiplayer", format!("{e:#}")),
            });
        })
        .detach();
    }

    pub(in crate::app) fn crashes_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let ui = &self.crashes;
        let panel = div().flex().flex_col().gap_2().text_xs();
        let reload_scope = scope.clone();
        let reload = button("crashes-dock-read", "Read crash groups", ACCENT).on_click(
            cx.listener(move |app, _, window, cx| {
                if reload_scope.current(app, window, cx) {
                    app.refresh_crashes();
                    cx.notify();
                }
            }),
        );
        let panel = panel.child(div().child(reload));
        if !ui.owner.owns(self.backend.studio().as_ref()) || ui.groups.is_empty() {
            return panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("No crash groups available for this project."),
            );
        }
        let groups = ui
            .groups
            .iter()
            .filter(|g| ui.show_ignored || g.status != "ignored");
        let choices = groups.clone().take(8).enumerate().map(|(i, group)| {
            let signature = group.signature.clone();
            let scope = scope.clone();
            button(
                ("crashes-dock-group", i),
                format!("{} · {} reports", group.title, group.count),
                if ui.selected.as_deref() == Some(group.signature.as_str()) {
                    ACCENT
                } else {
                    MUTED
                },
            )
            .max_w_full()
            .on_click(cx.listener(move |app, _, window, cx| {
                if scope.current(app, window, cx)
                    && app.crashes.owner.owns(app.backend.studio().as_ref())
                    && app.crashes.groups.iter().any(|g| g.signature == signature)
                {
                    app.crashes.selected = Some(signature.clone());
                    cx.notify();
                }
            }))
        });
        let panel = panel.child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .children(choices),
        );
        let Some(group) = groups
            .clone()
            .find(|g| ui.selected.as_deref() == Some(g.signature.as_str()))
        else {
            return panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Select a crash to inspect the recorded stack."),
            );
        };
        let stack = group.stack.lines().take(16).collect::<Vec<_>>().join("\n");
        let receipt = format!(
            "{} · {} · {}",
            group.platforms.join(", "),
            group.build_commit.as_deref().unwrap_or("Build unknown"),
            age_label(group.last_ms)
        );
        panel
            .child(div().text_color(rgb(MUTED)).child(receipt))
            .child(
                div()
                    .text_color(rgb(TEXT))
                    .child(format!("{}: {}", group.exception, group.message)),
            )
            .child(div().font_family(MONO).text_color(rgb(TEXT)).child(stack))
            .when(group.kind == CrashKind::Native, |d| {
                d.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Recorded native frames may contain module offsets."),
                )
            })
    }

    pub(super) fn crashes_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let active = self.backend.studio();
        if !self.crashes.owner.owns(active.as_ref()) {
            self.refresh_crashes();
        }
        let ui = &self.crashes;
        let show_ignored = ui.show_ignored;
        let busy = ui.import.is_some();
        let scope = OutputScope::capture(self);
        let last = ui.last.clone();
        let selected = ui.selected.clone();
        let groups: Vec<CrashGroup> = ui
            .groups
            .iter()
            .filter(|g| show_ignored || g.status != "ignored")
            .cloned()
            .collect();
        let open = ui.groups.iter().filter(|g| g.status == "open").count();
        let root = self.backend.studio().map(|s| s.paths.root.clone());

        let mut rows = vec![];
        for (i, g) in groups.into_iter().enumerate() {
            let sig = g.signature.clone();
            let is_sel = selected.as_deref() == Some(sig.as_str());
            let kind_color = if g.kind == CrashKind::Native {
                ERR
            } else {
                WARN
            };
            let build = match (&g.build_commit, &g.build_match) {
                (Some(c), Some(m)) => format!("build {} ({m})", &c[..c.len().min(8)]),
                (None, Some(m)) => format!("build ({m}, no commit)"),
                _ => "no build match".into(),
            };
            let sel_sig = sig.clone();
            let selection_visit = scope.clone();
            let mut row = div()
                .id(SharedString::from(format!("crash-{i}")))
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if is_sel { ACCENT } else { BORDER }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab != super::Tab::Crashes
                        || !selection_visit
                            .as_ref()
                            .is_some_and(|scope| scope.current(this))
                    {
                        return;
                    }
                    this.crashes.selected =
                        if this.crashes.selected.as_deref() == Some(sel_sig.as_str()) {
                            None
                        } else {
                            Some(sel_sig.clone())
                        };
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(chip(
                            if g.kind == CrashKind::Native {
                                "native"
                            } else {
                                "managed"
                            },
                            kind_color,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .child(g.title.clone()),
                        )
                        .child(chip(
                            format!("×{}", g.count),
                            if g.count >= 3 { ERR } else { MUTED },
                        )),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} · last {} · {} · owner {}{}",
                    if g.platforms.is_empty() {
                        "?".to_owned()
                    } else {
                        g.platforms.join(", ")
                    },
                    age_label(g.last_ms),
                    build,
                    g.suggested_role.dir(),
                    if g.hits > g.count {
                        format!(" · {} hits", g.hits)
                    } else {
                        String::new()
                    }
                )));
            let mut actions = div().flex().items_center().gap_1();
            match (g.status.as_str(), g.backlog_id) {
                ("ignored", _) => {
                    let s2 = sig.clone();
                    let visit = scope.clone();
                    actions = actions.child(
                        button(
                            SharedString::from(format!("crash-reopen-{i}")),
                            "Reopen",
                            MUTED,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if visit.as_ref().is_some_and(|scope| scope.current(this))
                                && this.tab == super::Tab::Crashes
                            {
                                this.crash_set_ignored(&s2, false);
                            }
                            cx.notify();
                        })),
                    );
                }
                (_, Some(id)) => actions = actions.child(chip(format!("backlog #{id}"), OK)),
                ("open", None) => {
                    let s1 = sig.clone();
                    let s2 = sig.clone();
                    let queue_visit = scope.clone();
                    let ignore_visit = scope.clone();
                    actions = actions
                        .child(
                            primary(
                                SharedString::from(format!("crash-bug-{i}")),
                                "Create bug",
                                ACCENT,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if queue_visit
                                        .as_ref()
                                        .is_some_and(|scope| scope.current(this))
                                        && this.tab == super::Tab::Crashes
                                    {
                                        this.crash_create_bug(&s1);
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            button(
                                SharedString::from(format!("crash-ign-{i}")),
                                "Ignore",
                                MUTED,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if ignore_visit
                                        .as_ref()
                                        .is_some_and(|scope| scope.current(this))
                                        && this.tab == super::Tab::Crashes
                                    {
                                        this.crash_set_ignored(&s2, true);
                                    }
                                    cx.notify();
                                },
                            )),
                        );
                }
                _ => {}
            }
            row = row.child(actions);
            if is_sel {
                if !g.message.is_empty() {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(format!("{}: {}", g.exception, g.message)),
                    );
                }
                row = row.child(
                    div()
                        .p_1()
                        .rounded_sm()
                        .bg(rgb(PANEL2))
                        .font_family(MONO)
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .child(g.stack.clone()),
                );
                if g.kind == CrashKind::Native {
                    row = row.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(crashes::SYMBOLICATION_NOTE),
                    );
                }
                row = row.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "signature {} · from {}",
                    g.signature,
                    g.sources.join(", ")
                )));
            }
            rows.push(row);
        }

        let mp_logs = root
            .as_ref()
            .map(|r| studio_core::netcode::instance_log_dir(r));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Crash reports")
                .child(section(format!("CRASHES & LOGS ({open} open)")))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Import Player.log / Editor.log, Windows crash folders (error.log + crash.dmp), macOS .ips / .crash reports or a tester's .zip — or drop them on this tab. Reports are deduplicated by exception + top project frames and linked to the build (studio-build.json). Files stay on this machine.",
            ))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("crash-files", "Import files…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.crashes_pick(false, cx))))
                    .child(button("crash-folder", "Import folder…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.crashes_pick(true, cx))))
                    .child(button("crash-scan", "Scan this machine", ACCENT).on_click(cx.listener(|this, _, _, cx| this.crashes_scan_machine(cx))))
                    .child(button("crash-ignored", if show_ignored { "● Show ignored" } else { "○ Show ignored" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.crashes.show_ignored = !this.crashes.show_ignored;
                        cx.notify();
                    })))
                    .when(busy, |d| d.child(chip("importing…", WARN))),
            )
                .when_some(last, |d, l| d.child(div().text_xs().text_color(rgb(MUTED)).child(l)))
                .when(rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No crashes imported yet.")))
                .children(rows))
            .child(sections.panel("Local multiplayer")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Starts the last build as a host plus N clients (multiplayer starter kit: -mpHost / -mpClient), tiled windows, all connecting to 127.0.0.1 — the host listens on 127.0.0.1 unless you turned on NetworkBootstrap › Allow remote connections. Logs go to Logs/Multiplayer/.",
            ))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("mp-1", "Host + 1 client", OK).on_click(cx.listener(|this, _, _, cx| this.launch_multiplayer(1, cx))))
                    .child(button("mp-2", "Host + 2 clients", OK).on_click(cx.listener(|this, _, _, cx| this.launch_multiplayer(2, cx))))
                    .child(button("mp-3", "Host + 3 clients", OK).on_click(cx.listener(|this, _, _, cx| this.launch_multiplayer(3, cx))))
                    .when_some(mp_logs, |d, dir| {
                        d.child(button("mp-logs", "Import multiplayer logs", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            if dir.is_dir() {
                                this.crashes_import(vec![dir.clone()], cx);
                            } else {
                                this.backend.log(Level::Info, "crashes", "no multiplayer test logs yet — launch a test first");
                            }
                        })))
                    }),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_filter() {
        let tmp = std::env::temp_dir().join(format!("gds-crash-drop-{}", std::process::id()));
        let project = tmp.join("Game");
        std::fs::create_dir_all(project.join("Assets")).unwrap();
        assert!(
            !is_crash_input(&project),
            "a Unity project folder opens the project"
        );
        assert!(is_crash_input(&tmp));
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            is_crash_input(Path::new("C:/x/Player.log"))
                && is_crash_input(Path::new("a/b.IPS"))
                && is_crash_input(Path::new("t.zip"))
        );
        assert!(!is_crash_input(Path::new("ref.png")));
    }
}
