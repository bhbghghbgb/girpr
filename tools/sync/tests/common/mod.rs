//! Thin shim over `girsync-test-support`.
//!
//! The fixtures and the in-process CLI runner live in the support library.
//! Each integration root declares this module once at its crate root and its
//! case files reach it as `crate::common`, so the shim compiles once per
//! grouped binary rather than once per case file.

pub use girsync_test_support::*;
// `#[macro_export]` macros live at the defining crate's root, so re-export them
// explicitly as well. Most test binaries in this suite use neither, hence the
// allow. The fixtures crate re-exports them from `girpr-tempdir`, where they are
// still defined.
#[allow(unused_imports)]
pub use girsync_test_support::{skip_if_case_insensitive, skip_if_no_link};
