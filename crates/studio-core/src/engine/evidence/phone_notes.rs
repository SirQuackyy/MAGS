//! Bind the approval to the exact private journal snapshot. Only a digest
//! leaves the Mac. Never stage extra bullets from the working tree.
use super::*;

fn binding(notes: &[journals::Append]) -> Result<Option<String>> {
    if notes.is_empty() {
        return Ok(None);
    }
    Ok(Some(planning::digest(&("preserve-local-notes-v1", notes))?))
}

pub(in crate::engine) fn snapshot(root: &Path, from: Oid, to: Oid) -> Result<Option<String>> {
    binding(&journals::plan(root, from, to)?)
}

pub(in crate::engine) fn publish(
    root: &Path,
    old: &str,
    new: &str,
    expected: &Option<String>,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let notes = prepare_checkout(root, old, new, true)?;
    ensure!(&binding(&notes)? == expected, "The local notes changed");
    recheck()?;
    install(root, old, new, &notes, false)
}

// An interrupted publisher may have advanced the index before the ref.
// Verify the same strict additive rule, including the already-installed
// suffix. Leave the live journal alone while restoring the base index.
#[derive(Default)]
pub(in crate::engine) struct Recovery(Vec<journals::Append>);

impl Recovery {
    pub(in crate::engine) fn preserve(
        &mut self,
        root: &Path,
        from: Oid,
        to: Oid,
        name: &str,
    ) -> Result<()> {
        let note = journals::read_append(root, from, to, name)
            .context("A checked file has local edits")?;
        ensure!(note.suffix.is_empty(), "Incomplete journal checkout");
        self.0.push(note);
        Ok(())
    }

    pub(in crate::engine) fn rollback(self, root: &Path, new: &str, old: &str) -> Result<()> {
        install(root, new, old, &self.0, true)
    }
}
