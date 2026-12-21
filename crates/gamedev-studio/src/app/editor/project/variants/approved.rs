//! Compare a single verified historical copy. Going further back replaces
//! that copy and leaves the four editable choices and the project copy alone.
use super::*;
use studio_core::review::ImportReceipt;

mod sheet_install;

type Revision = (forge::Origin, ImportReceipt);

fn measured_value(measurement: Option<&forge::UnityImportMeasurement>, key: &str) -> Option<String> {
    let value = measurement?.properties.get(key)?;
    value.as_str().map(str::to_owned).or_else(|| value.as_u64().map(|n| n.to_string()))
}

fn import_measurements(receipt: &ImportReceipt, unity: &forge::ApprovedUnityComparison) -> Div {
    let name = |r: &ImportReceipt| format!("r{} · {}", r.revision, short(&r.commit));
    measurement_table(
        (name(receipt), unity.selected.as_ref()),
        unity.neighbor.as_ref().map(|(r, measurement)| (name(r), measurement.as_ref())),
    )
}

type MeasurementColumn<'a> = (String, Option<&'a forge::UnityImportMeasurement>);

pub(super) fn pending_measurements(unity: &forge::PendingUnityComparison) -> Div {
    let name = |caption: &str, record: Option<&forge::UnityImportMeasurement>| {
        record.map_or_else(|| caption.to_owned(), |record| {
            let receipt = record.receipt();
            format!("{caption} · prior r{} · {}", receipt.revision, short(&receipt.commit))
        })
    };
    measurement_table(
        (name("Current", unity.current.as_ref()), unity.current.as_ref()),
        Some((name("Proposed", unity.proposed.as_ref()), unity.proposed.as_ref())),
    )
}

fn measurement_table(selected: MeasurementColumn<'_>, peer: Option<MeasurementColumn<'_>>) -> Div {
    let current = selected.1;
    let compared = peer.as_ref().and_then(|(_, record)| *record);
    let has_peer = peer.is_some();
    let edition = |(name, measurement): MeasurementColumn<'_>| {
        div().flex_1().min_w_0()
            .child(label(name).whitespace_normal().text_xs().line_height(px(16.)))
            .when(measurement.is_none(), |d| {
                d.child(label("No saved measurement").text_xs().line_height(px(16.)))
            })
    };
    let mut card = div().flex().flex_col().gap(px(2.)).pt_1()
        .child(label("Unity import measurements").text_xs())
        .child(row().gap_2().child(label("Property").w(px(98.)).flex_none().text_xs()).child(edition(selected))
            .when_some(peer, |r, column| r.child(edition(column))));
    let fields = [
        ("type", "Imported type"),
        ("meshes", "Mesh uses"),
        ("uniqueMeshes", "Distinct meshes"),
        ("importedVertices", "Vertices"),
        ("importedTriangles", "Triangles"),
        ("width", "Width (px)"),
        ("height", "Height (px)"),
        ("mipLevels", "Mip levels"),
        ("graphicsFormat", "Texture format"),
        ("nativeMemoryBytes", "Unity memory (B)"),
        ("samples", "Samples"),
        ("rate", "Sample rate (Hz)"),
        ("channels", "Audio channels"),
    ];
    let values = fields.into_iter().map(|(key, title)| {
        (title, measured_value(current, key), measured_value(compared, key))
    }).chain(std::iter::once((
        "Importer SHA-256",
        current.map(|m| short(&m.metadata_sha256)),
        compared.map(|m| short(&m.metadata_sha256)),
    )));
    for (title, left, right) in values.filter(|(_, l, r)| l.is_some() || r.is_some()) {
        let color = if left.as_ref().zip(right.as_ref()).is_some_and(|(l, r)| l != r) {
            ACCENT
        } else {
            TEXT
        };
        let cell = |value: Option<String>| {
            div().flex_1().min_w_0().whitespace_normal().text_xs().line_height(px(16.)).text_color(rgb(color))
                .child(value.unwrap_or_else(|| "—".to_owned()))
        };
        card = card.child(row().gap_2()
            .child(label(title).w(px(98.)).flex_none().text_xs().line_height(px(16.)))
            .child(cell(left))
            .when(has_peer, |r| r.child(cell(right))));
    }
    card
}

pub(super) struct Failure {
    pub(super) message: String,
    target: Revision,
    scope: forge::ApprovalScope,
    stale: bool,
}

pub(super) struct Snapshot {
    index: usize,
    back: usize,
    displayed: Revision,
    older: Option<Revision>,
    newer: Option<Revision>,
    unity: forge::ApprovedUnityComparison,
    install: Option<sheet_install::State>,
    _temp: Option<tempfile::TempDir>,
}

