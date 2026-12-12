//! Scoring, variant classes, and budget admission.
//!
//! **M5.** The ranking key is `total_cost` — old bytes *plus* new bytes — and
//! not `patch_bytes`, because the old file must be materialized in full for the
//! fixture to be real. That choice is what puts a 1.83 MB DLL ahead of its own
//! 274 KB patch size, and it is the difference between a cheap artifact and a
//! dishonest one.
//!
//! ## The selection pool
//!
//! `game` ∪ the selected audio fields. Every field's manifest is scored and
//! diffed, not just `game`, and ranking prefers `game` on a cost tie — so a
//! voice pack is reached only when no game file could satisfy the class, and the
//! reason a capture came from where it did is recorded either way.
//!
//! ## Admission, in three phases
//!
//! 1. **Wants.** For each class in [`Class::REQUIRED_ORDER`], take up to
//!    `--per-class` cheapest candidates that are not already captured. Stop
//!    early if something already captured satisfies the class — that is
//!    `covered_by`, and it is why the exclusion set exists.
//! 2. **Budget.** Sort the wants by cost and admit what fits; the rest are
//!    `over_budget`, recorded rather than dropped.
//! 3. **Matrix.** One row per class: captured, covered by another capture,
//!    over budget, or genuinely unavailable. Never simply absent.

pub mod budget;
pub mod classes;
pub mod decide;
pub mod require;

use girpr_chunk_cost::nonneg;
use serde::Serialize;

use std::collections::BTreeMap;

use crate::manifest::diff::{FieldDiff, PathScore, State, by_cost, field_rank};

pub use budget::{Budget, Fate};
pub use classes::{Class, Shape};

/// One path the matrix could capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The `matching_field` the path came from.
    pub field: String,
    /// The manifest-relative path.
    pub path: String,
    /// Common / one-sided.
    pub state: State,
    /// `old_bytes + new_bytes`. Zero for a one-sided path, whose budget charge
    /// comes from [`SizedCandidate`]'s `size` / `download_bytes` — see
    /// [`SizedCandidate::budget_cost`].
    pub total_cost: u64,
    /// `Σ compressed_size` a patch would fetch. Zero for a one-sided path.
    pub patch_bytes: u64,
    /// The numbers the predicates read.
    pub shape: Shape,
    /// Every class this path satisfies.
    pub classes: Vec<Class>,
}

impl Candidate {
    /// Whether this candidate satisfies `class`.
    pub fn satisfies(&self, class: Class) -> bool {
        class.matches(self.shape)
    }

    /// The primary class it was picked for, spelled `<class>` or `<class>+<n>`.
    pub fn capture_id(&self, primary: Class, nth: usize) -> String {
        if nth == 0 {
            primary.id().to_string()
        } else {
            format!("{}+{nth}", primary.id())
        }
    }
}

/// A candidate plus the numbers its one-sided rows are charged for.
///
/// A pair rather than fields on [`Candidate`], because these numbers are only
/// consulted when the row is one-sided — and a `Candidate` carrying a `size` it
/// ignores nine times out of ten is a field someone will eventually read on a
/// common path and trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizedCandidate {
    /// The candidate.
    pub candidate: Candidate,
    /// The file's declared size on whichever side exists.
    ///
    /// The budget charge for a `removed` path: the bytes it occupies in `game/`.
    pub size: u64,
    /// `Σ compressed_size` over an `added` path's chunks: the bytes a fetch must
    /// download, and its budget charge. Zero for a common or removed path,
    /// which are charged by `total_cost` / `size`.
    pub download_bytes: u64,
}

impl SizedCandidate {
    /// What this capture costs against `--max-download-bytes`.
    ///
    /// The exact rule, by state:
    ///
    /// - a **common** path (identical / changed) charges `total_cost` — the
    ///   compressed bytes of both sides, because the old file must be
    ///   materialized in full for the fixture to be real;
    /// - an **`added`** path charges `download_bytes` — the compressed bytes a
    ///   fetch must download, since the whole new file has to be fetched;
    /// - a **`removed`** path charges `size` — the bytes it occupies in `game/`,
    ///   which is what admitting its removal frees.
    ///
    /// Charging `total_cost` to a one-sided path would make `removed` free and
    /// `added` cost nothing, which is backwards; charging `added` its declared
    /// `size` overstates the bytes on the wire, which is not what the flag
    /// measures.
    pub fn budget_cost(&self) -> u64 {
        match self.candidate.state {
            State::Added => self.download_bytes,
            State::Removed => self.size,
            _ => self.candidate.total_cost,
        }
    }
}

/// Why a class was not captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatrixStatus {
    /// A capture of its own exists for it.
    Captured,
    /// A capture taken for another class also satisfies it.
    CoveredBy,
    /// A candidate existed but did not fit the budget.
    OverBudget,
    /// No path in the pool satisfies it.
    Unavailable,
}

