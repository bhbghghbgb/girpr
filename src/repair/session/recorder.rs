//! The verified-row recorder: the rels whose whole-file gate passed in this
//! run, held with the subsystem that proved each one and the stat snapshot
//! taken when its gate passed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use girpr_fast_resume::VerifiedRec;

use super::{GateSnapshot, gate_snapshot_for};
use crate::util;

/// One verified path as loaded from the record's `files` table.
///
/// The stat guard re-stats each row against the file on disk and the plan
/// phase folds the survivors into the plan as skips; the rows themselves are
/// carried unchanged from the one snapshot taken in [`super::prepare`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedFile {
    pub rel: String,
    pub rec: VerifiedRec,
    /// The subsystem key of the manifest that proved this row, carried from
    /// the record so a later store can preserve provenance for untouched rows.
    pub subsystem: String,
}

/// The outcome of one file's gate, reduced to what the recorder may keep.
///
/// Only `Skipped` and `Repaired` passed a whole-file gate in this session; a
/// dry run wrote nothing, a stop and a failure did not verify anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecorderOutcome {
    Skipped,
    Repaired,
    DryRun,
    Stopped,
    Failed,
}

impl RecorderOutcome {
    fn passed(self) -> bool {
        matches!(self, Self::Skipped | Self::Repaired)
    }
}

/// The recorder handle carried from the plan phase through every file task.
///
/// `None` on an unflagged run: noting an outcome is then a no-op and costs no
/// lock, so an unflagged run behaves exactly as before.
pub(crate) type Recorder = Arc<Mutex<SessionRecorder>>;

/// One gated rel held by the recorder: its provenance subsystem and the
/// stat snapshot taken when its gate passed.
///
/// The snapshot is what [`super::store`] re-checks before writing the row. Holding
/// only the path would let the store record whatever the file happens to be
/// when the store finally stats it — bytes this run never gated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecordedGate {
    pub(super) subsystem: String,
    pub(super) snapshot: GateSnapshot,
}

/// Install-relative paths whose whole-file gate passed in this session, paired
/// with the subsystem key of the manifest that proved each one and the stat
/// snapshot taken at the gate.
///
/// A row is a claim of verified bytes, so only [`RecorderOutcome::Skipped`] and
/// [`RecorderOutcome::Repaired`] are accepted, and only with a snapshot: a
/// gate whose file cannot be snapshotted (missing, non-regular, unknown
/// mtime) earns no row. The map dedupes: one rel earns one row no matter how
/// many attempts proved it, and the latest gate's snapshot wins.
///
/// The recorder is built with the plan-phase owners map. A rel that has no
/// owner is **skipped**, never stored with a guessed subsystem: that costs one
/// extra verification next time, which is always safer than attributing a row
/// to the wrong manifest. The call sites pass a rel, an outcome and the
/// snapshot taken just after the gate; provenance is resolved here.
#[derive(Debug, Default)]
pub struct SessionRecorder {
    pub(super) rels: HashMap<String, RecordedGate>,
    owners: HashMap<String, String>,
}

impl SessionRecorder {
    /// Build a recorder that may only record rels present in `owners`.
    pub fn new(owners: HashMap<String, String>) -> Self {
        Self {
            rels: HashMap::new(),
            owners,
        }
    }

    /// Add `rel` only when its gate passed, the plan proved its owner *and*
    /// the gated file was snapshotted; every other outcome, every unowned
    /// rel and every snapshot-less gate is skipped.
    pub fn note(
        &mut self,
        rel: impl Into<String>,
        outcome: RecorderOutcome,
        snapshot: Option<GateSnapshot>,
    ) {
        if !outcome.passed() {
            return;
        }
        let Some(snapshot) = snapshot else {
            return;
        };
        let rel = rel.into();
        let Some(subsystem) = self.owners.get(&rel).cloned() else {
            return;
        };
        self.rels.insert(
            rel,
            RecordedGate {
                subsystem,
                snapshot,
            },
        );
    }
}

/// Fold one task outcome into the recorder, if this run has one.
pub(crate) fn note_outcome(
    recorder: Option<&Recorder>,
    rel: &str,
    outcome: RecorderOutcome,
    snapshot: Option<GateSnapshot>,
) {
    if let Some(recorder) = recorder {
        // A poisoned lock must not fail a run: a recovered guard only ever
        // holds successful rels.
        let mut guard = recorder.lock().unwrap_or_else(|e| e.into_inner());
        guard.note(rel, outcome, snapshot);
    }
}

