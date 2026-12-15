//! Show the persisted decision separately from the bytes visible today.
//! History for legacy/phone rows can be valid without a desktop Git receipt.
use super::*;
use std::collections::HashMap;
use studio_core::db::Db;
use studio_core::review::ImportFailure;

type Saved = HashMap<i64, ImportReceipt>;
pub(super) const UNKNOWN: &str = "Decision unconfirmed. Refresh history before retrying.";

pub(super) fn message(error: &anyhow::Error) -> String {
    error
        .downcast_ref::<ImportFailure>()
        .map(ToString::to_string)
        .unwrap_or_else(|| UNKNOWN.to_owned())
}

pub(super) fn read(db: Option<&Db>, rows: &[ReviewItem]) -> Saved {
    let Some(db) = db else { return Saved::new() };
    rows.iter()
        .filter_map(|r| {
            let receipt = ImportReceipt::read(db, r).ok()??;
            Some((r.id, receipt))
        })
        .collect()
}

impl Browser {
    pub(super) fn latest_receipt(&self) -> Option<(&Item, &ImportReceipt)> {
        let receipt = self
            .latest_import
            .and_then(|id| self.receipts.get(&id))
            .or_else(|| self.receipts.values().max_by_key(|r| (r.recorded_ms, r.id)))?;
        let item = self.files.iter().find(|it| {
            it.id() == Some(receipt.id)
                && it
                    .review
                    .as_ref()
                    .is_some_and(|row| row.status == ReviewStatus::Imported)
        })?;
        Some((item, receipt))
    }
}

pub(super) fn shortcut(it: &Item, receipt: &ImportReceipt) -> gpui::Stateful<Div> {
    col()
        .id("open-import-receipt")
        .flex_none()
        .px_2()
        .py_2()
        .gap_1()
        .bg(rgb(0x1b3337))
        .cursor_pointer()
        .hover(|d| d.bg(rgb(0x274650)))
        .child(
            row()
                .child(div().text_color(rgb(OK)).child("Last import"))
                .child(div().flex_1())
                .child(label(receipt.commit.chars().take(8).collect::<String>())),
        )
        .child(div().truncate().child(format!("›  {}", it.name())))
}

pub(super) fn details(
    receipt: &ImportReceipt,
    loaded: Option<&Loaded>,
    cx: &mut Context<StudioApp>,
) -> Div {
    let commit = receipt.commit.clone();
    let short = |s: &str| s.chars().take(10).collect::<String>();
    col()
        .flex_none()
        .p_2()
        .gap_1()
        .rounded_md()
        .bg(rgb(0x202e3d))
        .child(
            row()
                .child(div().text_color(rgb(0x9ec9ff)).child("Import receipt"))
                .child(div().flex_1())
                .child(label(format!("#{}  ·  r{}", receipt.id, receipt.revision))),
        )
        .child(div().truncate().child(receipt.branch.clone()))
        .child(format!(
            "{}  →  {}",
            short(&receipt.parent),
            short(&receipt.commit)
        ))
        .child(label(format!(
            "{} files  ·  {} replaced",
            receipt.files, receipt.replaced
        )))
        .child(match loaded {
            Some(l) if l.sha == receipt.sha256 => div()
                .text_color(rgb(OK))
                .child("Primary file matches receipt"),
            Some(_) => div()
                .text_color(rgb(WARN))
                .child("Primary file has changed"),
            None => label("Current file unverified"),
        })
        .child(row().child(
            tool("copy-receipt", "Copy commit SHA", false).on_click(cx.listener(
                move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(commit.clone()));
                },
            )),
        ))
}

// The native input lab consumes only an exported snapshot from a new local
// test repository. No commands, database writes or decisions occur in GPUI.
#[cfg(debug_assertions)]
pub(super) fn fixture(root: &Path) -> Result<(Vec<ReviewItem>, Saved)> {
    let file = root.join(".mags-receipt.json");
    ensure!(
        root.join(".mags-disposable").is_file()
            && !root.join("ProjectSettings").exists()
            && file.symlink_metadata()?.is_file()
            && file.metadata()?.len() < 65536,
        "Not a receipt lab"
    );
    let (row, receipt): (ReviewItem, ImportReceipt) =
        serde_json::from_slice(&std::fs::read(file)?)?;
    ensure!(
        row.worktree.canonicalize()? == root
            && row.status == ReviewStatus::Imported
            && receipt.matches(&row),
        "Invalid receipt fixture"
    );
    let pending = review_fixture(root)?;
    ensure!(row.id != pending.id, "Duplicate fixture");
    Ok((vec![pending, row], HashMap::from([(receipt.id, receipt)])))
}
