//! Ship → Steamworks: edit achievements and stats (Design/steam/achievements.toml), install the
//! `steam` starter kit, regenerate `SteamIds.g.cs`, export the partner site's bulk-import files,
//! write the development `steam_appid.txt`, ask the 2D/UI agent for missing icons, and see what
//! the local test backend recorded (Play Mode without Steam).
//!
//! Nothing is uploaded to Steam from here: the export is a folder you upload yourself on the
//! Steamworks site (Steamworks has no public API for defining achievements).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Div, Entity, SharedString};
use std::path::PathBuf;
use studio_core::capabilities::ProjectCapabilities;
use studio_core::events::Level;
use studio_core::steam::{self, AchievementDef, FakeState, Issue, StatDef, StatKind, SteamDefinitions};

pub struct SteamUi {
    pub loaded_for: Option<PathBuf>,
    pub defs: SteamDefinitions,
    pub issues: Vec<Issue>,
    pub load_error: Option<String>,
    pub app_id: Entity<TextInput>,
    pub a_id: Entity<TextInput>,
    pub a_name: Entity<TextInput>,
    pub a_desc: Entity<TextInput>,
    pub a_stat: Entity<TextInput>,
    pub a_threshold: Entity<TextInput>,
    pub a_hidden: bool,
    pub s_id: Entity<TextInput>,
    pub s_display: Entity<TextInput>,
    pub s_min: Entity<TextInput>,
    pub s_max: Entity<TextInput>,
    pub s_float: bool,
    pub s_incr: bool,
    pub fake: Option<(PathBuf, FakeState)>,
    pub confirm_reset: bool,
    pub open: bool,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, false))
}

impl SteamUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            loaded_for: None,
            defs: SteamDefinitions::default(),
            issues: vec![],
            load_error: None,
            app_id: input(cx, "Steam App ID (480 = Spacewar test app)"),
            a_id: input(cx, "API name (ACH_WIN_ONE_GAME)"),
            a_name: input(cx, "Display name"),
            a_desc: input(cx, "Description"),
            a_stat: input(cx, "Progress stat (optional)"),
            a_threshold: input(cx, "Threshold"),
            a_hidden: false,
            s_id: input(cx, "Stat API name (wins)"),
            s_display: input(cx, "Display name"),
            s_min: input(cx, "Min"),
            s_max: input(cx, "Max"),
            s_float: false,
            s_incr: true,
            fake: None,
            confirm_reset: false,
            open: false,
        }
    }
}

fn get(cx: &Context<StudioApp>, e: &Entity<TextInput>) -> String {
    e.read(cx).text.trim().to_owned()
}

fn set(cx: &mut Context<StudioApp>, e: &Entity<TextInput>, v: String) {
    e.update(cx, |t, _| t.text = v);
}

fn opt_num(s: &str, what: &str) -> anyhow::Result<Option<f64>> {
    if s.is_empty() {
        return Ok(None);
    }
    s.parse::<f64>().map(Some).map_err(|_| anyhow::anyhow!("{what} must be a number"))
}

impl StudioApp {
    fn steam_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn steam_reload(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.steam_root() else { return };
        self.steam.loaded_for = Some(root.clone());
        match SteamDefinitions::load(&root) {
            Ok(d) => {
                self.steam.load_error = None;
                let id = if d.app_id == 0 { String::new() } else { d.app_id.to_string() };
                self.steam.issues = steam::validate(&d, Some(&root));
                self.steam.defs = d;
                set(cx, &self.steam.app_id, id);
            }
            Err(e) => self.steam.load_error = Some(format!("{e:#}")),
        }
        self.steam.fake = steam::project_fake_state(&root);
    }

