//! Devices tab: test the game on real hardware.
//!
//! Android over **USB** with adb: device list, Build & Run (Android dev build → `adb install -r`
//! → launch), logcat filtered to the app with crash detection (crashes are saved under
//! `Logs/DeviceCrashes/` in Player.log format), screenshots and performance sampling (frame
//! times + memory, recorded in the Performance tab). adb's server stays on localhost; the studio
//! never enables network/wireless adb, and network-connected devices are ignored unless
//! `[devices] allow_network_devices = true`.
//!
//! iOS (macOS only): devicectl device list, "Build in Xcode & Run" (explicit, confirmed:
//! `xcodebuild -allowProvisioningUpdates`), install + launch with the console streamed here.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, dot, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use studio_core::build_targets::BuildTarget;
use studio_core::devices::{self, Adb, AdbDevice, CrashDetector, DeviceCrash, DeviceSettings, IosDevice, LogRing, PerfSample, PlayerInfo};
use studio_core::events::Level;
use tokio::io::AsyncBufReadExt;

/// Frame budget used for "janky" and the Performance-tab pass flag (60 fps).
const BUDGET_MS: f64 = 16.6;
const LOG_CAP: usize = 3000;
const SHOWN_LINES: usize = 400;

#[derive(Default)]
pub struct DevState {
    pub adb: Option<PathBuf>,
    pub devices: Vec<AdbDevice>,
    pub selected: Option<String>,
    pub busy: Option<String>,
    pub error: Option<String>,
    pub log: LogRing,
    pub crashes: Vec<(DeviceCrash, Option<PathBuf>)>,
    pub pid: Option<u32>,
    pub logcat: Option<tokio::task::AbortHandle>,
    pub sampler: Option<tokio::task::AbortHandle>,
    pub samples: Vec<PerfSample>,
    pub last_shot: Option<PathBuf>,
    // iOS
    pub ios: Vec<IosDevice>,
    pub ios_selected: Option<String>,
    pub ios_console: VecDeque<String>,
    pub ios_task: Option<tokio::task::AbortHandle>,
}

impl Drop for DevState {
    fn drop(&mut self) {
        for h in [self.logcat.take(), self.sampler.take(), self.ios_task.take()].into_iter().flatten() {
            h.abort();
        }
    }
}

pub struct DevicesUi {
    pub state: Arc<Mutex<DevState>>,
    pub package: Entity<TextInput>,
    pub ios_bundle: Entity<TextInput>,
    pub loaded_for: Option<PathBuf>,
    pub settings: DeviceSettings,
    pub min_level: char,
    pub ticking: bool,
    pub confirm_xcode: bool,
}

impl DevicesUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            state: Arc::new(Mutex::new({
                let mut s = DevState::default();
                s.log = LogRing::new(LOG_CAP);
                s
            })),
            package: cx.new(|cx| TextInput::new(cx, "Android package (empty = PlayerSettings applicationIdentifier)", false)),
            ios_bundle: cx.new(|cx| TextInput::new(cx, "iOS bundle id (empty = PlayerSettings)", false)),
            loaded_for: None,
            settings: DeviceSettings::default(),
            min_level: 'I',
            ticking: false,
            confirm_xcode: false,
        }
    }
}

fn level_color(l: char) -> u32 {
    match l {
        'E' | 'F' => ERR,
        'W' => WARN,
        'I' => TEXT,
        _ => MUTED,
    }
}

fn mb(kb: Option<u64>) -> String {
    kb.map(|k| format!("{:.0} MB", k as f64 / 1024.0)).unwrap_or_else(|| "–".into())
}

fn ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1}")).unwrap_or_else(|| "–".into())
}

impl StudioApp {
    fn dev_editor(&self) -> Option<PathBuf> {
        self.backend.config().unity.editor_path.clone().or_else(|| self.toolchain.as_ref().and_then(|s| s.path_of("unity-editor").map(PathBuf::from)))
    }

    fn dev_load(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.devices.loaded_for.as_deref() == Some(s.paths.root.as_path()) {
            return;
        }
        self.devices.loaded_for = Some(s.paths.root.clone());
        self.devices.settings = DeviceSettings::load(&s.paths.root);
        let st = self.devices.settings.clone();
        self.devices.package.update(cx, |t, _| t.text = st.android_package.clone());
        self.devices.ios_bundle.update(cx, |t, _| t.text = st.ios_bundle_id.clone());
        self.devices.state.lock().unwrap().adb = devices::find_adb(self.dev_editor().as_deref());
        self.dev_refresh();
    }

