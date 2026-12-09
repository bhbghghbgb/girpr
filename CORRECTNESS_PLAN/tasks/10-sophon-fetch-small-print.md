# 10 — Sophon fetch small print (a)–(f)

- **Report:** N-20, lines 193–211. Guardrails: negatives, lines 904–910,
  916–918, 964–967.
- **Goal:** clear the six sub-findings (a)–(f) at their natural layer —
  duplicate manifests, reuse-range validation against declared sizes,
  blob-id separator smuggling, first-element selection tolerance, region
  host mapping, mode-refusal drain skip — without changing behaviour that
  the negatives mark deliberate.

## Validate first

Work sub-item by sub-item through `app/fetch/src/sophon/filter.rs`,
`map.rs`, `stream.rs` (blob-id check), `hyp.rs` (`launch_configs[0]`,
`production_bases`), and `src/repair/phases/metadata.rs` (mode refusal).
For each: confirm still present, confirm the report's reachability note
("unreachable today" items may close as *validate-and-pin* rather than
fix — pin the tolerance with a test and a precise comment so a future
caller change trips it).

## Plan (commits, one per sub-item where it is a real fix)

1. **(a) Duplicate manifest selection:** dedup selected manifests by
   identity, preserving order; consider char==byte length for the audio
   heuristic only if it is free to fix correctly, else leave with a note.
2. **(b) Reuse map:** keep the declared-size range check (re-hash downstream
   is the backstop) but stop dropping invalid-MD5 chunks silently — count/
   surface them the way neighbouring drops are surfaced, or pin the silence
   with a comment + test if surfacing would churn counters.
3. **(c) Blob-id:** reject percent-encoded separators (and a lone `"."`)
   after decoding/normalisation, keeping the MD5 gate as backstop.
4. **(d) First-element selection / `game.biz`:** keep the documented
   tolerance; add boundary tests pinning what empty/missing does today
   (fail-closed where the negatives say so).
5. **(e) `production_bases`:** map unknown host keys fail-closed or to an
   explicit unknown-region error instead of silently overseas — but check
   every current caller first; if production region construction makes it
   unreachable, pin with a test/comment and close.
6. **(f) Mode-refusal drain:** drain (or explicitly close) the version read
   on the refusal path like peer paths do, if doing so cannot mask the
   refusal error; otherwise pin current behaviour with a comment.

## Validation

- `cargo nextest run -p girpr-fetch` (+ girpr metadata suite for (f));
  clippy on touched crates.

## Out of scope

- Anything already owned by tasks 02–06 or 11; a sub-item that validation
  shows needs a larger redesign becomes a follow-up suggestion, not a
  rewrite inside this task.