impl MatrixStatus {
    /// The wire spelling, as `MANIFEST.json → matrix[].status` records it.
    ///
    /// **Not** `format!("{:?}", self).to_lowercase()`, which is what this used
    /// to do and which produced `coveredby` and `overbudget`. Those are not the
    /// spellings A17 checks for and the schema doc writes, so a bundle in which
    /// one class was covered by another wrote a status its own A17 row rejected -
    /// and the run still exited `0`, because the only test that could have seen
    /// it compared against the same wrong string. `Class::id()` is the model: a
    /// variant has one spelling and it is written down here.
    pub const fn id(self) -> &'static str {
        match self {
            MatrixStatus::Captured => "captured",
            MatrixStatus::CoveredBy => "covered_by",
            MatrixStatus::OverBudget => "over_budget",
            MatrixStatus::Unavailable => "unavailable",
        }
    }

    /// Parse a wire spelling back into a status — the inverse of
    /// [`MatrixStatus::id`].
    ///
    /// This is the one place the matrix's text vocabulary is written down.
    /// `id()` spells each variant out and `parse` reads those same four strings
    /// back, so a reader of `MANIFEST.json` and A17's checker cannot drift
    /// apart: `coveredby` and `overbudget` are rejected, not silently accepted.
    /// If a fifth state is added later, only `select` changes — add its variant,
    /// its `id()` spelling and its `parse` arm here, and both the writer and
    /// every consumer (including `ok_status`) follow.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "captured" => Some(MatrixStatus::Captured),
            "covered_by" => Some(MatrixStatus::CoveredBy),
            "over_budget" => Some(MatrixStatus::OverBudget),
            "unavailable" => Some(MatrixStatus::Unavailable),
            _ => None,
        }
    }

    /// Whether A17 accepts this state.
    ///
    /// **All four.** A17 is about the matrix being *complete*: every class has
    /// a row and every row says what happened. `over_budget` is one of those
    /// answers — "a candidate existed and this run's budget would not pay for
    /// it" — and excluding it would make a class the budget refused end the run
    /// with exit `3`, while `--require-class` — the flag that says "the caller
    /// wanted this class" — is the only thing that turns an unmet class into a
    /// failed run. A17 must not do `--require-class`'s job for a class nobody
    /// required.
    ///
    /// The requirement is still enforced: [`MatrixRow::is_satisfied`] excludes
    /// `over_budget`, so `--require-class` still refuses with exit `4`.
    pub const fn is_acceptable(self) -> bool {
        matches!(
            self,
            MatrixStatus::Captured
                | MatrixStatus::CoveredBy
                | MatrixStatus::OverBudget
                | MatrixStatus::Unavailable
        )
    }
}

impl std::fmt::Display for MatrixStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

#[cfg(test)]
mod status_tests {
    use super::MatrixStatus::{self, *};

    /// The spellings are what `MANIFEST.json`, A17 and the schema doc all agree
    /// on, and they are **not** the lowercased Rust variant names.
    #[test]
    fn every_status_has_the_spelling_the_schema_documents() {
        assert_eq!(Captured.id(), "captured");
        assert_eq!(CoveredBy.id(), "covered_by");
        assert_eq!(OverBudget.id(), "over_budget");
        assert_eq!(Unavailable.id(), "unavailable");
        // The bug this replaced: `format!("{:?}", s).to_lowercase()`. It happens to be
        // right for the single-word variants, which is exactly why it survived -
        // two of the four agreed by coincidence and the two that mattered did not.
        assert_eq!(format!("{:?}", CoveredBy).to_lowercase(), "coveredby");
        assert_eq!(format!("{:?}", OverBudget).to_lowercase(), "overbudget");
        assert_ne!(CoveredBy.id(), "coveredby");
        assert_ne!(OverBudget.id(), "overbudget");
    }

    /// `Display` and `id()` cannot drift, because one calls the other.
    #[test]
    fn display_is_the_id() {
        for s in [Captured, CoveredBy, OverBudget, Unavailable] {
            assert_eq!(s.to_string(), s.id());
        }
    }

    /// `parse` is the exact inverse of `id()`: every variant's wire spelling
    /// reads back to the same variant.
    #[test]
    fn parse_round_trips_every_id() {
        for s in [Captured, CoveredBy, OverBudget, Unavailable] {
            assert_eq!(MatrixStatus::parse(s.id()), Some(s), "{s:?}");
        }
    }

    /// The wire vocabulary is exact: the old lowercased-variant spellings, an
    /// empty string and a differently-cased one are all rejected.
    #[test]
    fn parse_rejects_spellings_outside_the_vocabulary() {
        assert_eq!(MatrixStatus::parse("coveredby"), None);
        assert_eq!(MatrixStatus::parse("overbudget"), None);
        assert_eq!(MatrixStatus::parse(""), None);
        assert_eq!(MatrixStatus::parse("CAPTURED"), None);
    }

    /// An unrecognized status is rejected by both halves of the shared rule:
    /// the model cannot parse it and A17's checker will not call it okay.
    #[test]
    fn an_unknown_status_is_rejected_by_both_definitions() {
        for s in ["coveredby", "", "CAPTURED", "something else"] {
            assert_eq!(MatrixStatus::parse(s), None, "parse: {s:?}");
            assert!(
                !crate::emit::selfcheck::MatrixRow::ok_status(s),
                "ok_status: {s:?}"
            );
        }
    }

    /// A17 accepts all four states.
    #[test]
    fn every_state_is_acceptable_to_a17() {
        assert!(Captured.is_acceptable());
        assert!(CoveredBy.is_acceptable());
        assert!(OverBudget.is_acceptable());
        assert!(Unavailable.is_acceptable());
    }

    /// The two spellings cannot disagree about what A17 accepts.
    #[test]
    fn the_selfcheck_and_the_status_agree_on_what_is_acceptable() {
        for s in [Captured, CoveredBy, OverBudget, Unavailable] {
            assert_eq!(
                s.is_acceptable(),
                crate::emit::selfcheck::MatrixRow::ok_status(s.id()),
                "{s:?}: `is_acceptable` and the selfcheck's `ok_status` disagree"
            );
        }
    }
}

/// One row of the matrix: what happened to one required class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatrixRow {
    /// The class.
    pub class: Class,
    /// What happened to it.
    pub status: MatrixStatus,
    /// The capture that answers it, when one does.
    pub capture_id: Option<String>,
    /// The capture it was covered by, when it was.
    pub covered_by: Option<String>,
    /// The path that answers it, when it does.
    pub path: Option<String>,
    /// Why it is not captured, when it is not.
    pub reason: Option<String>,
    /// How many candidates in the pool satisfied the class.
    pub candidates_considered: u64,
}

