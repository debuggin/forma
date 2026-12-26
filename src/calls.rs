//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::facts::Facts;
use std::path::Path;
use std::sync::OnceLock;

/// Set once at the start, when facts are kept for the tree.
pub static FACTS: OnceLock<Facts> = OnceLock::new();

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it.
pub fn calls(file: &Path, first: usize, last: usize) -> Option<String> {
    FACTS.get()?.answer(file, first, last)
}