impl Variants {
    pub(super) fn archived(&self) -> bool {
        self.archive
            .as_ref()
            .is_some_and(|a| a.index == self.selected)
    }

    fn show_snapshot(
        &mut self,
        displayed: Revision,
        mut decoded: Set,
        file: forge::ApprovedFile,
        cx: &mut Context<StudioApp>,
    ) -> Result<()> {
        let back = self
            .archive
            .as_ref()
            .filter(|a| self.selected == a.index)
            .map_or(self.selected, |a| a.back);
        ensure!(
            decoded.takes.len() == 1
                && self.source.as_ref() == Some(&decoded.source)
                && decoded.takes[0].sha == displayed.1.sha256,
            "Approval preview changed. Reload Forge."
        );
        let take = &mut decoded.takes[0];
        take.title = "History";
        take.detail = format!(
            "{} · r{} · {} · {}",
            displayed.0.recipe,
            displayed.1.revision,
            displayed.1.branch,
            short(&displayed.1.commit)
        );
        if decoded.kind == AssetKind::Audio {
            take.info = "Approved recording · Independent waveform scale".into();
        }
        let (index, temp) = if self.archive_only {
            if let Some(set) = &self.set {
                let old = &set.takes[0];
                if let Some(report) = &old.report {
                    report.geometry.release(cx);
                }
                old.release_images(cx);
            }
            self.set = Some(Arc::new(decoded));
            (0, None)
        } else {
            let Some(set) = self.set.as_mut().and_then(Arc::get_mut) else {
                anyhow::bail!("A preview is still loading. Try again.")
            };
            ensure!(
                decoded.kind == set.kind && decoded.source == set.source,
                "Reload history."
            );
            if let Some(old) = &self.archive {
                ensure!(old.index + 1 == set.takes.len(), "Reload history.");
                let retired = set.takes.pop().unwrap();
                if let Some(report) = &retired.report {
                    report.geometry.release(cx);
                }
                retired.release_images(cx);
            }
            let index = set.takes.len();
            set.takes.push(decoded.takes.remove(0));
            (index, Some(decoded._temp))
        };
        let old = self.archive.replace(Snapshot {
            index,
            back,
            displayed,
            older: file.older,
            newer: file.newer,
            unity: file.unity,
            install: file.sprite_sheet.then(sheet_install::State::default),
            _temp: temp,
        });
        self.choose(index, cx);
        drop(old);
        Ok(())
    }
}