impl MatrixRow {
    /// A row for `class` before phase 3 has resolved which capture answers it.
    pub fn new(class: Class, status: MatrixStatus, considered: u64) -> Self {
        MatrixRow {
            class,
            status,
            capture_id: None,
            covered_by: None,
            path: None,
            reason: None,
            candidates_considered: considered,
        }
    }

    /// The row with its reason set.
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// Whether this class is answered, one way or another.
    ///
    /// `over_budget` does **not** count: the caller was told to take it and the
    /// tool could not, which is exactly what `--require-class` turns into exit 4.
    pub fn is_satisfied(&self) -> bool {
        matches!(
            self.status,
            MatrixStatus::Captured | MatrixStatus::CoveredBy
        )
    }

    /// The unmet ones, for the refusal message.
    pub fn unsatisfied(&self) -> bool {
        matches!(
            self.status,
            MatrixStatus::OverBudget | MatrixStatus::Unavailable
        )
    }
}

/// What a run decided to capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The captures, cheapest first.
    pub admitted: Vec<Admission>,
    /// Candidates that were wanted and not funded, with the cost that refused
    /// them.
    ///
    /// Kept rather than dropped because `--per-class N` routinely wants more
    /// than the ceiling can pay for, and "the second capture for `identical`
    /// would have cost 1 775 744 B" is the answer to a question someone will
    /// ask. A silent omission and a shortfall are the same bytes and very
    /// different findings.
    pub rejected: Vec<Rejection>,
    /// `--files` paths the manifests do not carry.
    ///
    /// Kept because a caller who names five files and gets one capture has
    /// otherwise no way to learn what happened to the other four. Not an error -
    /// the caller may be naming a file for a future version - but a silent
    /// omission and a refusal are the same bytes and very different findings, so
    /// the run reports the count and the names on stderr.
    pub forced_skipped: Vec<String>,
    /// `--files` paths the pool carries but which answer **no matrix class**.
    ///
    /// Separate from [`Selection::forced_skipped`] because the two are different
    /// facts: one path is absent from the manifests, the other is present and is
    /// a degenerate patch shape (a one-chunk file with no reuse, for example)
    /// that no class claims. Neither is a capture, and a caller who named the
    /// path needs to be told which one it was. Inventing a class for it would
    /// make the matrix claim something false.
    pub forced_unscored: Vec<String>,
    /// One row per required class, in admission order.
    pub matrix: Vec<MatrixRow>,
    /// Total charged against the budget.
    pub bytes_admitted: u64,
    /// The budget as it stood after admission.
    ///
    /// Carried rather than recomputed by the caller: phase 0 and phase 2 charge
    /// the same ledger, and [`Budget`] is copyable, so a caller holding its own
    /// value would still see `spent == 0` after a run that spent 882 940 B. The
    /// returned value is the one the admissions actually moved.
    pub budget: Budget,
}

/// A candidate the selection wanted and the budget would not fund.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejection {
    /// `<class>` or `<class>+<n>` — the id it *would* have taken, so a reader
    /// can see which ordinal in the `--per-class` sequence this is.
    pub capture_id: String,
    /// The class it was picked for.
    pub primary_class: Class,
    /// The path.
    pub path: String,
    /// The `matching_field` it came from.
    pub matching_field: String,
    /// Its state.
    pub state: State,
    /// What it would have charged.
    pub budget_cost: u64,
    /// Why it did not.
    pub reason: String,
}

impl Selection {
    /// The unmet classes, in matrix order.
    pub fn unmet(&self) -> Vec<Class> {
        self.matrix
            .iter()
            .filter(|r| r.unsatisfied())
            .map(|r| r.class)
            .collect()
    }

    /// The admitted paths, as a runner-up-free list.
    pub fn paths(&self) -> Vec<&str> {
        self.admitted.iter().map(|a| a.path.as_str()).collect()
    }
}

/// One captured file and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Admission {
    /// `<class>` or `<class>+<n>`.
    pub capture_id: String,
    /// The class it was picked for.
    pub primary_class: Class,
    /// The path.
    pub path: String,
    /// The `matching_field` it came from.
    pub matching_field: String,
    /// Its state.
    pub state: State,
    /// Every class it satisfies — usually one, sometimes more.
    pub also_satisfies: Vec<Class>,
    /// What it charged against the budget.
    pub budget_cost: u64,
    /// What a patch would fetch.
    pub patch_bytes: u64,
}

impl Admission {
    /// Whether this capture answers `class`.
    pub fn satisfies(&self, class: Class) -> bool {
        self.primary_class == class || self.also_satisfies.contains(&class)
    }
}

/// Build the candidate pool from every field's diff, cheapest first.
///
/// Pure over `&[FieldDiff]`: the ordering is the Scoring section's in `docs/gircap/spec.md` — `total_cost`, then the
/// field with `game` ranked first, then `moved` desc, then `reused` desc, then
/// `path` — and one-sided paths are placed by their own size.
pub fn candidates(diffs: &[FieldDiff]) -> Vec<SizedCandidate> {
    let mut out: Vec<SizedCandidate> = Vec::new();
    for f in diffs {
        for row in &f.rows {
            // A folder is a directory, not a file: the diff keeps its row so the
            // counts and sidecars stay truthful, but it has no patch cost and
            // must never become a file capture.
            if row.is_folder {
                continue;
            }
            let shape = match &row.score {
                Some(s) => Shape::from_row(row.state, s),
                None => match row.state {
                    State::Added => Shape::Added,
                    State::Removed => Shape::Removed,
                    // Unreachable: `diff` gives every common row a score.
                    _ => continue,
                },
            };
            out.push(SizedCandidate {
                candidate: Candidate {
                    field: f.field.clone(),
                    path: row.path.clone(),
                    state: row.state,
                    total_cost: row.score.as_ref().map(|s| s.total_cost).unwrap_or(0),
                    patch_bytes: row.score.as_ref().map(|s| s.patch_bytes).unwrap_or(0),
                    shape,
                    classes: Class::all_satisfied_by(shape),
                },
                size: nonneg(row.size),
                download_bytes: row.download_bytes.unwrap_or(0),
            });
        }
    }
    out.sort_by(cost_then_field_then_path);
    out
}