    fn dev_package(&self, cx: &Context<Self>) -> String {
        let root = self.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default();
        let mut st = self.devices.settings.clone();
        st.android_package = self.devices.package.read(cx).text.trim().to_owned();
        PlayerInfo::read(&root).android_package(&st)
    }

    fn dev_bundle_id(&self, cx: &Context<Self>) -> String {
        let root = self.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default();
        let mut st = self.devices.settings.clone();
        st.ios_bundle_id = self.devices.ios_bundle.read(cx).text.trim().to_owned();
        PlayerInfo::read(&root).ios_bundle_id(&st)
    }

    fn dev_save_settings(&mut self, cx: &Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let mut st = self.devices.settings.clone();
        st.android_package = self.devices.package.read(cx).text.trim().to_owned();
        st.ios_bundle_id = self.devices.ios_bundle.read(cx).text.trim().to_owned();
        if !st.android_package.is_empty() && !devices::valid_android_package(&st.android_package) {
            self.backend.log(Level::Error, "devices", format!("`{}` is not a valid Android package name (e.g. com.company.game)", st.android_package));
            return;
        }
        match st.save(&s.paths.root) {
            Ok(()) => {
                self.devices.settings = st;
                self.backend.log(Level::Info, "devices", "saved [devices] in .gamedev-agent/project.toml");
            }
            Err(e) => self.backend.log(Level::Error, "devices", format!("{e:#}")),
        }
    }

    /// `(adb, serial, model)` of the selected, usable device.
    fn dev_target(&self) -> Option<(Adb, String, String)> {
        let st = self.devices.state.lock().unwrap();
        let adb = st.adb.clone()?;
        let serial = st.selected.clone()?;
        let d = st.devices.iter().find(|d| d.serial == serial)?;
        if !d.usable(self.devices.settings.allow_network_devices) {
            return None;
        }
        Some((Adb::new(adb), serial, d.model.clone()))
    }