impl StudioApp {
    pub(super) fn open_approval(&mut self, displayed: Revision, cx: &mut Context<Self>) {
        self.open_checked_approval(displayed, forge::ApprovalScope::History, cx);
    }
    pub(super) fn open_checked_approval(
        &mut self,
        displayed: Revision,
        scope: forge::ApprovalScope,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        let v = &mut self.editor.variants;
        if self.tab != Tab::Forge
            || v.busy.is_some()
            || v.error
            || v.root.as_ref() != Some(&root)
            || v.source.as_ref() != Some(&displayed.0.source)
            || (!v.archive_only && v.set.as_ref().is_none_or(|s| s.detached))
        {
            return;
        }
        let token = Arc::new(());
        v.busy = Some(token.clone());
        v.decision = Decision::default();
        v.archive_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let current = root.clone();
            let target = displayed.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let file = forge::preview_revision(&root, &displayed.0, &displayed.1, scope)?;
                    let decoded = if file.sprite_sheet {
                        recipe::decode_packed_atlas(displayed.0.source.clone(), &file.bytes)?
                    } else {
                        recipe::decode(displayed.0.source.clone(), &file.bytes, true, None)?
                    };
                    forge::recheck_approval(&root, &displayed.0, &displayed.1, scope)?;
                    anyhow::Ok((displayed, decoded, file))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.output_root().as_ref() != Some(&current) {
                    return;
                }
                let v = &mut app.editor.variants;
                if !v.is_current(&token) {
                    return;
                }
                v.busy = None;
                if let Err(err) = result.and_then(|(r, decoded, file)| {
                    v.show_snapshot(r, decoded, file, cx)
                }) {
                    v.archive_error = Some(Failure {
                        message: format!("History unavailable · {err}"),
                        target,
                        scope,
                        stale: err.is::<forge::ApprovalChanged>(),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn approval_failure(&self, error: &Failure, cx: &mut Context<Self>) -> Div {
        let displayed = error.target.clone();
        let stale = error.stale;
        let scope = error.scope;
        let (id, caption) = if stale && self.editor.variants.archive_only {
            ("refresh-approval", "Refresh list")
        } else if stale {
            ("refresh-approval", "Reload variants")
        } else {
            ("retry-approval", "Retry preview")
        };
        let label_text = format!(
            "{} · r{} · {}",
            displayed.0.recipe,
            displayed.1.revision,
            short(&displayed.1.commit)
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(0x211e1c))
            .child(
                row()
                    .flex_wrap()
                    .child(label(label_text).text_xs())
                    .child(div().flex_1())
                    .child(
                        measure(self, id, button(id, caption, ACCENT)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                let v = &app.editor.variants;
                                if v.archive_error
                                    .as_ref()
                                    .is_some_and(|e| e.target == displayed)
                                {
                                    if stale && v.archive_only {
                                        app.refresh_approvals(Some(displayed.0.source.clone()), cx);
                                    } else if stale {
                                        app.open_variants(displayed.0.source.clone(), cx);
                                    } else {
                                        app.open_checked_approval(displayed.clone(), scope, cx);
                                    }
                                }
                            },
                        )),
                    ),
            )
            .child(label(error.message.clone()).text_xs().text_color(rgb(WARN)))
    }

    pub(super) fn history_button(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let v = &self.editor.variants;
        if v.archived() || v.error || v.set.as_ref()?.detached {
            return None;
        }
        let recent = &v.history.receipts;
        let shown = v
            .archive
            .as_ref()
            .map(|a| &a.displayed)
            .or_else(|| {
                recent
                    .iter()
                    .find(|(_, r)| Some(r) != v.history.current_receipt.as_ref())
            })
            .or_else(|| recent.first())?
            .clone();
        Some(
            measure(
                self,
                "open-history",
                button("open-history", "History", ACCENT),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.open_approval(shown.clone(), cx))),
        )
    }

    pub(super) fn approval_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let v = &self.editor.variants;
        let snapshot = v.archive.as_ref().filter(|_| v.archived())?;
        let (source, receipt) = &snapshot.displayed;
        let changed = !v.archive_only && v.set.as_ref()?.takes[0].sha != source.sha256;
        let commit = receipt.commit.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .p_2()
                .bg(rgb(0x191e28))
                .rounded_md()
                .child(
                    row()
                        .flex_wrap()
                        .child(chip("Verified approval", OK))
                        .child(div().flex_1())
                        .child(
                            button("copy-approval-commit", "Copy commit", ACCENT).on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        commit.clone(),
                                    ));
                                }),
                            ),
                        ),
                )
                .child(inspect::check(
                    "Recipe",
                    format!("{} · r{}", source.recipe, receipt.revision),
                    false,
                ))
                .child(inspect::check("Branch", receipt.branch.clone(), false))
                .child(inspect::check("Commit", short(&receipt.commit), false))
                .child(inspect::check(
                    "File SHA-256",
                    short(&receipt.sha256),
                    false,
                ))
                .child(inspect::check(
                    "Source at approval",
                    short(&source.sha256),
                    changed,
                ))
                .when(changed, |d| {
                    d.child(
                        label("The open source differs from this revision.")
                            .text_xs()
                            .text_color(rgb(WARN)),
                    )
                })
                .child(label(receipt.destination.clone()).text_xs()),
        )
    }

    pub(super) fn history_controls(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.editor.variants;
        let Some(a) = v.archive.as_ref().filter(|_| v.archived()) else {
            return div();
        };
        let mut controls = row().flex_wrap().child(chip("History · Read only", ACCENT));
        for (id, title, dest) in [
            ("older-approval", "Older", &a.older),
            ("newer-approval", "Newer", &a.newer),
        ] {
            if let Some(target) = dest.clone() {
                controls = controls.child(measure(self, id, button(id, title, ACCENT)).on_click(
                    cx.listener(move |app, _, _, cx| app.open_approval(target.clone(), cx)),
                ));
            }
        }
        if !v.archive_only {
            let back = a.back;
            controls = controls.child(div().flex_1()).child(
                measure(
                    self,
                    "back-to-take",
                    button("back-to-take", "Back to variants", MUTED),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    let v = &mut app.editor.variants;
                    if v.busy.is_none() && v.archived() {
                        v.choose(back, cx);
                    }
                })),
            );
        }
        div().flex().flex_col().gap_1()
            .child(controls)
            .child(import_measurements(&a.displayed.1, &a.unity))
    }

    pub(super) fn approval_link(
        &self,
        revision: Revision,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        button(("revisit", revision.1.id as usize), "Inspect", ACCENT)
            .on_click(cx.listener(move |app, _, _, cx| app.open_approval(revision.clone(), cx)))
    }
}
