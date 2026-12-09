# 09 — CDN URL derivation, descriptor hygiene, prefetch edges

- **Report:** N-10, lines 122–130; N-15, lines 166–171; N-16, lines 172–175.
  Guardrails: negatives, lines 941–945, 1109–1114.
- **Goal:** server-derived CDN path segments cannot climb out of their
  prefix, descriptor-derived bases get the same hygiene as hand-built URLs,
  and the prefetch thread has no wasted fetch, unbounded join, or silent
  detach.

## Validate first

Re-read `app/dispatch/src/dispatch.rs` (hash/`remote_name` checks,
`sign` handling, CDN base derivation from protobuf), `proto.rs`
(`parse_descriptor`, first-row/BOM policy), `metadata.rs` (`exe_stem`), and
`prefetch.rs` (stamp-before-master spawn, drop-join, poisoned mutex in
`take_pending`). Probe `"../evil"` and `".."` segment climbing through the
split-then-append path (the segment-list API itself is a checked negative —
the split before it is the hole), `http://`/userinfo/query/fragment bases,
and `".exe"` alone for `exe_stem`.

## Plan (commits)

1. **Segment hygiene (N-10):** validate hash (hex charset, expected length
   if the format fixes one) and `remote_name` segments (reject `.`/`..`/
   empty segments and separators that re-split) before appending; keep the
   downstream version/codename/MD5 gates as backstops, not as the primary
   defence. Fix `exe_stem` to refuse an empty stem.
2. **Descriptor hygiene (N-15):** apply base-URL hygiene comparable to
   `build_dispatcher_url` for protobuf-derived CDN bases (scheme/host/
   userinfo/port/query/fragment rules). For `sign`: verify it if a
   verification method exists in-tree; if the value is structurally
   unverifiable today, either document that precisely at the parse site or
   make absence/mismatch fail closed — pick based on what the field is,
   and flag the choice in the summary. Keep the documented BOM fail-closed
   behaviour unless invalidating it is clearly safe.
3. **Prefetch (N-16):** avoid the wasted second stamp fetch (sequence the
   stamp fetch after the master result when the first stamp was speculative);
   bound the drop-join wait (join with the trait's existing cancellation/
   deadline if present, else a defined timeout path that detaches *loudly*
   in logs rather than hanging); poisoned-mutex in `take_pending` must not
   silently detach — propagate or log prominently. Keep the trait surface
   stable for callers unless validation forces a change.
4. **Tests:** `..`/encoded-separator probes → refused, prefix intact;
   hostile bases → refused; `exe_stem(".exe")` → error; prefetch ordering
   and poisoned-mutex behaviour pinned with the existing test doubles.

## Validation

- `cargo nextest run -p girpr-dispatch`; clippy on touched crate.

## Out of scope

- Dispatcher template URL (task 07), stamp/seed parsing (task 08), the
  blob-id `%2f` shape in sophon fetch (task 10c).
