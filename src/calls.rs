//! Who calls a function and what it calls, as the compilers know it. This is the one place where it comes into an
//! answer; until the readers of the languages have written their facts, there are none.

use std::path::Path;

/// The lines on the callers and callees of the function that stands in these lines of a file, or nothing when no
/// compiler has told of it.
pub fn calls(_file: &Path, _first: usize, _last: usize) -> Option<String> {
    None
}
