//! Local, read-only execution of the same mesh auditor as the role tool.
//! Only take bytes already admitted by the static GLB preview can reach it.
use super::*;
use std::io::{Read, Write};
use studio_mesh::{AssetTier, AuditBudget, AuditReport, Severity};

const TIERS: [(AssetTier, &str, &str); 4] = [
    (AssetTier::Prop, "Prop", "audit-prop"),
    (AssetTier::Hero, "Hero", "audit-hero"),
    (AssetTier::Character, "Character", "audit-character"),
    (AssetTier::Environment, "Environment", "audit-environment"),
];

pub(super) struct Audit {
    pub sha: String,
    pub tier: AssetTier,
    pub result: Option<Result<AuditReport>>,
    token: Arc<()>,
}

fn counts(errors: usize, warnings: usize) -> String {
    let plural = |n| if n == 1 { "" } else { "s" };
    format!(
        "{errors} error{}  ·  {warnings} warning{}",
        plural(errors),
        plural(warnings)
    )
}

fn run(path: &Path, expected: &str, tier: AssetTier) -> Result<AuditReport> {
    ensure!(path.symlink_metadata()?.is_file(), "No preview file");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(forge::LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= forge::LIMIT && forge::digest(&bytes) == expected,
        "Preview changed"
    );
    // The decoder reopens a path. Give it a private snapshot of the bytes we hashed.
    let mut copy = tempfile::Builder::new().suffix(".glb").tempfile()?;
    copy.write_all(&bytes)?;
    copy.flush()?;
    outputs::embedded_glb(copy.path())?;
    let mut report = studio_mesh::audit(copy.path(), &AuditBudget::for_tier(tier))?;
    report.path.clear();
    Ok(report)
}

