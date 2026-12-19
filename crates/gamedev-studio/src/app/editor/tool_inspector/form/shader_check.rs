//! Read-only analysis of one saved ShaderLab source snapshot.
use super::*;
use anyhow::{Result, ensure};
use std::{io::Read, path::Path};
use studio_core::shader::{self, Budget, Lint, Platform};

const SOURCE_LIMIT: u64 = 256 * 1024;

#[derive(Debug)]
struct Report {
    lint: Lint,
    budget: Budget,
}

pub(super) struct Preview {
    pub(super) payload: String,
    ticket: Arc<()>,
    result: Option<Result<Report, String>>,
}

impl Report {
    fn read(root: &Path, payload: &str) -> Result<Self> {
        let draft: Value = serde_json::from_str(payload)?;
        let relative = Path::new(draft["path"].as_str().unwrap_or_default());
        ensure!(
            project_file::argument("shader_check", "path", relative).is_some(),
            "Choose a .shader source under Assets."
        );
        let path = outputs::project_path(root, relative)
            .map_err(|_| anyhow::anyhow!("The shader must be a regular local Project file."))?;
        let before = project::file_stamp(root, relative);
        ensure!(before.is_some(), "The saved shader is unavailable.");
        let input = std::fs::File::open(path)
            .map_err(|_| anyhow::anyhow!("The shader source could not be opened."))?;
        let mut source = Vec::new();
        input
            .take(SOURCE_LIMIT + 1)
            .read_to_end(&mut source)
            .map_err(|_| anyhow::anyhow!("The shader source could not be read."))?;
        ensure!(
            source.len() as u64 <= SOURCE_LIMIT,
            "The shader exceeds the 256 KiB source preview limit."
        );
        ensure!(
            before == project::file_stamp(root, relative),
            "The shader changed while reading. Run the check again."
        );
        ensure!(
            studio_core::gitops::inspection::lfs_pointer(&source).is_none(),
            "Fetch the Git LFS file before checking its source."
        );
        let source = std::str::from_utf8(&source)
            .map_err(|_| anyhow::anyhow!("Shader source must be UTF-8."))?;
        let mut platforms = Vec::new();
        for platform in draft["platforms"].as_array().into_iter().flatten() {
            let platform: Platform = platform
                .as_str()
                .unwrap_or_default()
                .parse()
                .map_err(anyhow::Error::msg)?;
            if !platforms.contains(&platform) {
                platforms.push(platform);
            }
        }
        if platforms.is_empty() {
            platforms = vec![Platform::Mobile, Platform::Desktop];
        }
        Ok(Self {
            lint: shader::lint(source),
            budget: shader::budget(source, &platforms),
        })
    }

    fn view(&self) -> Div {
        let lint = &self.lint;
        let budget = &self.budget;
        let name = lint.shader_name.as_deref().unwrap_or("Shader source");
        let mut panel = col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x111721))
            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(name.to_owned()))
            .child(
                label(if lint.ok {
                    "Source lint passed"
                } else {
                    "Source lint found errors"
                })
                .text_color(rgb(if lint.ok { OK } else { WARN })),
            )
            .child(
                row().flex_wrap().gap_2()
                    .child(metric(budget.passes, "Passes"))
                    .child(metric(budget.variants, "Estimated variants"))
                    .child(metric(budget.texture_samples, "Texture samples per program")),
            );
        for platform in &budget.platforms {
            let target = match platform.platform {
                Platform::Mobile => "Mobile",
                Platform::Desktop => "Desktop",
            };
            let verdict = if platform.pass {
                "Within budget estimate"
            } else {
                "Over budget estimate"
            };
            panel = panel.child(
                row().flex_wrap().gap_1()
                    .child(div().flex_1().child(target))
                    .child(label(verdict).text_color(rgb(if platform.pass { OK } else { WARN }))),
            );
        }
        panel = messages(panel, &lint.errors, WARN);
        panel = messages(panel, &lint.warnings, MUTED);
        for platform in &budget.platforms {
            panel = messages(panel, &platform.failures, WARN);
            panel = messages(panel, &platform.warnings, MUTED);
        }
        panel
    }
}

fn metric(value: impl std::fmt::Display, title: &'static str) -> Div {
    col().flex_grow(1.).p_1().rounded_sm().bg(rgb(0x222b39))
        .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child(value.to_string()))
        .child(label(title))
}

fn messages(mut panel: Div, messages: &[String], color: u32) -> Div {
    const VISIBLE: usize = 12;
    for message in messages.iter().take(VISIBLE) {
        panel = panel
            .child(label(message.chars().take(360).collect::<String>()).text_color(rgb(color)));
    }
    if messages.len() > VISIBLE {
        panel = panel.child(label(format!("{} more messages", messages.len() - VISIBLE)));
    }
    panel
}