/// Snapshot a passed gate and fold its outcome into the recorder.
///
/// The snapshot is taken now, while the file is still the one the gate just
/// proved: the store re-checks this snapshot instead of recording whatever
/// the path holds when it gets there. Only a passed gate earns a snapshot,
/// and an unflagged run (no recorder) pays no stat for this.
pub(crate) fn note_gated_outcome(
    recorder: Option<&Recorder>,
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    rel: &str,
    outcome: RecorderOutcome,
) {
    let snapshot = match outcome {
        RecorderOutcome::Skipped | RecorderOutcome::Repaired if recorder.is_some() => {
            gate_snapshot_for(game_dir, root, rel)
        }
        _ => None,
    };
    note_outcome(recorder, rel, outcome, snapshot);
}

#[cfg(test)]
mod tests {
    use super::super::gate_snapshot_at;
    use super::super::tests::{dummy_snapshot, owners, recorder, write_stamped};
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// The recorder row one owned gate with [`dummy_snapshot`] earns.
    fn dummy_gate() -> RecordedGate {
        RecordedGate {
            subsystem: "chunk:en-us".to_owned(),
            snapshot: dummy_snapshot(),
        }
    }

    #[test]
    fn recorder_keeps_only_owned_gates_that_passed() {
        let mut rec = SessionRecorder::new(owners(&["skipped.dat", "repaired.dat"]));
        rec.note(
            "skipped.dat",
            RecorderOutcome::Skipped,
            Some(dummy_snapshot()),
        );
        rec.note(
            "repaired.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        rec.note("dry.dat", RecorderOutcome::DryRun, Some(dummy_snapshot()));
        rec.note(
            "stopped.dat",
            RecorderOutcome::Stopped,
            Some(dummy_snapshot()),
        );
        rec.note(
            "failed.dat",
            RecorderOutcome::Failed,
            Some(dummy_snapshot()),
        );
        // One rel earns one row even when proved twice.
        rec.note(
            "repaired.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        // A gate whose file could not be snapshotted earns no row either.
        rec.note("skipped.dat", RecorderOutcome::Skipped, None);
        assert_eq!(
            rec.rels,
            HashMap::from([
                ("skipped.dat".to_owned(), dummy_gate()),
                ("repaired.dat".to_owned(), dummy_gate()),
            ])
        );
    }

    /// An unowned rel is skipped, never stored with a guessed subsystem: one
    /// extra verification next time is safer than a misattributed row.
    #[test]
    fn recorder_skips_unowned_rels() {
        let mut rec = SessionRecorder::new(owners(&["owned.dat"]));
        rec.note(
            "unowned.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        rec.note(
            "owned.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        assert_eq!(
            rec.rels,
            HashMap::from([("owned.dat".to_owned(), dummy_gate())])
        );
    }

    #[test]
    fn note_outcome_without_a_recorder_is_a_noop() {
        let none: Option<Recorder> = None;
        note_outcome(
            none.as_ref(),
            "a.dat",
            RecorderOutcome::Repaired,
            Some(dummy_snapshot()),
        );
        assert!(none.is_none());

        let recorder = recorder(&["b.dat"]);
        let some = Some(Arc::clone(&recorder));
        note_outcome(
            some.as_ref(),
            "b.dat",
            RecorderOutcome::Skipped,
            Some(dummy_snapshot()),
        );
        note_outcome(
            some.as_ref(),
            "unowned.dat",
            RecorderOutcome::DryRun,
            Some(dummy_snapshot()),
        );
        assert_eq!(
            recorder.lock().unwrap().rels,
            HashMap::from([("b.dat".to_owned(), dummy_gate())])
        );
    }

    #[test]
    fn note_gated_outcome_snapshots_a_passed_gate_for_the_recorder() {
        let scratch = girpr_tempdir::TempDir::new("girpr_session", "gated_outcome");
        let game_dir = scratch.as_ref().to_path_buf();
        let path = write_stamped(&game_dir, "a.dat", b"abcd", 1_700_000_000, 0);
        write_stamped(&game_dir, "b.dat", b"wxyz", 1_700_000_000, 0);
        let recorder = recorder(&["a.dat", "b.dat"]);

        note_gated_outcome(
            Some(&recorder),
            &game_dir,
            None,
            "a.dat",
            RecorderOutcome::Repaired,
        );
        // A gate that did not pass verifies nothing: no row, even though the
        // file on disk could be snapshotted.
        note_gated_outcome(
            Some(&recorder),
            &game_dir,
            None,
            "b.dat",
            RecorderOutcome::DryRun,
        );
        // No recorder: no stat is owed and nothing is recorded, not even for
        // a rel with no file behind it.
        note_gated_outcome(
            None,
            &game_dir,
            None,
            "missing.dat",
            RecorderOutcome::Skipped,
        );

        let guard = recorder.lock().unwrap();
        assert_eq!(guard.rels.len(), 1, "only the passed gate earns a row");
        let gate = &guard.rels["a.dat"];
        assert_eq!(gate.subsystem, "chunk:en-us");
        assert_eq!(
            gate.snapshot,
            gate_snapshot_at(&path).expect("the gated file snapshots cleanly")
        );
    }
}
