# 27 — Help and log text agree with the code

- **Report:** C-09 (a)–(k), lines 497–531. Guardrails: negatives, lines
  1199–1200 (help snapshot), 1104–1108.
- **Goal:** every help/log string that disagrees with behaviour is corrected
  on the side the contract dictates (README machine contracts outrank help
  text where they conflict), and the trycmd help snapshot still pins the
  result.

## Validate first

Take the items one by one and verify each against current code before
touching text — this report is strong but text drifts, and several items
((a) jobs×window multiplier, (b) runtime sizing claim, (g) limits joining
under `--with-persistent`, (h) `--print-plan` exit promise, (i) `--plan-out`
shape, (j) `--output` line identity, (k) `--audio none` overwrite gating)
describe behaviour that may have been fixed since. For each item record:
still wrong / already right / wrong in the other direction. Items already
right close with no change (say so in the summary).

## Plan (commits grouped by file, not by letter)

1. `src/cli.rs` help strings + the stale test comment: (a) state the
   jobs × chunk-window multiplier honestly; (b) correct runtime sizing
   claim to host-based; (c)(d)(e) log-level/RUST_LOG/file-default wording
   to match `crates/log` plan semantics (flag-wins append, per-module
   directives do apply, build-dependent defaults); (g)(h)(i) limitsjoining,
   print-plan ceiling caveat, optional `persistent` object; (j) `--output`
   identity caveat; (k) readonly gating of the scan-file overwrite.
   Where wording can't be made both short and true, prefer true — help
   text is a contract surface here.
2. `src/logging.rs` + `src/main.rs`: (f) don't announce a named log file
   when open failed (or announce the failure with the same prominence);
   update the pinning test deliberately.
3. `src/config.rs` (the (a) rationale comment) if it repeats the claim.
4. Update `tests/cmd/help.trycmd` snapshot in the same commits that change
   help output; no snapshot change without a corresponding code/text reason.

## Validation

- `cargo nextest run -p girpr` (contracts root incl. help snapshot);
  `cargo nextest run -p girpr-log` if log text/plumbing touched; clippy.

## Out of scope

- Behaviour changes hiding behind the text (if an item's "wrong side" is
  the code and fixing behaviour belongs to another task, fix the text to
  describe the intended contract only when that contract is already
  decided in `STATE.md` — otherwise flag it as a follow-up; don't create
  new behaviour here).
