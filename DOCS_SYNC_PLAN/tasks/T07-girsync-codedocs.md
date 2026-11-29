# T07 — `girsync` code documentation

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Bring girsync's code comments into agreement with the current cache protocol,
planner/apply structure and shared leaves, and with T06's prose. This is the
comment-densest surface in the workspace (over 1,400 comment lines in the cache
alone), so treat it as a full documentation subsystem, not a spot fix.

## Findings references (read only these)

- `FINDINGS.md` §6 — the prose authority map this task must agree with.
- `FINDINGS.md` §11 — comment-heavy girsync modules and shared-leaf claims.

## Boundary / approach

This task owns documentation content in `tools/sync/src/**/*.rs`,
`tools/sync/cache/src/**/*.rs`, `tools/sync/leaves/src/**/*.rs`,
`tools/sync/test-support/src/**/*.rs` and `tools/sync/tests/**/*.rs`. It changes
comments only; it does not edit the three prose READMEs (T06), gircap (T04/T05)
or product code comments (T09).

- Start with the densest modules and work outward: `cache/src/open.rs` (879
  comment lines), `cache/src/db/cachedb.rs` (530), `src/util.rs` (381),
  `tests/sync.rs` (389), `src/commands/sync/apply/phases.rs` (336),
  `src/commands/sync/apply/copy.rs` (335), `src/commands/sync/plan/safety.rs`
  (306), `src/effective/phase_a.rs` (305), `cache/src/backup/publish.rs` (286),
  `src/config/common.rs` (284), `cache/src/hash/tests.rs` (246),
  `cache/src/hash/digestset.rs` (233).
- Verify protocol and ownership comments: lock/backup/publish ordering, sidecar
  names, `CACHE_VERSION`, canonical digest order, hard-link/rw gate rules,
  "logic-free leaf" claims, and the deliberately absent `unsafe` in
  `tools/sync/leaves/src/hardlink.rs`. Where a comment describes a past layout,
  state the current fact and the reason instead.
- Reconcile with T06: if a comment and the prose disagree about a flag, exit
  code, cache name, threshold or event key, check the code, fix the comment,
  and report a follow-up for T06 if the prose is the stale side.
- Check test comments that name a test or fixture; a renamed test in a comment
  is a defect even when the test itself is fine.

## Guardrails

- Comments only: no signature, type, constant, postcard byte, test name,
  printed string or control-flow change. `git diff` must show comment lines
  only.
- Do not reference this plan package or `FINDINGS.md` from a comment.
- Apply `README.md` § "Volatility policy" to comments: name the current
  symbol/crate and give a stable lookup rather than a line number, count or past
  layout; a protocol version is a contract owned by one place, not a number to
  repeat in every comment.
- Do not "fix" code by changing it to match a comment; report the mismatch.

## Proposed commit breakdown

1. `docs(sync): correct cache protocol and digest comments` — open/cachedb,
   backup/publish, hash/digestset and schema.
2. `docs(sync): correct planner, apply and effective-phase comments` — commands
   and leaves.
3. `docs(sync): align config/util/test comments with current names` — the
   remaining modules and integration tests.

## Validation

- `cargo check -p girsync --all-targets --all-features` is clean and the diff is
  comment-only.
- `cargo nextest run -p girsync` is green; literal-byte cache tests in
  particular must be untouched.
- Each rewritten ownership claim points to a module that exists today.

## Done when

The girsync code comments describe the current tree, agree with T06's prose on
shared facts, and changed no behaviour or published bytes.