/// The pool indices that satisfy each class, **keyed by the class itself**.
///
/// One walk of the pool instead of one per class. The per-class lists are in
/// pool order — cheapest first — so a class's picks are read straight off its
/// list, and `considered` is the list's length.
///
/// Keyed rather than positionally indexed so a lookup cannot depend on the
/// class order used to build the table matching the order a caller walks. The
/// two orders are the same list today; keying keeps them from being load
/// bearing if one is ever reordered.
fn candidates_by_class(pool: &[SizedCandidate]) -> BTreeMap<Class, Vec<usize>> {
    let mut out: BTreeMap<Class, Vec<usize>> = Class::ALL
        .into_iter()
        .map(|class| (class, Vec::new()))
        .collect();
    for (i, c) in pool.iter().enumerate() {
        for (class, list) in &mut out {
            if c.candidate.satisfies(*class) {
                list.push(i);
            }
        }
    }
    out
}

/// Cheapest first, then the field with `game` ranked first, then by path.
///
/// **One definition, two call sites.** [`candidates`] sorts the pool with it and
/// [`select`] sorts `wants` with it, and those two orders must agree: a fate
/// list computed over one order and read at the positions of the other admitted
/// a 108 B candidate under a 100 B ceiling, exactly as the comment at the phase-2
/// sort records. The tie-break is part of the artifact, so it is spelled once.
fn cost_then_field_then_path(a: &SizedCandidate, b: &SizedCandidate) -> std::cmp::Ordering {
    a.budget_cost()
        .cmp(&b.budget_cost())
        .then_with(|| field_rank(&a.candidate.field).cmp(&field_rank(&b.candidate.field)))
        .then_with(|| a.candidate.path.cmp(&b.candidate.path))
}

/// The clause that ends both of the artifact's "the budget would not fund this"
/// sentences.
///
/// `Rejection.reason` and `MatrixRow.reason` are two *different* sentences and
/// both already appear in shipped bundles, so they cannot be unified without
/// being a band-3 change to two artifact-visible strings. What can be shared is
/// the part that would silently drift — the verb, the cost and the reason — and
/// that is what this is.
///
/// The subjects differ on purpose: a rejection names the candidate that was
/// refused, a matrix row names the cheapest candidate of a class, and a reader
/// looking at one of those rows is answering a different question.
///
/// **This string is only reachable when a budget is set.** The default capture is
/// unlimited, so the byte-diff harness cannot see it; the wording is pinned by
/// `tests/matrix.rs` instead.
fn unfunded(cost: u64) -> String {
    format!("costs {cost} B and the budget could not fund it")
}

/// How one class was answered, before the budget had its say.
///
/// The budget is what turns a plan into a fate, and the two are kept apart
/// because a `covered_by` row whose covering capture is refused has to become
/// `over_budget` — a decision about the *budget*, not about the class.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Coverage {
    /// The class has candidates of its own.
    Own,
    /// The class is answered by a capture that already exists.
    ByAdmission {
        /// The capture's id.
        capture_id: String,
        /// The path it captured.
        path: String,
    },
    /// The class is answered by a want of an earlier class, which the budget
    /// may yet refuse.
    ByWant {
        /// The index of the covering want.
        want: usize,
    },
    /// Nothing in the pool satisfies it.
    None,
}

/// One class's matrix row and how it was answered, before the budget's verdict.
///
/// A single value rather than two index-aligned vectors: the row and its
/// coverage are one fact, and phase 3 resolves them together.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRow {
    /// The row phase 3 fills in.
    row: MatrixRow,
    /// What answered the class in phase 1.
    cover: Coverage,
}

