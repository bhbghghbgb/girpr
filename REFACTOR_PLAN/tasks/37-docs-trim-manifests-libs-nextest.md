# 37 — Trim repeated rationale in manifests, lib.rs docs, nextest config

- **Report:** F11 bullets 1–2 and 5, lines 577–597 and 613–617.
  Guardrails: F11 keep list, lines 629–632; assumption 4 (nextest filters
  are load-bearing), lines 67–73.
- **Classification:** pure docs/comments refactor. No behavior risk, and
  no code changes — if a "trim" would require touching code, it is out.
- **Goal:** each justification is stated once, at its canonical home:
  one sentence per dependency in manifests (boundary essay in exactly one
  place per program, per-dep restatements of the caching rationale
  deleted), `lib.rs` module-doc essays shrunk to a pointer at the
  canonical statement, and the nextest override rationale stated once in
  the config header with one line per override saying what its skip is.

## Validate first

For each file, map the repeated statements before deleting anything:
root `Cargo.toml` header vs per-dep comments, `tools/capture/Cargo.toml`
boundary essay (:8–96) vs per-dep restatements, `src/lib.rs`'s thrice-stated
caching rationale and its public-surface list vs the `pub use` block
below it. Decisions are load-bearing archaeology and are **preserved**:
deliberate-absence notes (e.g. `tools/capture/Cargo.toml:312-314`),
invariant warnings, and anything a test pins stay — only repetitions go.
If a statement exists in two places with *different* wording, reconcile
to the true one (validate against the manifest/code), don't just keep
the first.

## Plan (commits)

One commit per area: (1) root + app manifests, (2) capture manifest,
(3) sync manifest, (4) `lib.rs` essays (`src`, capture, sync, `crates/log`),
(5) `.config/nextest.toml` header/override lines. Trim targets are
restatements; every unique invariant statement survives somewhere, with
shrunk copies replaced by a pointer to the canonical home.

## Validation

- Docs-only: `cargo nextest` is not required per commit, but run the
  touched crates' doc build if the repo has one in its normal gate, and
  verify no nextest *filter* changed (comments only — grep the diff for
  filter lines; assumption 4). Report exactly what was run.
- Grep sanity: canonical statements still present once each; pointers
  resolve to real sections.

## Out of scope

- Hot-file paragraph repetition and stale archaeology (task 38).
- Derived markdown trims (task 39).
- `README.md` and `docs/01`–`06` authority content: this task trims
  manifests/lib.rs/nextest only; README is the canonical home things
  point *to*, not a trim target here.