impl Form {
    pub(super) fn shader_check_control(
        &self,
        app: &StudioApp,
        payload: &Result<String, String>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if self.scope.tool != "shader_check" {
            return None;
        }
        let mut panel = col().gap_1().flex_none().child(label(
            "Saved source and estimated budgets · Unity compiler unchecked",
        ));
        if let (Some(root), Ok(expected)) = (&self.scope.root, payload) {
            if app
                .editor
                .link
                .as_ref()
                .is_some_and(|link| &link.root == root)
            {
                let key = Arc::downgrade(&self.key);
                let root = root.clone();
                let expected = expected.clone();
                let running = self
                    .shader_check
                    .as_ref()
                    .is_some_and(|p| p.result.is_none());
                if running {
                    panel = panel.child(label("Checking source…"));
                } else {
                    panel = panel.child(
                        routes::measure_tool(
                            "form-shader-check",
                            true,
                            button("tool-shader-check", "Check saved source", ACCENT),
                            cx,
                        )
                        .on_click(cx.listener(move |app, _, w, cx| {
                            let current = Self::current(app, &key).is_some_and(|f| {
                                f.payload(cx).as_ref() == Ok(&expected)
                                    && f.shader_check.as_ref().is_none_or(|p| p.result.is_some())
                            });
                            if !current
                                || !w.is_window_active()
                                || app.editor.windows.main != Some(w.window_handle())
                                || !app.editor_unobstructed()
                                || w.pending_input().is_some()
                                || app
                                    .editor
                                    .link
                                    .as_ref()
                                    .is_none_or(|link| link.root != root)
                            {
                                return;
                            }
                            Self::begin_shader_check(
                                app,
                                root.clone(),
                                key.clone(),
                                expected.clone(),
                                cx,
                            );
                        })),
                    );
                }
            }
        }
        if let Some(preview) = self
            .shader_check
            .as_ref()
            .filter(|p| payload.as_ref() == Ok(&p.payload))
        {
            match &preview.result {
                Some(Ok(report)) => panel = panel.child(report.view()),
                Some(Err(error)) => panel = panel.child(label(error.clone()).text_color(rgb(WARN))),
                None => {}
            }
        }
        Some(panel)
    }

    fn begin_shader_check(
        app: &mut StudioApp,
        root: PathBuf,
        key: Weak<()>,
        payload: String,
        cx: &mut Context<StudioApp>,
    ) {
        let Some(form) = app.editor.tool_form.as_mut() else {
            return;
        };
        let preview = Preview {
            payload: payload.clone(),
            ticket: Arc::new(()),
            result: None,
        };
        let ticket = Arc::downgrade(&preview.ticket);
        form.shader_check = Some(preview);
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let draft = payload.clone();
            let read_root = root.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { Report::read(&read_root, &draft).map_err(|err| err.to_string()) },
                )
                .await;
            let _ = entity.update(cx, |app, cx| {
                if app
                    .editor
                    .link
                    .as_ref()
                    .is_none_or(|link| link.root != root)
                    || app.editor.tool_form.as_ref().is_none_or(|f| {
                        !key.ptr_eq(&Arc::downgrade(&f.key))
                            || !f.scope.same_project(app)
                            || f.payload(cx).as_ref() != Ok(&payload)
                    })
                {
                    return;
                }
                if let Some(pending) = app
                    .editor
                    .tool_form
                    .as_mut()
                    .and_then(|f| f.shader_check.as_mut())
                    .filter(|p| ticket.ptr_eq(&Arc::downgrade(&p.ticket)))
                {
                    pending.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(debug_assertions)]
impl Form {
    pub(in crate::app::editor) fn lab_shader_source(&self) -> Option<(bool, usize)> {
        let report = self.shader_check.as_ref()?.result.as_ref()?.as_ref().ok()?;
        Some((report.lint.ok, report.budget.platforms.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_check_reports_only_requested_budgets_and_refuses_unavailable_source() {
        let root = tempfile::tempdir().unwrap();
        let assets = root.path().join("Assets");
        std::fs::create_dir(&assets).unwrap();
        let source = assets.join("Lab.shader");
        let draft =
            json!({"path": "Assets/Lab.shader", "platforms": ["mobile", "mobile"]}).to_string();
        std::fs::write(
            &source,
            r#"Shader "MAGS/Lab" { SubShader { Pass {
                CGPROGRAM
                #pragma vertex vert
                #pragma fragment frag
                float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                half4 frag() : SV_Target { return half4(1, 1, 1, 1); }
                ENDCG
            } } }"#,
        )
        .unwrap();
        let report = Report::read(root.path(), &draft).unwrap();
        assert!(report.lint.ok, "{:?}", report.lint);
        assert_eq!(report.budget.platforms.len(), 1);
        assert_eq!(report.budget.platforms[0].platform, Platform::Mobile);

        std::fs::write(&source, "HLSLPROGRAM").unwrap();
        assert!(!Report::read(root.path(), &draft).unwrap().lint.ok);
        std::fs::write(&source, vec![b' '; SOURCE_LIMIT as usize + 1]).unwrap();
        assert!(
            Report::read(root.path(), &draft)
                .unwrap_err()
                .to_string()
                .contains("256 KiB")
        );
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 123\n",
            "0".repeat(64)
        );
        std::fs::write(&source, pointer).unwrap();
        assert!(
            Report::read(root.path(), &draft)
                .unwrap_err()
                .to_string()
                .contains("Git LFS")
        );
        let traversal = r#"{"path":"Assets/../Lab.shader"}"#;
        assert!(Report::read(root.path(), traversal).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_file(&source).unwrap();
            let outside = tempfile::NamedTempFile::new().unwrap();
            std::os::unix::fs::symlink(outside.path(), source).unwrap();
            assert!(Report::read(root.path(), &draft).is_err());
        }
    }
}
