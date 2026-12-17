//! A selection is local UI state. Only a complete set for this exact
//! inspected revision may be sent to the draft builder.
#[derive(Default)]
pub(super) struct Selection {
    workflow: String,
    revision: String,
    files: Vec<Option<char>>,
}

impl Selection {
    pub(super) fn get(&self, workflow: &str, revision: &str, count: usize) -> &[Option<char>] {
        if self.workflow == workflow && self.revision == revision && self.files.len() == count {
            &self.files
        } else {
            &[]
        }
    }

    pub(super) fn choose(
        &mut self,
        workflow: &str,
        revision: &str,
        count: usize,
        index: usize,
        choice: char,
    ) {
        if !(1..=256).contains(&count) || index >= count || !matches!(choice, 'L' | 'T') {
            return;
        }
        if self.get(workflow, revision, count).is_empty() {
            *self = Self {
                workflow: workflow.to_owned(),
                revision: revision.to_owned(),
                files: vec![None; count],
            };
        }
        self.files[index] = Some(choice);
    }

    pub(super) fn request(&self, workflow: &str, revision: &str, count: usize) -> Option<String> {
        let files = self.get(workflow, revision, count);
        if files.is_empty() {
            return None;
        }
        files.iter().copied().collect()
    }
}

#[test]
fn choices_cannot_follow_a_different_workflow_or_comparison() {
    let mut picker = Selection::default();
    picker.choose("alpha", "first", 2, 1, 'T');
    assert_eq!(picker.request("alpha", "first", 2), None);
    picker.choose("alpha", "first", 2, 0, 'L');
    assert_eq!(picker.request("alpha", "first", 2).as_deref(), Some("LT"));
    assert_eq!(picker.request("beta", "first", 2), None);
    assert_eq!(picker.request("alpha", "second", 2), None);
    assert_eq!(picker.request("alpha", "first", 1), None);
    picker.choose("alpha", "second", 2, 1, 'T');
    picker.choose("alpha", "second", 2, 0, 'X');
    picker.choose("alpha", "second", 2, 2, 'T');
    assert_eq!(picker.request("alpha", "second", 2), None);
    assert_eq!(picker.request("alpha", "first", 2), None);
}
