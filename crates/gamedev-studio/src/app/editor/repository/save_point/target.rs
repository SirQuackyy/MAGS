//! Routes and paths are not proof that this is still the same open Studio.
use std::sync::{Arc, Weak};

pub(super) struct Target<T>(Weak<T>);
impl<T> Target<T> {
    pub(super) fn new(owner: &Arc<T>) -> Self {
        Self(Arc::downgrade(owner))
    }
    pub(super) fn matches(&self, published: Option<&Arc<T>>, active: Option<&Arc<T>>) -> bool {
        published
            .zip(active)
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b) && self.0.ptr_eq(&Arc::downgrade(a)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_of_delayed_project_activation_must_match_the_preview() {
        let a = Arc::new("Pier");
        let b = Arc::new("Pier");
        let review = Target::new(&a);
        assert!(review.matches(Some(&a), Some(&a)));
        assert!(!review.matches(Some(&a), Some(&b)));
        assert!(!review.matches(Some(&b), Some(&a)));
        assert!(!review.matches(Some(&b), Some(&b)));
        assert!(!review.matches(Some(&a), None));
        assert!(!review.matches(None, Some(&a)));
        assert!(!review.matches(None, None));
    }

    #[test]
    fn review_does_not_retain_a_closed_project_or_follow_a_reopen() {
        let a = Arc::new("Pier");
        let review = Target::new(&a);
        assert_eq!(Arc::strong_count(&a), 1);
        drop(a);
        let reopened = Arc::new("Pier");
        assert!(!review.matches(Some(&reopened), Some(&reopened)));
    }
}