/// Run the three admission phases.
///
/// `forced` is what `--files` asked for: already-captured paths, which take
/// precedence over everything and are what produces `covered_by` for free.
pub fn select(
    pool: &[SizedCandidate],
    per_class: usize,
    mut budget: Budget,
    forced: &[String],
) -> Selection {
    // Phase 0 — forced captures, in the caller's order, each one noted with
    // every class it happens to answer.
    //
    // **One ledger, charged here.** The caller's `Budget` is copied into this
    // function and charged for every forced admission, then handed to phase 2
    // as-is. A separate local ledger and a per-path check against the unspent
    // caller budget admitted two 60 B paths under a 100 B ceiling, because each
    // one individually satisfied `0 + 60 <= 100`; the cumulative total is the
    // number the flag is about.
    let mut admitted: Vec<Admission> = Vec::new();
    let mut forced_skipped: Vec<String> = Vec::new();
    let mut forced_unscored: Vec<String> = Vec::new();
    let mut forced_rejected: Vec<Rejection> = Vec::new();
    // **One ordinal sequence per class, shared by every path that can produce
    // a capture id.** Phase 0 takes the first ordinals for forced paths, in the
    // caller's order; phase 1 continues the same sequence when it picks wants,
    // so a want can never claim an id a forced path already took. A forced path
    // refused by the budget keeps its ordinal anyway — its rejection record
    // still names the id that path would have written — and that is exactly the
    // id a cheaper pick of the same class must not reuse. Assigning here, rather
    // than at admission, is what lets the rejection record carry that id.
    //
    // Two distinct paths that both answer `added` cannot both be `added`: the
    // second `patchmaps/added.json` would replace the first while the run still
    // reported two captures. Numbering per class is what keeps their identities
    // apart, in both the admitted and the rejected lists.
    let mut ordinals: BTreeMap<Class, usize> = BTreeMap::new();
    for want in forced {
        let Some(c) = pool.iter().find(|c| c.candidate.path == *want) else {
            // A path the manifests do not carry is not an error here: the caller
            // may be naming a file for a future version. It is *recorded*, which
            // is the difference between "I captured that file" and "I did not,
            // and here is the list".
            forced_skipped.push(want.clone());
            continue;
        };
        let Some(primary) = c.candidate.classes.first().copied() else {
            // The pool carries the path, but the class set is a partition and
            // this shape answers none of it (a degenerate patch). It is still a
            // path the caller named, so it is recorded rather than dropped; it
            // is not a capture, because a capture with no class would make the
            // matrix claim something false.
            forced_unscored.push(want.clone());
            continue;
        };
        let nth = ordinals.get(&primary).copied().unwrap_or(0);
        ordinals.insert(primary, nth + 1);
        let cost = c.budget_cost();
        if !budget.admits(cost) {
            // **Record and continue.** A `break` here would silently drop every
            // forced path after the first refusal — including a cheaper one that
            // cheaper one that would have fitted. A refusal is a finding about
            // one path, not a reason to stop reading the caller's list.
            forced_rejected.push(Rejection {
                capture_id: c.candidate.capture_id(primary, nth),
                primary_class: primary,
                path: c.candidate.path.clone(),
                matching_field: c.candidate.field.clone(),
                state: c.candidate.state,
                budget_cost: cost,
                reason: unfunded(cost),
            });
            continue;
        }
        budget.charge(cost);
        admitted.push(Admission {
            capture_id: c.candidate.capture_id(primary, nth),
            primary_class: primary,
            path: c.candidate.path.clone(),
            matching_field: c.candidate.field.clone(),
            state: c.candidate.state,
            also_satisfies: Class::all_others_satisfied_by(c.candidate.shape, primary),
            budget_cost: cost,
            patch_bytes: c.candidate.patch_bytes,
        });
    }

    // Phase 1 — wants, class by class, cheapest-first and excluding anything
    // already captured.
    //
    // The ordinal rides along because `capture_id` is `<class>` or `<class>+<n>`
    // where `n` counts *within the class*. It continues phase 0's sequence for
    // that class, so a want cannot claim an id a forced path already took —
    // including one that was refused and lives on only as a rejection record.
    // Phase 2 re-sorts these by cost, so the position a want is admitted at says
    // nothing about which pick it was — `reuse_moved+7` would be a true
    // statement about a global cost order and a useless one about `--per-class`.
    let mut wants: Vec<(Class, usize, SizedCandidate)> = Vec::new();
    // One entry per class, in `Class::REQUIRED_ORDER`: the row phase 3 will
    // resolve, and the answer the class had before the budget's verdict. The
    // budget is what turns a plan into a fate, so a `covered_by` row whose
    // covering capture is refused has to become `over_budget` — a decision
    // about the *budget*, not about the class.
    let mut pending: Vec<PendingRow> = Vec::new();
    // Every class's candidates, in **one** pass over the pool, and the paths
    // already spoken for. A pick walks its class's list once; re-walking the
    // pool per pick would make `--per-class 50` quadratic.
    let by_class = candidates_by_class(pool);
    let mut taken: std::collections::HashSet<&str> =
        admitted.iter().map(|a| a.path.as_str()).collect();
    for class in Class::REQUIRED_ORDER {
        // Every class is seeded by `candidates_by_class`, so a miss means the
        // two class lists disagree; fail loudly rather than admit an empty
        // list and report the class as unavailable.
        let candidates: &[usize] = by_class
            .get(&class)
            .map(Vec::as_slice)
            .expect("candidates_by_class seeds every class from Class::ALL");
        let considered = candidates.len() as u64;

        // Already answered by something captured for another reason?
        if let Some(cover) = admitted.iter().find(|a| a.satisfies(class)) {
            pending.push(PendingRow {
                row: MatrixRow::new(class, MatrixStatus::CoveredBy, considered),
                cover: Coverage::ByAdmission {
                    capture_id: cover.capture_id.clone(),
                    path: cover.path.clone(),
                },
            });
            continue;
        }

        // Already answered by a file an earlier class is about to capture?
        //
        // **This is the case that decides the bundle's size.** The cheapest
        // `reuse_moved` candidate is the same file as the cheapest
        // `reuse_moved` one, and buying a second copy of that shape would
        // cost 24.9 MB for nothing: the two classes differ only in which of
        // the two trim outcomes the file shows, and one capture shows both.
        //
        // The covering want is the **cheapest** one that satisfies the class,
        // because the rule below — "a class that cannot have the covering
        // capture cannot have a dearer one either" — is only true of the
        // cheapest.
        let cover = wants
            .iter()
            .enumerate()
            .filter(|(_, (_, _, w))| w.candidate.satisfies(class))
            .min_by_key(|(_, (_, _, w))| w.budget_cost())
            .map(|(i, _)| i);
        if let Some(want) = cover {
            pending.push(PendingRow {
                row: MatrixRow::new(class, MatrixStatus::CoveredBy, considered),
                cover: Coverage::ByWant { want },
            });
            continue;
        }

        // `picked` counts this class's wants for the `--per-class` limit. The id
        // ordinal instead continues phase 0's sequence for the class, so a want
        // cannot take an id a forced path already claimed, funded or refused.
        let mut picked = 0_usize;
        for &i in candidates {
            if picked == per_class {
                break;
            }
            let c = &pool[i];
            // A path taken by an earlier class, or by an earlier pick here,
            // cannot be taken again.
            if !taken.insert(c.candidate.path.as_str()) {
                continue;
            }
            let nth = ordinals.get(&class).copied().unwrap_or(0);
            ordinals.insert(class, nth + 1);
            wants.push((class, nth, c.clone()));
            picked += 1;
        }

        if picked > 0 {
            pending.push(PendingRow {
                row: MatrixRow::new(class, MatrixStatus::Captured, considered),
                cover: Coverage::Own,
            });
        } else {
            pending.push(PendingRow {
                row: MatrixRow::new(class, MatrixStatus::Unavailable, considered)
                    .with_reason(unavailable_reason(class, considered)),
                cover: Coverage::None,
            });
        }
    }

    // Phase 2 — the budget, smallest-first across the whole wanted set.
    //
    // The sort is computed *first* and the costs are read in that order, so the
    // fate list and the walk cannot disagree about which candidate is which.
    // Computing `fates` over `wants` order and then reading it at sorted
    // positions admitted an 108 B candidate under a 100 B ceiling, because the
    // two orders were silently out of step.
    let mut ordered: Vec<usize> = (0..wants.len()).collect();
    ordered.sort_by(|&a, &b| cost_then_field_then_path(&wants[a].2, &wants[b].2));
    let costs: Vec<u64> = ordered.iter().map(|&i| wants[i].2.budget_cost()).collect();
    // The same ledger phase 0 charged: `budget` already carries the forced
    // spend, so `--max-download-bytes` is one cumulative number, not one number
    // per phase.
    let (fates, final_budget) = budget::admit_in_order(&costs, budget);
    let mut rejected: Vec<Rejection> = forced_rejected;

    for (rank, i) in ordered.into_iter().enumerate() {
        let (class, ordinal, c) = &wants[i];
        if fates[rank] != Fate::Admitted {
            // A forced path phase 0 refused can be wanted again for its class -
            // phase 1 has to consider it, or the matrix would say `unavailable`
            // about a path that exists. Phase 2 then refuses it for the same
            // reason, and one path must not appear twice in `rejected`.
            if rejected.iter().any(|r| r.path == c.candidate.path) {
                continue;
            }
            rejected.push(Rejection {
                capture_id: c.candidate.capture_id(*class, *ordinal),
                primary_class: *class,
                path: c.candidate.path.clone(),
                matching_field: c.candidate.field.clone(),
                state: c.candidate.state,
                budget_cost: c.budget_cost(),
                reason: unfunded(c.budget_cost()),
            });
            continue;
        }
        admitted.push(Admission {
            capture_id: c.candidate.capture_id(*class, *ordinal),
            primary_class: *class,
            path: c.candidate.path.clone(),
            matching_field: c.candidate.field.clone(),
            state: c.candidate.state,
            also_satisfies: Class::all_others_satisfied_by(c.candidate.shape, *class),
            budget_cost: c.budget_cost(),
            patch_bytes: c.candidate.patch_bytes,
        });
    }
    tracing::debug!(
        budget = %final_budget.describe(),
        admitted = admitted.len(),
        rejected = rejected.len(),
        "admitted under the ceiling"
    );

    // Phase 3 — the matrix, with ids resolved.
    let mut matrix = Vec::with_capacity(pending.len());
    for PendingRow { mut row, cover } in pending {
        match cover {
            // Nothing in the pool satisfies it: the row said so in phase 1.
            Coverage::None => {}
            // A capture that already existed answers it.
            Coverage::ByAdmission { capture_id, path } => {
                row.capture_id = Some(capture_id);
                row.covered_by = Some(path.clone());
                row.path = Some(path);
                row.reason = Some("cheapest candidate already captured for another class".into());
            }
            // A want of an earlier class answers it — **if the budget funded
            // that want**. A class that cannot have the covering capture cannot
            // have a dearer one either, so the row becomes `over_budget`
            // rather than buying a second copy of the same shape.
            Coverage::ByWant { want } => {
                let (class, ordinal, c) = &wants[want];
                let capture_id = c.candidate.capture_id(*class, *ordinal);
                match admitted.iter().find(|a| a.capture_id == capture_id) {
                    Some(a) => {
                        row.status = MatrixStatus::CoveredBy;
                        row.capture_id = Some(a.capture_id.clone());
                        row.covered_by = Some(a.path.clone());
                        row.path = Some(a.path.clone());
                        row.reason =
                            Some("the cheapest candidate is captured for another class".into());
                    }
                    None => {
                        row.status = MatrixStatus::OverBudget;
                        row.reason = Some(format!(
                            "the capture that would have covered it {}",
                            unfunded(c.budget_cost())
                        ));
                    }
                }
            }
            // The class has candidates of its own: either one of them was
            // admitted, or the budget refused them all.
            Coverage::Own => match admitted.iter().find(|a| a.satisfies(row.class)) {
                Some(a) => {
                    row.status = MatrixStatus::Captured;
                    row.capture_id = Some(a.capture_id.clone());
                    row.path = Some(a.path.clone());
                }
                None => {
                    row.status = MatrixStatus::OverBudget;
                    let cheapest = wants
                        .iter()
                        .filter(|(c, _, _)| *c == row.class)
                        .map(|(_, _, c)| c.budget_cost())
                        .min()
                        .unwrap_or(0);
                    row.reason = Some(format!("the cheapest candidate {}", unfunded(cheapest)));
                }
            },
        }
        matrix.push(row);
    }

    let bytes_admitted: u64 = admitted
        .iter()
        .fold(0, |total, a| total.saturating_add(a.budget_cost));
    // The ledger and the sum describe one fact, and both saturate: a crafted
    // manifest can make two admitted costs sum past `u64::MAX`, and the summary
    // must report the ledger's number rather than panic (debug) or wrap
    // (release). A future admission path could still charge one without adding
    // an `Admission` (or the reverse), and the matrix would then report a
    // different spent total from the summary; keep the two tied in debug builds
    // so that change is caught here rather than in a bundle.
    debug_assert_eq!(
        bytes_admitted,
        final_budget.spent(),
        "the admitted sum and the charged budget must be the same number"
    );

    let selection = Selection {
        bytes_admitted,
        admitted,
        rejected,
        forced_skipped,
        forced_unscored,
        matrix,
        budget: final_budget,
    };

    // A debug assertion, not a refusal: a degenerate manifest may still yield
    // a usable bundle, so release builds keep the old behaviour. The guard is
    // a runtime `cfg!` rather than a `debug_assert!` so the check (and the two
    // sets it builds) is not merely compiled out but never runs in release.
    if cfg!(debug_assertions)
        && let Err(message) = debug_validate_unique_ids(&selection)
    {
        panic!("capture-id invariant violated: {message}");
    }

    selection
}

