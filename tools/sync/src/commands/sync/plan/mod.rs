//! Turning the src/dst diff into a concrete work list.
//!
//! [`build_plan`] is pure — it only reads the two effective maps — which is
//! what makes `--dry-run` trustworthy: the plan it prints is byte-for-byte the
//! plan a real run would execute.
//!
//! The work is split across focused submodules:
//!
//! - [`build`] — the [`Plan`] work list and [`build_plan`], pure over the maps
//! - [`link`] — link storage, alias resolution, and the on-disk/dst spellings
//! - [`safety`] — the plan-time guards (`ensure_*_safe`, `spare_link_storage`)
//! - [`records`] — the [`records::Summary`], [`dry_run_records`] and
//!   [`summary_record`]
//!
//! Callers keep one `plan::*` surface: the `pub(super)` names are re-exported
//! here from the focused submodules, so the work list, link spellings,
//! plan-time guards and report records each stay in their own file.

mod build;
mod link;
mod records;
mod safety;

#[cfg(test)]
mod tests;

pub(super) use self::build::{DirPrefixes, Plan, build_plan};
// The copy item and the bucket that caused it. The apply phase's own case
// names them, and they are part of the `plan::*` surface this split
// preserves, so the re-export stays.
#[allow(unused_imports)]
pub(super) use self::build::{CopyBecause, CopyItem};
pub(super) use self::records::{dry_run_records, summary_record};
pub(super) use self::safety::{
    SystemProbes, ensure_dirs_applicable, ensure_hard_linked_targets_safe, ensure_link_safe,
    ensure_mkdir_targets_free, spare_link_storage,
};