    /// Run an action in the background with a busy label; errors land in the panel + log.
    fn dev_job<F>(&self, label: &str, fut: F)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let st = self.devices.state.clone();
        {
            let mut g = st.lock().unwrap();
            g.busy = Some(label.to_owned());
            g.error = None;
        }
        let tx = self.backend.tx.clone();
        let what = label.to_owned();
        self.backend.rt.spawn(async move {
            let r = fut.await;
            let mut g = st.lock().unwrap();
            g.busy = None;
            if let Err(e) = r {
                let msg = format!("{e:#}");
                g.error = Some(msg.clone());
                let _ = tx.try_send(studio_core::events::StudioEvent::log(Level::Error, "devices", format!("{what}: {msg}")));
            }
        });
    }

    fn dev_refresh(&self) {
        let st = self.devices.state.clone();
        let Some(adb) = st.lock().unwrap().adb.clone() else { return };
        let allow_net = self.devices.settings.allow_network_devices;
        self.dev_job("Listing devices", async move {
            let list = Adb::new(adb).devices().await?;
            let mut g = st.lock().unwrap();
            let keep = g.selected.clone().filter(|s| list.iter().any(|d| &d.serial == s && d.usable(allow_net)));
            g.selected = keep.or_else(|| list.iter().find(|d| d.usable(allow_net)).map(|d| d.serial.clone()));
            g.devices = list;
            Ok(())
        });
    }

    fn dev_build_and_run(&mut self, cx: &Context<Self>) {
        let (Some(s), Some((adb, serial, _))) = (self.backend.studio(), self.dev_target()) else {
            self.backend.log(Level::Warn, "devices", "select a connected, authorized USB device first");
            return;
        };
        let pkg = self.dev_package(cx);
        let signing = self.ship_signing();
        self.dev_job("Build & Run", async move {
            let apk = s.build_for_target(None, BuildTarget::Android, true, Some(signing)).await?;
            adb.install(&serial, &apk).await?;
            adb.launch(&serial, &pkg).await
        });
    }

    fn dev_install_last(&mut self, cx: &Context<Self>) {
        let (Some(s), Some((adb, serial, _))) = (self.backend.studio(), self.dev_target()) else {
            self.backend.log(Level::Warn, "devices", "select a connected, authorized USB device first");
            return;
        };
        let pkg = self.dev_package(cx);
        let last = s.db.meta_get("build-out:android").ok().flatten().map(PathBuf::from);
        self.dev_job("Install & launch", async move {
            let apk = last.ok_or_else(|| anyhow::anyhow!("no Android build yet — use Build & Run"))?;
            adb.install(&serial, &apk).await?;
            adb.launch(&serial, &pkg).await
        });
    }

    fn dev_launch(&mut self, cx: &Context<Self>, stop: bool) {
        let Some((adb, serial, _)) = self.dev_target() else { return };
        let pkg = self.dev_package(cx);
        self.dev_job(if stop { "Stopping app" } else { "Launching" }, async move {
            if stop { adb.force_stop(&serial, &pkg).await } else { adb.launch(&serial, &pkg).await }
        });
    }

    fn dev_screenshot(&mut self) {
        let (Some(s), Some((adb, serial, _))) = (self.backend.studio(), self.dev_target()) else { return };
        let st = self.devices.state.clone();
        let dir = devices::screenshot_dir(&s.paths.root);
        self.dev_job("Screenshot", async move {
            let png = adb.screencap(&serial).await?;
            std::fs::create_dir_all(&dir)?;
            let safe: String = serial.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let p = dir.join(format!("{safe}-{}.png", studio_core::db::now_ms()));
            std::fs::write(&p, png)?;
            st.lock().unwrap().last_shot = Some(p);
            Ok(())
        });
    }

    fn dev_toggle_logcat(&mut self, cx: &Context<Self>) {
        let st = self.devices.state.clone();
        if let Some(h) = st.lock().unwrap().logcat.take() {
            h.abort();
            self.backend.log(Level::Info, "devices", "logcat stopped");
            return;
        }
        let (Some(s), Some((adb, serial, model))) = (self.backend.studio(), self.dev_target()) else {
            self.backend.log(Level::Warn, "devices", "select a connected, authorized USB device first");
            return;
        };
        let pkg = self.dev_package(cx);
        let root = s.paths.root.clone();
        let tx = self.backend.tx.clone();
        let st2 = st.clone();
        let h = self.backend.rt.spawn(async move {
            let mut child = match adb.logcat(&serial) {
                Ok(c) => c,
                Err(e) => {
                    st2.lock().unwrap().error = Some(format!("{e:#}"));
                    return;
                }
            };
            let Some(out) = child.stdout.take() else { return };
            let mut lines = tokio::io::BufReader::new(out).lines();
            let mut det = CrashDetector::new(&pkg);
            let mut pid_at = Instant::now() - Duration::from_secs(60);
            let device = if model.is_empty() { serial.clone() } else { model.replace('_', " ") };
            let on_crash = |c: DeviceCrash, det: &CrashDetector| {
                if !det.concerns(&c) {
                    return;
                }
                let saved = devices::save_crash(&root, &serial, &device, &pkg, &c).ok();
                let _ = tx.try_send(studio_core::events::StudioEvent::log(
                    Level::Error,
                    "devices",
                    format!("{} on {device}: {}{}", c.kind.label(), c.headline, saved.as_ref().map(|p| format!(" — saved {}", p.display())).unwrap_or_default()),
                ));
                st2.lock().unwrap().crashes.push((c, saved));
            };
            loop {
                if pid_at.elapsed() > Duration::from_secs(3) {
                    det.pid = adb.pidof(&serial, &pkg).await;
                    st2.lock().unwrap().pid = det.pid;
                    pid_at = Instant::now();
                }
                match tokio::time::timeout(Duration::from_secs(1), lines.next_line()).await {
                    Ok(Ok(Some(raw))) => {
                        let Some(l) = devices::parse_logcat_line(&raw) else { continue };
                        if let Some(c) = det.push(&l) {
                            on_crash(c, &det);
                        }
                        if devices::relevant(&l, det.pid, &pkg) {
                            st2.lock().unwrap().log.push(l);
                        }
                    }
                    Ok(Ok(None)) | Ok(Err(_)) => break,
                    Err(_) => {
                        if let Some(c) = det.flush() {
                            on_crash(c, &det);
                        }
                    }
                }
            }
            if let Some(c) = det.flush() {
                on_crash(c, &det);
            }
            st2.lock().unwrap().logcat = None;
        });
        st.lock().unwrap().logcat = Some(h.abort_handle());
        self.backend.log(Level::Info, "devices", "logcat started (app pid + crash reporters; crashes are saved under Logs/DeviceCrashes/)");
    }

    fn dev_toggle_sampler(&mut self, cx: &Context<Self>) {
        let st = self.devices.state.clone();
        if let Some(h) = st.lock().unwrap().sampler.take() {
            h.abort();
            return;
        }
        let (Some(s), Some((adb, serial, model))) = (self.backend.studio(), self.dev_target()) else {
            self.backend.log(Level::Warn, "devices", "select a connected, authorized USB device first");
            return;
        };
        let pkg = self.dev_package(cx);
        let every = Duration::from_secs(self.devices.settings.perf_interval_sec);
        if let Ok(h) = devices::device_history(&s.db, &serial, &pkg, 60) {
            st.lock().unwrap().samples = h;
        }
        let st2 = st.clone();
        let tx = self.backend.tx.clone();
        let h = self.backend.rt.spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                match adb.sample(&serial, &pkg, BUDGET_MS).await {
                    Ok(mut smp) => {
                        smp.model = model.clone();
                        if let Ok(Some(r)) = devices::record_sample(&s.db, None, &smp, BUDGET_MS) {
                            let _ = tx.try_send(studio_core::events::StudioEvent::log(Level::Warn, "perf", format!("{}: p95 {:.1} ms is {:.0}% above its recent median", smp.scene_key(), r.current, r.percent)));
                        }
                        let mut g = st2.lock().unwrap();
                        g.samples.push(smp);
                        let n = g.samples.len();
                        if n > 120 {
                            g.samples.drain(..n - 120);
                        }
                    }
                    Err(e) => st2.lock().unwrap().error = Some(format!("perf sample: {e:#}")),
                }
            }
        });
        st.lock().unwrap().sampler = Some(h.abort_handle());
    }

    // ------------------------------------------------------------------ iOS (macOS)

    fn ios_refresh(&self) {
        let st = self.devices.state.clone();
        self.dev_job("Listing iOS devices", async move {
            let tmp = std::env::temp_dir().join(format!("gds-devicectl-{}.json", std::process::id()));
            let out = studio_proc::tokio_command("xcrun").args(devices::devicectl_list_args(&tmp)).output().await?;
            if !out.status.success() {
                anyhow::bail!("xcrun devicectl failed: {} (needs Xcode 15+)", String::from_utf8_lossy(&out.stderr).trim());
            }
            let json = std::fs::read_to_string(&tmp)?;
            let _ = std::fs::remove_file(&tmp);
            let list = devices::parse_devicectl_devices(&json)?;
            let mut g = st.lock().unwrap();
            g.ios_selected = g.ios_selected.clone().filter(|s| list.iter().any(|d| &d.id == s)).or_else(|| list.iter().find(|d| d.connected()).map(|d| d.id.clone()));
            g.ios = list;
            Ok(())
        });
    }

    fn ios_selected(&self) -> Option<IosDevice> {
        let st = self.devices.state.lock().unwrap();
        let id = st.ios_selected.clone()?;
        st.ios.iter().find(|d| d.id == id).cloned()
    }

    /// Explicit + confirmed: build the Xcode project for the device, install and launch.
    fn ios_build_and_run(&mut self, cx: &Context<Self>) {
        let (Some(s), Some(dev)) = (self.backend.studio(), self.ios_selected()) else { return };
        let bundle = self.dev_bundle_id(cx);
        let st = self.devices.state.clone();
        let project = s.paths.root.clone();
        self.dev_job("iOS build & run", async move {
            let xcode = s.clone().build_for_target(None, BuildTarget::Ios, true, None).await?;
            let derived = s.build_root(&project).join("iOS-DerivedData");
            let out = studio_proc::tokio_command("xcodebuild").args(devices::xcodebuild_args(&xcode, &dev.udid, &derived)).output().await?;
            if !out.status.success() {
                let tail: String = String::from_utf8_lossy(&out.stdout).lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
                anyhow::bail!("xcodebuild failed — open {}/Unity-iPhone.xcodeproj once and pick your Team under Signing & Capabilities:\n{tail}", xcode.display());
            }
            let app = devices::built_ios_app(&derived).ok_or_else(|| anyhow::anyhow!("xcodebuild produced no .app"))?;
            run_ios_app(st, dev.id, app, bundle).await
        });
    }

    pub(super) fn devices_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.dev_load(cx);
        if !self.devices.ticking {
            self.devices.ticking = true;
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let keep = this
                    .update(cx, |app, cx| {
                        let on = app.tab == Tab::Devices;
                        if on {
                            cx.notify();
                        } else {
                            app.devices.ticking = false;
                        }
                        on
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            })
            .detach();
        }
        let Some(_studio) = self.backend.studio() else {
            return div().text_sm().text_color(rgb(WARN)).child("Open a project first (Setup tab).");
        };
        let allow_net = self.devices.settings.allow_network_devices;
        let pkg = self.dev_package(cx);
        let (adb, devs, selected, busy, error, pid, logcat_on, sampler_on, last_shot, crashes, samples, lines, dropped) = {
            let g = self.devices.state.lock().unwrap();
            let min = devices::level_rank(self.devices.min_level);
            let lines: Vec<devices::LogLine> = g.log.lines.iter().rev().filter(|l| l.rank() >= min).take(SHOWN_LINES).cloned().collect();
            (
                g.adb.clone(),
                g.devices.clone(),
                g.selected.clone(),
                g.busy.clone(),
                g.error.clone(),
                g.pid,
                g.logcat.is_some(),
                g.sampler.is_some(),
                g.last_shot.clone(),
                g.crashes.iter().rev().take(12).cloned().collect::<Vec<_>>(),
                g.samples.iter().rev().take(40).cloned().collect::<Vec<_>>(),
                lines,
                g.log.dropped,
            )
        };

        // ---------------------------------------------------------------- devices
        let adb_note = match &adb {
            Some(p) => format!("adb: {}", p.display()),
            None => "adb not found — install Android Build Support (Ship → Android → Install module) or set ANDROID_HOME.".into(),
        };
        let mut rows = vec![];
        for d in &devs {
            let serial = d.serial.clone();
            let usable = d.usable(allow_net);
            let sel = selected.as_deref() == Some(d.serial.as_str());
            rows.push(
                div()
                    .id(SharedString::from(format!("dv-{}", d.serial)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .child(dot(if usable { OK } else { WARN }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(d.label()))
                    .child(chip(if d.emulator { "emulator".to_owned() } else if d.network { "network".into() } else if d.usb.is_empty() { "usb".into() } else { d.usb.clone() }, if d.network { WARN } else { MUTED }))
                    .when_some(d.hint(), |r, h| r.child(div().flex_1().text_xs().text_color(rgb(WARN)).child(h)))
                    .when(usable, |r| {
                        r.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.devices.state.lock().unwrap().selected = Some(serial.clone());
                            cx.notify();
                        }))
                    }),
            );
        }
        let has_target = selected.as_ref().is_some_and(|s| devs.iter().any(|d| &d.serial == s && d.usable(allow_net)));
        let android = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("ANDROID (USB)"))
            .child(div().flex().items_center().gap_1().child(div().flex_1().text_xs().text_color(rgb(if adb.is_some() { MUTED } else { WARN })).child(adb_note)).child(button("dv-refresh", "Refresh devices", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.devices.state.lock().unwrap().adb = devices::find_adb(this.dev_editor().as_deref());
                this.dev_refresh();
                cx.notify();
            }))))
            .when(devs.is_empty() && adb.is_some(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No devices. Enable Developer options → USB debugging on the phone, connect it with a cable and accept the prompt, then Refresh.")))
            .children(rows)
            .child(div().flex().gap_1().child(div().flex_1().child(self.devices.package.clone())).child(button("dv-save", "Save", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.dev_save_settings(cx);
                cx.notify();
            }))))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("App: {pkg}{}", pid.map(|p| format!(" (running, pid {p})")).unwrap_or_default())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(primary("dv-run", "Build & Run on device", if has_target { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.dev_build_and_run(cx);
                        cx.notify();
                    })))
                    .child(button("dv-inst", "Install last build", if has_target { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.dev_install_last(cx);
                        cx.notify();
                    })))
                    .child(button("dv-launch", "Launch", if has_target { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| this.dev_launch(cx, false))))
                    .child(button("dv-stop", "Stop app", if has_target { WARN } else { MUTED }).on_click(cx.listener(|this, _, _, cx| this.dev_launch(cx, true))))
                    .child(button("dv-shot", "Screenshot", if has_target { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.dev_screenshot();
                        cx.notify();
                    })))
                    .child(button("dv-log", if logcat_on { "■ Stop logcat" } else { "Logcat" }, if logcat_on { WARN } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                        this.dev_toggle_logcat(cx);
                        cx.notify();
                    })))
                    .child(button("dv-perf", if sampler_on { "■ Stop sampling" } else { "Sample performance" }, if sampler_on { WARN } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                        this.dev_toggle_sampler(cx);
                        cx.notify();
                    }))),
            )
            .when_some(busy, |d, b| d.child(chip(format!("⏳ {b}…"), ACCENT)))
            .when_some(error, |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(e)))
            .when_some(last_shot, |d, p| {
                let shown = p.clone();
                d.child(
                    div()
                        .id("dv-shot-img")
                        .flex()
                        .gap_2()
                        .items_end()
                        .child(div().rounded_md().overflow_hidden().child(img(shown).max_h(px(220.)).max_w(px(360.))))
                        .child(button("dv-shot-open", "Show in folder", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&p)))),
                )
            });

        // ---------------------------------------------------------------- crashes + perf
        let crash_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!crashes.is_empty(), |d| d.child(section(format!("CRASHES ({})", crashes.len()))))
            .children(crashes.into_iter().enumerate().map(|(i, (c, path))| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(chip(c.kind.label(), ERR))
                    .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(c.time.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(c.headline.clone()))
                    .when_some(path, |d, p| d.child(button(SharedString::from(format!("dv-cr-{i}")), "Open log", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p)))))
            }));
        let perf_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!samples.is_empty(), |d| {
                let latest = &samples[0];
                d.child(section("PERFORMANCE (newest first — also in the Performance tab)"))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {} frames · p50 {} / p95 {} / p99 {} ms · janky {} · PSS {} (Java {}, native {}, graphics {})",
                        latest.source,
                        latest.frames,
                        ms(latest.p50_ms),
                        ms(latest.p95_ms),
                        ms(latest.p99_ms),
                        latest.janky_percent.map(|j| format!("{j:.1}%")).unwrap_or("–".into()),
                        mb(latest.mem.total_pss_kb),
                        mb(latest.mem.java_heap_kb),
                        mb(latest.mem.native_heap_kb),
                        mb(latest.mem.graphics_kb)
                    )))
                    .child(div().flex().items_end().gap(px(2.)).h(px(36.)).children(samples.iter().rev().map(|s| {
                        let v = s.p95_ms.unwrap_or(0.0);
                        let h = (v / (BUDGET_MS * 3.0)).clamp(0.05, 1.0) as f32 * 36.0;
                        div().w(px(6.)).h(px(h)).rounded_t_xs().bg(rgb(if v > BUDGET_MS { WARN } else { ACCENT }))
                    })))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("bars: p95 frame time per sample (amber = over the {BUDGET_MS} ms / 60 fps budget)")))
            })
            .when(samples.is_empty() && sampler_on, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Sampling… the first sample arrives after the interval.")));

        // ---------------------------------------------------------------- logcat
        let mut level_btns = vec![];
        for l in ['V', 'D', 'I', 'W', 'E'] {
            let on = self.devices.min_level == l;
            level_btns.push(button(SharedString::from(format!("dv-lv-{l}")), format!("{l}+"), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.devices.min_level = l;
                cx.notify();
            })));
        }
        let log_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section(format!("LOGCAT{}", if dropped > 0 { format!(" (oldest {dropped} lines dropped)") } else { String::new() })))
            .child(div().flex().gap_1().children(level_btns).child(button("dv-clear", "Clear", MUTED).on_click(cx.listener(|this, _, _, cx| {
                let mut g = this.devices.state.lock().unwrap();
                g.log = LogRing::new(LOG_CAP);
                g.crashes.clear();
                cx.notify();
            }))))
            .child(
                div()
                    .id("dv-logview")
                    .flex()
                    .flex_col()
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(BG))
                    .when(lines.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(if logcat_on { "Waiting for lines from the app…" } else { "Start Logcat to stream the app's log." })))
                    .children(lines.into_iter().map(|l| {
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .font_family(MONO)
                            .child(div().text_color(rgb(MUTED)).child(l.time.clone()))
                            .child(div().w(px(10.)).text_color(rgb(level_color(l.level))).child(l.level.to_string()))
                            .child(div().w(px(90.)).truncate().text_color(rgb(MUTED)).child(l.tag.clone()))
                            .child(div().flex_1().min_w_0().text_color(rgb(level_color(l.level))).child(l.msg.clone()))
                    })),
            );

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(sections.panel("Android")
                .child(android))
            .child(sections.panel("Crashes")
                .child(crash_box))
            .child(sections.panel("Performance")
                .child(perf_box))
            .child(sections.panel("Device logs")
                .child(log_box)
                .when(cfg!(target_os = "macos"), |d| d.child(self.ios_box(cx)))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "USB only: adb's own server stays on this computer (localhost). The studio never turns on network or wireless adb; devices connected over the network are ignored unless [devices] allow_network_devices = true.",
            )))
    }

    fn ios_box(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let (list, selected, console) = {
            let g = self.devices.state.lock().unwrap();
            (g.ios.clone(), g.ios_selected.clone(), g.ios_console.iter().rev().take(200).cloned().collect::<Vec<_>>())
        };
        let confirming = self.devices.confirm_xcode;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("iOS (this Mac)"))
            .child(div().flex().gap_1().child(div().flex_1().child(self.devices.ios_bundle.clone())).child(button("io-refresh", "Refresh iOS devices", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.ios_refresh();
                cx.notify();
            }))))
            .children(list.iter().map(|d| {
                let id = d.id.clone();
                let sel = selected.as_deref() == Some(d.id.as_str());
                div()
                    .id(SharedString::from(format!("io-{}", d.id)))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(dot(if d.connected() { OK } else { MUTED }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — {} iOS {}", d.name, d.model, d.os)))
                    .child(chip(if d.transport.is_empty() { "?".to_owned() } else { d.transport.clone() }, MUTED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.devices.state.lock().unwrap().ios_selected = Some(id.clone());
                        cx.notify();
                    }))
            }))
            .when(!confirming, |d| {
                d.child(primary("io-run", "Build in Xcode & Run…", OK).on_click(cx.listener(|this, _, _, cx| {
                    this.devices.confirm_xcode = true;
                    cx.notify();
                })))
            })
            .when(confirming, |d| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(
                    "Builds iOS in Unity, then runs `xcodebuild … -allowProvisioningUpdates` (Xcode may create or download a development provisioning profile for your Apple team), installs the app on the selected device and launches it with its console streamed below. Signing needs your Team selected once in Xcode (Unity-iPhone → Signing & Capabilities).",
                ))
                .child(div().flex().gap_1().child(primary("io-run-ok", "Build & run", OK).on_click(cx.listener(|this, _, _, cx| {
                    this.devices.confirm_xcode = false;
                    this.ios_build_and_run(cx);
                    cx.notify();
                }))).child(button("io-run-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.devices.confirm_xcode = false;
                    cx.notify();
                }))))
            })
            .when(!console.is_empty(), |d| {
                d.child(
                    div()
                        .id("io-console")
                        .flex()
                        .flex_col()
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .p_1()
                        .rounded_md()
                        .bg(rgb(BG))
                        .children(console.into_iter().map(|l| div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(l))),
                )
            })
            .child(div().text_xs().text_color(rgb(MUTED)).child("Uses xcrun devicectl (Xcode 15+). Not verified on a real device yet — report problems with the exact error shown."))
    }
}

/// Install with devicectl, then launch with `--console` and stream the output into the panel.
async fn run_ios_app(st: Arc<Mutex<DevState>>, device: String, app: PathBuf, bundle: String) -> anyhow::Result<()> {
    let out = studio_proc::tokio_command("xcrun").args(devices::devicectl_install_args(&device, &app)).output().await?;
    if !out.status.success() {
        anyhow::bail!("devicectl install failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let mut child = studio_proc::tokio_command("xcrun")
        .args(devices::devicectl_launch_args(&device, &bundle, true))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let Some(stdout) = child.stdout.take() else { return Ok(()) };
    let st2 = st.clone();
    let h = tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let mut g = st2.lock().unwrap();
            if g.ios_console.len() >= 2000 {
                g.ios_console.pop_front();
            }
            g.ios_console.push_back(l);
        }
        drop(child);
    });
    if let Some(old) = st.lock().unwrap().ios_task.replace(h.abort_handle()) {
        old.abort();
    }
    Ok(())
}