/// Debug-only invariant for the ids that become `patchmaps/<id>.json` stems.
///
/// [`write_patchmap`](crate::emit::write_patchmap) names its file after a
/// capture's id, so an id that repeats — or that carries a path separator or a
/// parent traversal — makes two records claim one file and the later write
/// silently replaces the earlier one. The per-class ordinals assigned in phase
/// 0 and phase 1 are meant to prevent that; this checks the *result* rather
/// than trusting the assignment, so a future budget or ordering change that
/// breaks it is caught in a test or a debug run instead of in a bundle.
///
/// Returns the first problem it finds as a message; `Ok` means every admitted
/// and rejected id is a valid single file stem and no id is claimed twice,
/// either within one list or across the two.
fn debug_validate_unique_ids(selection: &Selection) -> Result<(), String> {
    use std::collections::HashSet;

    // A single, nonempty path component: no separator, no parent traversal.
    // Anything else would escape `patchmaps/` or name a different file than
    // the reader of the matrix expects.
    fn check_stem(id: &str) -> Result<(), String> {
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            return Err(format!("`{id}` is not a valid file stem"));
        }
        Ok(())
    }

    let mut admitted_ids: HashSet<&str> = HashSet::new();
    for a in &selection.admitted {
        check_stem(&a.capture_id)?;
        if !admitted_ids.insert(a.capture_id.as_str()) {
            return Err(format!("duplicate admitted capture id `{}`", a.capture_id));
        }
    }

    let mut rejected_ids: HashSet<&str> = HashSet::new();
    for r in &selection.rejected {
        check_stem(&r.capture_id)?;
        if !rejected_ids.insert(r.capture_id.as_str()) {
            return Err(format!("duplicate rejected capture id `{}`", r.capture_id));
        }
    }

    // A rejected id is the one a path *would* have written. If it matches an
    // admitted id, two records still describe the same patchmap even though
    // only one of them was funded.
    for id in &admitted_ids {
        if rejected_ids.contains(id) {
            return Err(format!("capture id `{id}` is both admitted and rejected"));
        }
    }

    Ok(())
}

