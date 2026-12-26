//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer.

use crate::facts::Trees;
use std::path::Path;
use std::sync::OnceLock;

/// Set once at the start, when facts are kept.
pub static TREES: OnceLock<Trees> = OnceLock::new();

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it.
pub fn calls(file: &Path, first: usize, last: usize) -> Option<String> {
    match TREES.get()?.of(file) {
        Ok(facts) => facts?.answer(file, first, last),
        Err(error) => Some(format!("callers and callees are not known: {error:#}")),
    }
}