    /// Save the definitions (refused on validation errors) and regenerate the C# ids if the kit is in.
    fn steam_commit(&mut self, d: SteamDefinitions, cx: &mut Context<Self>) {
        let Some(root) = self.steam_root() else { return };
        match d.save(&root) {
            Ok(()) => {
                if root.join(steam::KIT_ASMDEF).is_file() {
                    if let Err(e) = steam::write_generated(&root, &d) {
                        self.backend.log(Level::Error, "steam", format!("{e:#}"));
                    }
                }
                self.backend.log(Level::Info, "steam", format!("saved {}", steam::DEFINITIONS));
            }
            Err(e) => self.backend.log(Level::Error, "steam", format!("{e:#}")),
        }
        self.steam_reload(cx);
    }

    fn steam_form_achievement(&self, cx: &Context<Self>) -> anyhow::Result<AchievementDef> {
        let id = get(cx, &self.steam.a_id);
        let mut a = self.steam.defs.achievement(&id).cloned().unwrap_or_default();
        a.id = id;
        a.name = get(cx, &self.steam.a_name);
        a.description = get(cx, &self.steam.a_desc);
        a.stat = get(cx, &self.steam.a_stat);
        a.threshold = opt_num(&get(cx, &self.steam.a_threshold), "threshold")?;
        a.hidden = self.steam.a_hidden;
        Ok(a)
    }

    fn steam_form_stat(&self, cx: &Context<Self>) -> anyhow::Result<StatDef> {
        let id = get(cx, &self.steam.s_id);
        let mut s = self.steam.defs.stat(&id).cloned().unwrap_or_default();
        s.id = id;
        s.display = get(cx, &self.steam.s_display);
        s.min = opt_num(&get(cx, &self.steam.s_min), "min")?;
        s.max = opt_num(&get(cx, &self.steam.s_max), "max")?;
        s.kind = if self.steam.s_float { StatKind::Float } else { StatKind::Int };
        s.increment_only = self.steam.s_incr;
        Ok(s)
    }

    fn steam_edit_achievement(&mut self, a: &AchievementDef, cx: &mut Context<Self>) {
        set(cx, &self.steam.a_id, a.id.clone());
        set(cx, &self.steam.a_name, a.name.clone());
        set(cx, &self.steam.a_desc, a.description.clone());
        set(cx, &self.steam.a_stat, a.stat.clone());
        set(cx, &self.steam.a_threshold, a.threshold.map(|t| t.to_string()).unwrap_or_default());
        self.steam.a_hidden = a.hidden;
    }

    fn steam_edit_stat(&mut self, s: &StatDef, cx: &mut Context<Self>) {
        set(cx, &self.steam.s_id, s.id.clone());
        set(cx, &self.steam.s_display, s.display.clone());
        set(cx, &self.steam.s_min, s.min.map(|v| v.to_string()).unwrap_or_default());
        set(cx, &self.steam.s_max, s.max.map(|v| v.to_string()).unwrap_or_default());
        self.steam.s_float = s.kind == StatKind::Float;
        self.steam.s_incr = s.increment_only;
    }

    fn steam_install_kit(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.steam_root() else { return };
        match studio_core::unity_requests::install_starter_kit(&root, "steam") {
            Ok(r) => {
                self.backend.log(Level::Info, "steam", format!("Steam scripts: {} written, {} unchanged, {} kept (edited)", r.written.len(), r.unchanged.len(), r.skipped_modified.len()));
                if let Err(e) = steam::write_generated(&root, &self.steam.defs) {
                    self.backend.log(Level::Warn, "steam", format!("{e:#}"));
                }
            }
            Err(e) => self.backend.log(Level::Error, "steam", format!("{e:#}")),
        }
        self.steam_reload(cx);
    }

