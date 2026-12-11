//! Setup → Doctor: one-click self-test with PASS / WARN / FAIL per check, a fix hint for
//! each problem, and a redacted "Copy report".

use super::StudioApp;
use crate::backend::doctor::DoctorRun;
use crate::widgets::{button, chip, dot, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context};
use std::sync::{Arc, Mutex};
use studio_core::doctor::{counts, Status};
use studio_core::events::Level;

#[derive(Default)]
pub struct DoctorUi {
    pub run: Arc<Mutex<DoctorRun>>,
}

pub fn status_color(s: Status) -> u32 {
    match s {
        Status::Pass => OK,
        Status::Warn => WARN,
        Status::Fail => ERR,
        Status::Skip => MUTED,
    }
}

impl StudioApp {
    pub(super) fn run_doctor(&mut self) {
        self.backend.run_doctor(self.doctor.run.clone());
    }

    pub(super) fn copy_doctor_report(&mut self, cx: &mut Context<Self>) {
        let results = self.doctor.run.lock().unwrap().results.clone();
        if results.is_empty() {
            self.backend.log(Level::Info, "doctor", "run the Doctor first");
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.backend.doctor_report(&results)));
        self.backend.log(Level::Info, "doctor", "Doctor report copied (secrets, e-mails and your home folder redacted)");
    }

    pub(super) fn doctor_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let run = self.doctor.run.lock().unwrap().clone();
        let (p, w, f, _) = counts(&run.results);
        let label = if run.preparing {
            "Scanning tools…".to_owned()
        } else if run.running {
            format!("Running… {}/{}", run.results.len(), run.total)
        } else if run.finished_ms.is_some() {
            "Run Doctor again".to_owned()
        } else {
            "Run Doctor".to_owned()
        };
        let mut rows = vec![];
        for c in &run.results {
            let col = status_color(c.status);
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(dot(col))
                            .child(div().w_12().text_xs().font_family(MONO).text_color(rgb(col)).child(c.status.label()))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(c.title))
                            .child(div().flex_1())
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} ms", c.elapsed_ms))),
                    )
                    .child(div().pl_4().text_xs().text_color(rgb(MUTED)).child(c.detail.clone()))
                    .when_some(c.fix.clone(), |d, fix| d.child(div().pl_4().text_xs().text_color(rgb(TEXT)).child(format!("→ {fix}")))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("DOCTOR (checks Codex, the MCP server, Unity, Blender, git, GPU, disk, tools and keys)"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(primary("doc-run", label, if run.running { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                        this.run_doctor();
                        cx.notify();
                    })))
                    .when(!run.running && !run.results.is_empty(), |d| {
                        d.child(button("doc-copy", "Copy report (redacted)", MUTED).on_click(cx.listener(|this, _, _, cx| this.copy_doctor_report(cx))))
                    })
                    .when(!run.results.is_empty(), |d| {
                        d.child(chip(format!("{p} pass"), OK)).when(w > 0, |d| d.child(chip(format!("{w} warn"), WARN))).when(f > 0, |d| d.child(chip(format!("{f} fail"), ERR)))
                    }),
            )
            .children(rows)
    }
}
