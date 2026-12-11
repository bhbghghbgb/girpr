//! Thin shim over `girsync-test-support`.
//!
//! The option/cache/planner fixtures and the in-process CLI runner used to be
//! re-exported here with the runner glue inlined, which compiled that glue into
//! every girsync integration binary. The glue now lives in the support library
//! alongside the fixtures; each integration root declares this module once at
//! its crate root and its case files reach it as `crate::common`, so the shim
//! compiles once per grouped binary rather than once per case file.

pub use girsync_test_support::*;
// `#[macro_export]` macros live at the defining crate's root, so re-export them
// explicitly as well. Most test binaries in this suite use neither, hence the
// allow. The fixtures crate re-exports them from `girpr-tempdir`, where they are
// still defined.
#[allow(unused_imports)]
pub use girsync_test_support::{skip_if_case_insensitive, skip_if_no_link};