    fn steam_icons_task(&mut self) {
        let (Some(s), Some(root)) = (self.backend.studio(), self.steam_root()) else { return };
        let Some(prompt) = steam::icon_task_prompt(&root, &self.steam.defs) else {
            self.backend.log(Level::Info, "steam", "every achievement already has an icon");
            return;
        };
        let count = self.steam.defs.achievements.iter().filter(|a| steam::effective_icons(Some(&root), a).0.is_empty()).count();
        let bp = steam::icon_blueprint(&prompt, count);
        self.backend.spawn("steam", async move { s.start_quick_task(bp, &prompt, Some("steam:icons".into())).map(|_| ()) });
    }

    fn steam_row(&self, i: usize, a: &AchievementDef, root: &std::path::Path, cx: &mut Context<Self>) -> Div {
        let (icon, _) = steam::effective_icons(Some(root), a);
        let edit = a.clone();
        let id = a.id.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().w_40().truncate().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(a.id.clone()))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(format!(
                "{}{} — {}{}",
                a.name,
                if a.hidden { " (spoiler)" } else { "" },
                a.description,
                match (a.stat.is_empty(), a.threshold) {
                    (false, Some(t)) => format!(" · unlocks at {} = {t}", a.stat),
                    _ => String::new(),
                }
            )))
            .child(chip(if icon.is_empty() { "no icon" } else { "icon ✓" }, if icon.is_empty() { WARN } else { OK }))
            .child(button(SharedString::from(format!("st-ae-{i}")), "Edit", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                this.steam_edit_achievement(&edit, cx);
                cx.notify();
            })))
            .child(button(SharedString::from(format!("st-ar-{i}")), "Remove", ERR).on_click(cx.listener(move |this, _, _, cx| {
                let mut d = this.steam.defs.clone();
                d.remove_achievement(&id);
                this.steam_commit(d, cx);
                cx.notify();
            })))
    }

    pub(super) fn steam_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let root = self.steam_root();
        if root.is_some() && self.steam.loaded_for != root {
            self.steam_reload(cx);
        }
        let Some(root) = root else { return div() };
        let cap_on = ProjectCapabilities::load(&root).map(|c| c.is_enabled("steam")).unwrap_or(false);
        let kit = root.join(steam::KIT_ASMDEF).is_file();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(section("STEAMWORKS (achievements, stats, cloud saves, Workshop)"))
            .child(chip(if cap_on { "capability on" } else { "capability off" }, if cap_on { OK } else { MUTED }))
            .child(chip(if kit { "scripts installed" } else { "scripts not installed" }, if kit { OK } else { MUTED }))
            .child(div().flex_1())
            .child(button("st-toggle", if self.steam.open { "Hide" } else { "Show" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.steam.open = !this.steam.open;
                cx.notify();
            })));
        if !self.steam.open {
            return div().flex().flex_col().gap_1().child(header);
        }
        let errors: Vec<String> = self.steam.issues.iter().filter(|i| i.error).map(|i| i.message.clone()).collect();
        let warnings: Vec<String> = self.steam.issues.iter().filter(|i| !i.error).map(|i| i.message.clone()).collect();
        let defs = self.steam.defs.clone();
        let rows: Vec<Div> = defs.achievements.iter().enumerate().map(|(i, a)| self.steam_row(i, a, &root, cx)).collect();
        let stat_rows: Vec<Div> = defs
            .stats
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let edit = s.clone();
                let id = s.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w_40().truncate().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(s.id.clone()))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} {}{}{}",
                        s.kind.label(),
                        s.display,
                        if s.increment_only { " · increment only" } else { "" },
                        match (s.min, s.max) {
                            (None, None) => String::new(),
                            (a, b) => format!(" · {}..{}", a.map(|v| v.to_string()).unwrap_or_default(), b.map(|v| v.to_string()).unwrap_or_default()),
                        }
                    )))
                    .child(button(SharedString::from(format!("st-se-{i}")), "Edit", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        this.steam_edit_stat(&edit, cx);
                        cx.notify();
                    })))
                    .child(button(SharedString::from(format!("st-sr-{i}")), "Remove", ERR).on_click(cx.listener(move |this, _, _, cx| {
                        let mut d = this.steam.defs.clone();
                        match d.remove_stat(&id) {
                            Ok(_) => this.steam_commit(d, cx),
                            Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                        }
                        cx.notify();
                    })))
            })
            .collect();
        let fake = self.steam.fake.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(header)
            .when(!cap_on, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Turn on the Steam capability in Settings → Capabilities & Skills to add Steamworks.NET (pinned 2025.165.0) and the agents' Steam skill. The scripts work without it (test backend).")))
            .when_some(self.steam.load_error.clone(), |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(e)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(div().w_48().child(self.steam.app_id.clone()))
                    .child(button("st-app", "Save App ID", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        let v = get(cx, &this.steam.app_id);
                        match v.parse::<u32>() {
                            Ok(id) if id > 0 => {
                                let mut d = this.steam.defs.clone();
                                d.app_id = id;
                                this.steam_commit(d, cx);
                            }
                            _ => this.backend.log(Level::Error, "steam", "App ID must be a positive number (480 = Spacewar for testing)"),
                        }
                        cx.notify();
                    })))
                    .child(button("st-appid", "Write steam_appid.txt (dev)", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(root) = this.steam_root() {
                            let id = if this.steam.defs.app_id == 0 { steam::SPACEWAR } else { this.steam.defs.app_id };
                            match steam::write_dev_app_id(&root, id) {
                                Ok(p) => this.backend.log(Level::Info, "steam", format!("wrote {} (git-ignored; lets the Editor start Steam with app {id} — never ship it)", p.display())),
                                Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                            }
                        }
                        cx.notify();
                    })))
                    .child(button("st-kit", if kit { "Reinstall Steam scripts" } else { "Install Steam scripts" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.steam_install_kit(cx);
                        cx.notify();
                    })))
                    .child(button("st-gen", "Generate C# ids", if kit { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(root) = this.steam_root() {
                            match steam::write_generated(&root, &this.steam.defs) {
                                Ok(p) => this.backend.log(Level::Info, "steam", format!("generated {}", p.display())),
                                Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                            }
                        }
                        cx.notify();
                    })))
                    .child(primary("st-export", "Export for Steamworks", OK).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(root) = this.steam_root() {
                            match steam::export_partner_files(&root, &this.steam.defs) {
                                Ok(r) => {
                                    this.backend.log(Level::Info, "steam", format!("wrote {} file(s) to {}{}", r.files.len(), r.dir.display(), if r.missing_icons.is_empty() { String::new() } else { format!(" — no icon yet: {}", r.missing_icons.join(", ")) }));
                                    cx.reveal_path(&r.dir);
                                }
                                Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                            }
                        }
                        cx.notify();
                    })))
                    .child(button("st-icons", "Ask 2D/UI agent for missing icons", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.steam_icons_task();
                        cx.notify();
                    })))
                    .child(button("st-reload", "Reload", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.steam_reload(cx);
                        cx.notify();
                    }))),
            )
            .children(errors.into_iter().map(|e| div().text_xs().text_color(rgb(ERR)).child(format!("✕ {e}"))))
            .children(warnings.into_iter().map(|w| div().text_xs().text_color(rgb(WARN)).child(format!("▲ {w}"))))
            .child(section(format!("ACHIEVEMENTS ({})", defs.achievements.len())))
            .when(defs.achievements.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("None yet — add one below, or ask the Unity Systems agent (steam_achievements tool).")))
            .children(rows)
            .child(div().flex().gap_1().child(div().w_48().child(self.steam.a_id.clone())).child(div().w_48().child(self.steam.a_name.clone())).child(div().flex_1().child(self.steam.a_desc.clone())))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().w_48().child(self.steam.a_stat.clone()))
                    .child(div().w_32().child(self.steam.a_threshold.clone()))
                    .child(button("st-hidden", if self.steam.a_hidden { "● Spoiler" } else { "○ Spoiler" }, if self.steam.a_hidden { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.steam.a_hidden = !this.steam.a_hidden;
                        cx.notify();
                    })))
                    .child(primary("st-add", "Add / update achievement", OK).on_click(cx.listener(|this, _, _, cx| {
                        match this.steam_form_achievement(cx) {
                            Ok(a) => {
                                let mut d = this.steam.defs.clone();
                                d.upsert_achievement(a);
                                this.steam_commit(d, cx);
                            }
                            Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                        }
                        cx.notify();
                    }))),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Icons: put 256×256 PNGs at {}/<API_NAME>.png (and <API_NAME>_locked.png if you don't want Steam's grayscale version).", steam::ICON_DIR)))
            .child(section(format!("STATS ({})", defs.stats.len())))
            .children(stat_rows)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().w_48().child(self.steam.s_id.clone()))
                    .child(div().flex_1().child(self.steam.s_display.clone()))
                    .child(div().w_24().child(self.steam.s_min.clone()))
                    .child(div().w_24().child(self.steam.s_max.clone()))
                    .child(button("st-float", if self.steam.s_float { "FLOAT" } else { "INT" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.steam.s_float = !this.steam.s_float;
                        cx.notify();
                    })))
                    .child(button("st-incr", if self.steam.s_incr { "● Increment only" } else { "○ Increment only" }, if self.steam.s_incr { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.steam.s_incr = !this.steam.s_incr;
                        cx.notify();
                    })))
                    .child(primary("st-sadd", "Add / update stat", OK).on_click(cx.listener(|this, _, _, cx| {
                        match this.steam_form_stat(cx) {
                            Ok(s) => {
                                let mut d = this.steam.defs.clone();
                                d.upsert_stat(s);
                                this.steam_commit(d, cx);
                            }
                            Err(e) => this.backend.log(Level::Error, "steam", format!("{e:#}")),
                        }
                        cx.notify();
                    }))),
            )
            .child(section("TEST MODE (game run without Steam)"))
            .child(match fake {
                None => div().text_xs().text_color(rgb(MUTED)).child("No test-backend data yet — press Play in the Editor; SteamManager falls back to the test backend when Steam isn't running."),
                Some((dir, f)) => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{}", dir.join(steam::FAKE_STATE_FILE).display())))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "Unlocked: {}",
                        if f.achievements.is_empty() { "none".to_owned() } else { f.achievements.iter().map(|a| a.id.clone()).collect::<Vec<_>>().join(", ") }
                    )))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                        "Stats: {}",
                        if f.stats.is_empty() { "none".to_owned() } else { f.stats.iter().map(|s| format!("{} = {}", s.id, s.value())).collect::<Vec<_>>().join(", ") }
                    )))
                    .when(!f.rich_presence.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("Rich presence: {}", f.rich_presence.iter().map(|k| format!("{} = {}", k.key, k.value)).collect::<Vec<_>>().join(", ")))))
                    .child(if self.steam.confirm_reset {
                        div().flex().gap_1().child(button("st-reset-ok", "Delete test data", ERR).on_click(cx.listener(move |this, _, _, cx| {
                            let _ = std::fs::remove_file(dir.join(steam::FAKE_STATE_FILE));
                            this.steam.confirm_reset = false;
                            this.steam_reload(cx);
                            cx.notify();
                        }))).child(button("st-reset-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.steam.confirm_reset = false;
                            cx.notify();
                        })))
                    } else {
                        div().child(button("st-reset", "Reset test data…", WARN).on_click(cx.listener(|this, _, _, cx| {
                            this.steam.confirm_reset = true;
                            cx.notify();
                        })))
                    }),
            })
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Export writes Design/steam/export/<appid>/: the two CSVs for Achievements → Bulk Import/Export, renamed icons, and STATS_CHECKLIST.md (stats must be created by hand first). Nothing is uploaded from the studio.",
            ))
    }
}