impl Variants {
    // Every take selection, reload, audit and review decision retires
    // the controls that were painted for the preceding selection.
    pub(super) fn audit_current(&self, controls: &Arc<()>) -> bool {
        self.busy.is_none() && Arc::ptr_eq(&self.decision.controls, controls)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn audit_take(&mut self, tier: AssetTier, cx: &mut Context<Self>) {
        let root = self.output_root();
        let v = &mut self.editor.variants;
        if self.tab != Tab::Forge
            || root.is_none()
            || root != v.root
            || v.busy.is_some()
            || !v.ready(cx)
        {
            return;
        }
        let Some(set) = &v.set else { return };
        if set.kind != AssetKind::Model {
            return;
        }
        let t = &set.takes[v.selected];
        let sha = t.sha.clone();
        let path = t.path.clone();
        let token = Arc::new(());
        let key = Arc::downgrade(&token);
        v.geometry.open = false;
        v.decision = Decision::default();
        v.audit = Some(Audit {
            sha: sha.clone(),
            tier,
            result: None,
            token,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { run(&path, &sha, tier) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.output_root() != root {
                    return;
                }
                let Some(current) = app.editor.variants.audit.as_mut() else {
                    return;
                };
                if key.ptr_eq(&Arc::downgrade(&current.token)) {
                    current.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(in crate::app::editor) fn audit_link(&self, cx: &mut Context<Self>) -> Div {
        let Some(root) = self.output_root() else {
            return label("Open a project to inspect its models.").text_xs();
        };
        let variants = &self.editor.variants;
        if variants.busy.is_some() {
            return label("Wait for the current Forge operation to finish.").text_xs();
        }
        let controls = variants.decision.controls.clone();
        let current = move |app: &StudioApp| {
            app.tab == Tab::Forge
                && app.editor.tool_detail == Some((Tab::Forge, "mesh_budget_and_rig_auditor"))
                && app.output_root().as_ref() == Some(&root)
                && app.editor.variants.audit_current(&controls)
        };
        if let Some(set) = variants.set.as_ref().filter(|s| s.kind == AssetKind::Model) {
            let tier = variants
                .audit
                .as_ref()
                .map_or_else(|| self.default_audit_tier(), |a| a.tier);
            let take = &set.takes[variants.selected];
            if !variants.ready(cx) {
                return label("Wait for the selected GLB preview.").text_xs();
            }
            return col()
                .flex_none()
                .gap_1()
                .child(
                    label(format!(
                        "{tier:?} budget · {} · {}",
                        short(&take.sha),
                        name(&set.source)
                    ))
                    .text_xs()
                    .truncate(),
                )
                .child(
                    button(
                        "audit-selected",
                        format!("Audit {} locally", take.title),
                        ACCENT,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if current(s) {
                            s.audit_take(tier, cx)
                        }
                    })),
                );
        }
        let Some(peek) = self.editor.project.peek.as_ref() else {
            return label("Choose a static GLB in Project to audit it locally.").text_xs();
        };
        let (sha, token) = match peek.audit_source() {
            Ok((sha, token)) => (sha.to_owned(), token),
            Err(reason) => return label(reason).text_xs(),
        };
        let path = peek.path.clone();
        col()
            .flex_none()
            .gap_1()
            .child(
                label(format!("{} · {}", short(&sha), name(&path)))
                    .text_xs()
                    .truncate(),
            )
            .child(
                button("audit-open", "Open selected GLB in Forge", ACCENT).on_click(cx.listener(
                    move |s, _, _, cx| {
                        if current(s)
                            && s.editor.project.peek.as_ref().is_some_and(|p| {
                                p.current(&token)
                                    && p.path == path
                                    && p.audit_source()
                                        .is_ok_and(|(digest, _)| digest == sha.as_str())
                            })
                        {
                            s.open_variant_family(path.clone(), None, Some(sha.clone()), cx);
                        }
                    },
                )),
            )
    }

    pub(super) fn default_audit_tier(&self) -> AssetTier {
        if self.forge.hero {
            AssetTier::Hero
        } else {
            AssetTier::Prop
        }
    }

    pub(super) fn audit_panel(&self, a: &Audit, cx: &mut Context<Self>) -> Div {
        let mut tiers = row().flex_wrap().child(label("Budget").text_xs());
        for (tier, caption, tag) in TIERS {
            let shown = self.editor.variants.decision.controls.clone();
            tiers = tiers.child(
                measure(
                    self,
                    tag,
                    button(tag, caption, if tier == a.tier { ACCENT } else { MUTED }),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.editor.variants.audit_current(&shown) && s.editor.variants.audit.is_some()
                    {
                        s.audit_take(tier, cx)
                    }
                })),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x171d29))
            .child(tiers);
        let report = match &a.result {
            None => return panel.child(label("Running local mesh checks…").text_xs()),
            Some(Err(_)) => {
                return panel.child(
                    label("Could not verify this preview. Reload and check again.")
                        .text_xs()
                        .text_color(rgb(WARN)),
                )
            }
            Some(Ok(r)) => r,
        };
        let errors = report
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        let warnings = report
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count();
        panel = panel
            .child(
                row()
                    .flex_wrap()
                    .child(chip(
                        if report.pass {
                            "Checks passed"
                        } else {
                            "Needs changes"
                        },
                        if report.pass { OK } else { WARN },
                    ))
                    .child(label(counts(errors, warnings)).text_xs())
                    .child(div().flex_1())
                    .child(label(format!("{:?}  ·  {}", a.tier, short(&a.sha))).text_xs()),
            )
            .child(
                label(format!(
                    "{} / {} tris    ·    {} / {} materials    ·    {} bones    ·    {} clips",
                    report.triangles,
                    report.budget.max_tris.unwrap(),
                    report.materials.len(),
                    report.budget.max_materials.unwrap(),
                    report.bones,
                    report.clips.len()
                ))
                .text_xs(),
            );
        let mut findings: Vec<_> = report.issues.iter().collect();
        findings.sort_by_key(|i| std::cmp::Reverse(i.severity));
        for issue in findings.iter().take(16) {
            let (color, caption) = match issue.severity {
                Severity::Error => (0xff8c92, "Error"),
                Severity::Warning => (WARN, "Warning"),
                Severity::Info => (MUTED, "Info"),
            };
            let mut text = issue.message.chars().take(240).collect::<String>();
            if issue.message.len() > text.len() {
                text.push('…')
            }
            panel = panel.child(
                row()
                    .items_start()
                    .child(chip(caption, color))
                    .child(div().min_w_0().flex_1().text_xs().child(text)),
            );
        }
        if findings.len() > 16 {
            panel =
                panel.child(label(format!("Showing 16 of {} findings", findings.len())).text_xs())
        }
        panel.child(label("Local preview only · Approval and Unity import are separate.").text_xs())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_read_correctly_for_single_and_multiple_findings() {
        assert_eq!(counts(1, 2), "1 error  ·  2 warnings");
        assert_eq!(counts(0, 1), "0 errors  ·  1 warning");
    }
    #[test]
    fn audit_requires_the_same_idle_generation_even_when_the_name_is_unchanged() {
        let mut v = Variants::default();
        let controls = v.decision.controls.clone();
        assert!(v.audit_current(&controls));
        v.busy = Some(Arc::new(()));
        assert!(!v.audit_current(&controls));
        v.busy = None;
        v.decision = Decision::default();
        assert!(!v.audit_current(&controls));
        assert!(v.audit_current(&v.decision.controls));
    }

    #[test]
    fn changed_project_model_fails_before_variant_decode() {
        let tmp = tempfile::tempdir().unwrap();
        let source = PathBuf::from("Assets/Lantern.glb");
        std::fs::create_dir(tmp.path().join("Assets")).unwrap();
        let file = tmp.path().join(&source);
        std::fs::write(&file, b"changed").unwrap();
        let err = recipe::build(
            tmp.path(),
            source,
            &forge::History::default(),
            None,
            Some(&forge::digest(b"before!")),
        )
        .err()
        .unwrap();
        assert!(err.to_string().contains("Source changed"));
        assert_eq!(std::fs::read(file).unwrap(), b"changed");
    }

    #[test]
    fn stale_take_never_reaches_the_decoder() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("take.glb");
        std::fs::write(&p, b"changed").unwrap();
        assert_eq!(
            run(&p, &forge::digest(b"before"), AssetTier::Hero)
                .unwrap_err()
                .to_string(),
            "Preview changed"
        );
    }
}