/// Why a class was not captured.
///
/// The two cases read very differently to whoever gets the artifact: "this
/// version pair has no such file" is information about the world, while
/// "everything that matched was already captured" is information about the
/// run's own ordering. Collapsing them into one message would lose that.
fn unavailable_reason(class: Class, considered: u64) -> String {
    if considered == 0 {
        format!(
            "no path in any selected matching_field satisfies `{}` ({}): {}",
            class.id(),
            class.exercises(),
            REPOOL_NOTE
        )
    } else {
        format!(
            "every candidate satisfying `{}` is already captured for another class",
            class.id()
        )
    }
}

/// The note the matrix carries when a class has no candidate at all, so a reader
/// can tell "this version pair does not have one" from "this tool looked
/// somewhere it should not have".
///
/// **It says nothing about the reference pair.** The note once pointed at
/// the spec's record of a class absent for 7.0.0 -> 7.1.0, but all six
/// classes have candidates for that pair now, so there is no such absence
/// to point at and the note is about the reader's next move instead.
const REPOOL_NOTE: &str = "widen --audio, or check the version pair";

/// The published column header of `diff/candidates.json`, in order.
const CANDIDATE_COLUMNS: [&str; 18] = [
    "path",
    "matching_field",
    "old_size",
    "new_size",
    "nchunks",
    "reused",
    "moved",
    "moved_later",
    "moved_earlier",
    "old_max_end",
    "same_md5",
    "old_bytes",
    "new_bytes",
    "patch_bytes",
    "total_cost",
    "classes",
    "rank",
    "admission_rank",
];

/// `diff/candidates.json` — the scoring table, for every common path.
///
/// Column-oriented so a reader can sort without re-parsing objects. Two ranks
/// are published because two different orders are at work and neither can
/// answer the other's question:
///
/// - `rank` is the **scoring rank**, the one-based position in [`by_cost`]'s
///   `total_cost` order (with its field / `moved` / `reused` / path tie-break).
/// - `admission_rank` is the **selection rank**, the one-based position of this
///   path in the [`candidates`] pool the picker actually walks. Scoring and
///   admission tie-break differently, so on a `total_cost` tie the two ranks can
///   disagree, and "why was this picked?" is answered by the latter.
///
/// Only common *scored* paths appear here: one-sided paths have no patch cost to
/// rank, and folder entries are directories rather than files, so neither is a
/// row in this table. A path that a [`candidates`] filter excludes (a folder) is
/// absent from the pool; such a row keeps its scoring `rank` and carries a `null`
/// `admission_rank` rather than being given a position it does not have.
///
/// The old form built a `Vec<serde_json::Value>` of rows, nested it in another
/// `Value`, and then rendered that tree to a pretty `String`: two whole-document
/// copies of the table, both scaling with every scored path. This walks the
/// rows once per serialiser token instead. Field order is the alphabetical order
/// `json!` produced with `serde_json`'s `BTreeMap`-backed object, so the bytes
/// are unchanged; `write_doc_streaming` pins that against the buffered path.
pub struct CandidatesDocument<'a> {
    diffs: &'a [FieldDiff],
}

impl<'a> CandidatesDocument<'a> {
    pub fn new(diffs: &'a [FieldDiff]) -> Self {
        Self { diffs }
    }
}

/// One row, emitted field by field in the published key order.
struct CandidateRow<'d> {
    field: &'d str,
    score: &'d PathScore,
    rank: usize,
    admission_rank: Option<usize>,
}

