//! Texts that many trees have, as the paths and states of their files and the names in them. Each is in memory once, for as
//! long as somebody has it.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

static KNOWN: Mutex<Option<HashSet<Arc<str>>>> = Mutex::new(None);

fn known() -> MutexGuard<'static, Option<HashSet<Arc<str>>>> {
    KNOWN.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// This text as all others have it.
pub(super) fn shared(text: &str) -> Arc<str> {
    let mut known = known();
    let known = known.get_or_insert_default();
    if let Some(same) = known.get(text) {
        return same.clone();
    }
    let new: Arc<str> = text.into();
    known.insert(new.clone());
    new
}

/// Forgets those that nobody has any more.
pub(super) fn tidy() {
    if let Some(known) = &mut *known() {
        known.retain(|text| Arc::strong_count(text) > 1);
        known.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_there_once_and_only_while_somebody_has_it() {
        let (one, other) = (shared("src/a text of this test"), shared("src/a text of this test"));
        assert!(Arc::ptr_eq(&one, &other));
        let last = Arc::downgrade(&one);
        drop((one, other));
        tidy();
        assert_eq!(last.strong_count(), 0);
    }
}
