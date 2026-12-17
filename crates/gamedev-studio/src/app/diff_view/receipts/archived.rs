//! Offline-only viewer for quick_edit_unity_receipt_only's sealed snapshot.
//! It never opens the producer project, archive log or DB. No CheckedMerge is
//! deserialized, minted or restored. The overlay is a read-only diff range.
use super::*;
use anyhow::{ensure, Context as _, Result};
use serde::Deserialize;
use std::{fs, io::Read};
use studio_core::golden::sha256_hex;

mod input;
pub(in crate::app) use input::replay;

const EDITOR: &str = "0befd8a598b51a3ffa4c8cdc3162e6477c6c73c658b4e4a1c924632ffbb4de82";
const SOURCE: &str = "Assets/_Project/Scripts/A.cs";
const BEFORE: &str = "a869c28495266ce277963307009946887ad25470";
const AFTER: &str = "1251d221d39d2526157f180fbdcd59151694da07";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    format: String,
    seed: String,
    producer: String,
    proof: String,
    tree: String,
    failed: String,
    branch: String,
    checked: i64,
    diff: ReviewDiff,
    stage: String,
    result: String,
    editor: String,
    log: String,
}

fn hex(s: &str, length: usize) -> bool {
    s.len() == length && s.bytes().all(|ch| matches!(ch,b'a'..=b'f'|b'0'..=b'9'))
}

impl Packet {
    fn digest(root: &Path, digest: &str) -> Result<Vec<u8>> {
        let path = root.join("Library/VerifiedQuick.json");
        let m = fs::symlink_metadata(&path)?;
        ensure!(
            root.canonicalize()? == root
                && path.canonicalize()? == path
                && m.is_file()
                && m.len() <= 16 * 1024
                && hex(digest, 64)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(m.nlink() == 1 && m.mode() & 0o077 == 0);
        }
        let mut data = vec![];
        fs::File::open(&path)?
            .take(16 * 1024 + 1)
            .read_to_end(&mut data)?;
        ensure!(m.len() == data.len() as u64 && sha256_hex(&data) == digest);
        Ok(data)
    }

    fn read(root: &Path, digest: &str) -> Result<Self> {
        let v: Self = serde_json::from_slice(&Self::digest(root, digest)?)?;
        ensure!(
            v.format == "mags-quick-compile-v1"
                && v.editor == EDITOR
                && v.branch == "main"
                && v.checked > 0
                && v.stage == "Compile"
                && v.result == "Passed"
                && [&v.seed, &v.producer, &v.proof, &v.log]
                    .iter()
                    .all(|s| hex(s, 64))
                && [&v.tree, &v.failed, &v.diff.base, &v.diff.head]
                    .iter()
                    .all(|s| hex(s, 40))
                && v.diff.head != v.diff.base
                && v.failed != v.diff.head
                && v.failed != v.diff.base
                && v.diff.files.len() == 1
                && v.diff.insertions == 1
                && v.diff.deletions == 1
        );
        let f = &v.diff.files[0];
        ensure!(
            f.kind == FileKind::CSharp
                && f.status == "modified"
                && f.path == SOURCE
                && f.old_path.is_none()
                && !f.binary
                && !f.lfs
                && !f.truncated
                && f.yaml.is_none()
                && f.old_oid.as_deref() == Some(BEFORE)
                && f.new_oid.as_deref() == Some(AFTER)
                && f.old_size == Some(11)
                && f.new_size == Some(54)
                && f.insertions == 1
                && f.deletions == 1
                && f.hunks.len() == 1
        );
        let h = &f.hunks[0];
        ensure!(
            h.header.is_empty()
                && h.lines.len() == 2
                && (h.old_start, h.new_start, h.old_lines, h.new_lines) == (1, 1, 1, 1)
                && h.lines[0].kind == LineKind::Removed
                && h.lines[0].text == "class A {}"
                && h.lines[1].kind == LineKind::Added
                && h.lines[1].text == "public static class A { public const int Speed = 7; }"
                && h.lines.iter().all(|line| line.spans.is_empty()
                    || line
                        .spans
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<String>()
                        == line.text)
        );
        Ok(v)
    }
}

pub(in crate::app::diff_view) struct Archive {
    digest: String,
    checked: i64,
    run: CheckedRun,
    diff: Arc<ReviewDiff>,
    pub(super) hits: sample::Hits,
    pub(super) painted: sample::Labels,
}

impl Archive {
    pub(super) fn display(&self, review: &ReviewUi) -> Option<Display<'_>> {
        let (base, head) = review.range.as_ref()?;
        (review.target.is_none()
            && review.receipt_sample.is_none()
            && !review.can_revert
            && !review.retryable
            && !review.quick
            && base == &self.diff.base
            && head == &self.diff.head
            && matches!(&review.diff, Load::Ready(d) if Arc::ptr_eq(d,&self.diff)))
        .then_some(Display {
            base: &self.diff.base,
            head: &self.diff.head,
            checked_ms: self.checked,
            checks: std::slice::from_ref(&self.run),
        })
    }

    pub(in crate::app::diff_view) fn panel(
        &self,
        review: &ReviewUi,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Div {
        let Some(data) = self.display(review) else {
            return div();
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(BG))
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(chip("Archived check", MUTED))
                    .child(div().text_color(rgb(TEXT)).child(format!(
                        "main · {:.10}  ←  Candidate {:.10}",
                        data.base, data.head
                    )))
                    .child(badge_rows(data, review, cx)),
            )
            .when_some(expanded_rows(data, review, cx), |d, panel| d.child(panel))
    }
}

fn open(
    app: &mut StudioApp,
    packet: Packet,
    digest: &str,
    cx: &mut Context<StudioApp>,
) -> Result<()> {
    ensure!(app.diff_review.is_none());
    let diff = Arc::new(packet.diff);
    app.prepare_range_review(
        format!("archived-{}", diff.head),
        "Quick Edit compile archive".into(),
        diff.base.clone(),
        diff.head.clone(),
    );
    let review = app.diff_review.as_mut().context("No read-only review")?;
    review.generation = next_review_generation();
    review.diff = Load::Ready(diff.clone());
    review.archived_receipt = Some(Archive {
        digest: digest.to_owned(),
        checked: packet.checked,
        run: CheckedRun {
            stage: packet.stage,
            result: packet.result,
            editor_sha256: packet.editor,
            log_sha256: packet.log,
            results_sha256: None,
        },
        diff,
        hits: app.editor.lab_targets.clone(),
        painted: Default::default(),
    });
    cx.notify();
    Ok(())
}