impl serde::Serialize for CandidateRow<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(18))?;
        m.serialize_entry("admission_rank", &self.admission_rank)?;
        let all = Class::all_satisfied_by(Shape::from_row(
            if self.score.same_md5 {
                State::Identical
            } else {
                State::Changed
            },
            self.score,
        ));
        m.serialize_entry("classes", &all.iter().map(|c| c.id()).collect::<Vec<_>>())?;
        m.serialize_entry("matching_field", self.field)?;
        m.serialize_entry("moved", &self.score.moved)?;
        m.serialize_entry("moved_earlier", &self.score.moved_earlier)?;
        m.serialize_entry("moved_later", &self.score.moved_later)?;
        m.serialize_entry("nchunks", &self.score.nchunks)?;
        m.serialize_entry("new_bytes", &self.score.new_bytes)?;
        m.serialize_entry("new_size", &self.score.new_size)?;
        m.serialize_entry("old_bytes", &self.score.old_bytes)?;
        m.serialize_entry("old_max_end", &self.score.old_max_end)?;
        m.serialize_entry("old_size", &self.score.old_size)?;
        m.serialize_entry("patch_bytes", &self.score.patch_bytes)?;
        m.serialize_entry("path", &self.score.path)?;
        m.serialize_entry("rank", &self.rank)?;
        m.serialize_entry("reused", &self.score.reused)?;
        m.serialize_entry("same_md5", &self.score.same_md5)?;
        m.serialize_entry("total_cost", &self.score.total_cost)?;
        m.end()
    }
}

/// The `rows` array, emitted from a borrowed sorted view.
struct CandidateRows<'r, 'd, 'p> {
    rows: &'r [(&'d str, &'d PathScore)],
    admission: &'r BTreeMap<&'p str, usize>,
}

impl serde::Serialize for CandidateRows<'_, '_, '_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = s.serialize_seq(Some(self.rows.len()))?;
        for (rank, (field, score)) in self.rows.iter().enumerate() {
            seq.serialize_element(&CandidateRow {
                field,
                score,
                rank: rank + 1,
                admission_rank: self
                    .admission
                    .get(score.path.as_str())
                    .map(|position| position + 1),
            })?;
        }
        seq.end()
    }
}

impl serde::Serialize for CandidatesDocument<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // The pool and the map are temporary: the map's keys borrow the pool's
        // owned paths, so neither a `String` per key nor a self-referential
        // field is needed. First occurrence still wins on a repeated path.
        let pool = candidates(self.diffs);
        let mut admission: BTreeMap<&str, usize> = BTreeMap::new();
        for (position, sized) in pool.iter().enumerate() {
            admission
                .entry(sized.candidate.path.as_str())
                .or_insert(position);
        }
        let rows = crate::manifest::diff::by_cost_borrowed(self.diffs);

        let mut m = s.serialize_map(Some(3))?;
        m.serialize_entry("columns", &CANDIDATE_COLUMNS)?;
        m.serialize_entry(
            "rows",
            &CandidateRows {
                rows: &rows,
                admission: &admission,
            },
        )?;
        m.serialize_entry("schema_version", &crate::SCHEMA_VERSION)?;
        m.end()
    }
}

/// The buffered form of [`CandidatesDocument`], retained for byte-contract
/// assertions and readers that want an in-memory `Value`.
pub fn candidates_document(diffs: &[FieldDiff]) -> serde_json::Value {
    // One walk of the pool, keyed by path. First occurrence wins if a malformed
    // diff repeats a path; either way this is 0-based and becomes 1-based below.
    let mut admission_by_path: BTreeMap<String, usize> = BTreeMap::new();
    for (position, sized) in candidates(diffs).into_iter().enumerate() {
        admission_by_path
            .entry(sized.candidate.path)
            .or_insert(position);
    }

    let rows: Vec<serde_json::Value> = by_cost(diffs)
        .into_iter()
        .enumerate()
        .map(|(rank, (field, s))| {
            let admission_rank = admission_by_path
                .get(&s.path)
                .map(|position| serde_json::Value::from(*position + 1))
                .unwrap_or(serde_json::Value::Null);
            let all = Class::all_satisfied_by(Shape::from_row(
                if s.same_md5 {
                    State::Identical
                } else {
                    State::Changed
                },
                &s,
            ));
            serde_json::json!({
                "path": s.path,
                "matching_field": field,
                "old_size": s.old_size,
                "new_size": s.new_size,
                "nchunks": s.nchunks,
                "reused": s.reused,
                "moved": s.moved,
                "moved_later": s.moved_later,
                "moved_earlier": s.moved_earlier,
                "old_max_end": s.old_max_end,
                "same_md5": s.same_md5,
                "old_bytes": s.old_bytes,
                "new_bytes": s.new_bytes,
                "patch_bytes": s.patch_bytes,
                "total_cost": s.total_cost,
                "classes": all.iter().map(|c| c.id()).collect::<Vec<_>>(),
                "rank": rank + 1,
                "admission_rank": admission_rank,
            })
        })
        .collect();
    serde_json::json!({
        "schema_version": crate::SCHEMA_VERSION,
        "columns": CANDIDATE_COLUMNS,
        "rows": rows,
    })
}

/// Every class in a row's `classes` list, in [`Class::ALL`] order.
///
/// Left as the linear `contains`. The plan lists it as a redundant pass, on the
/// assumption that this runs per diff row; it does not — it has one caller, and
/// it is a test. Routing it through [`Class::parse`] would replace nine string
/// comparisons with nine *fallible* parses, each of which allocates an error
/// string for an unparseable id.
pub fn classes_in_order(ids: &[&str]) -> Vec<Class> {
    Class::ALL
        .into_iter()
        .filter(|c| ids.contains(&c.id()))
        .collect()
}

#[cfg(test)]
mod tests;
