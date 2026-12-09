# 06 — Stop `FuturesOrdered` retention defeating the manifest budget

- **Report:** N-06, lines 87–94. Guardrails: negatives, lines 957–959.
- **Goal:** the manifest byte budget actually bounds resident decoded
  bodies during chunk/patch fan-out, including while an early selection is
  still in flight — the persistent path's `Budgeted` charge mechanism is
  the model.

## Validate first

Re-read `app/fetch/src/sophon/patch.rs` and
`src/repair/phases/manifest.rs` (the comment claiming the bound at
manifest.rs:116-117) and the persistent path's `Budgeted` charges in
`app/fetch/src/persistent.rs`. Confirm permits are released on completion
while results accumulate in `FuturesOrdered`. Construct the pathological
schedule (slow first manifest, fast siblings) with the existing test
harness to observe retained bytes before fixing.

## Plan (commits)

1. **Charge until consumed.** Extend the `Budgeted`-style byte charge to
   the chunk/patch fan-outs: a completed future's decoded body keeps its
   budget charge until the consumer has taken and processed it (drop of the
   result releases the charge), so resident bodies are what the budget
   bounds. Prefer reusing the existing budget types over a parallel
   mechanism; if the fan-out's ordering needs change (e.g. consume in
   completion order for processing but preserve reporting order), keep
   externally visible ordering identical — first-seen order of patch-delete
   paths is a pinned negative (line 916–918).
2. **Tests:** blocked-first-selection test (mock/delayed first manifest)
   asserting that further siblings are not all buffered resident beyond
   budget — assert via the budget's observable state or a counting sink,
   not via timing guesses; normal fan-out results unchanged.

## Validation

- `cargo nextest run -p girpr-fetch` and manifest-phase suites; clippy on
  touched crates.

## Out of scope

- Changing budget pool semantics themselves (task 11 covers wrap/hint
  edges), changing fetch parallelism defaults.
