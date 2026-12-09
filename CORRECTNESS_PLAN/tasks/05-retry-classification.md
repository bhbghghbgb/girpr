# 05 — Hotfix mid-body retry and retry/retcode classification

- **Report:** N-05, lines 80–86; N-12, lines 138–143; N-14, lines 151–165.
  Guardrails: negatives, lines 919–928, 960–963.
- **Goal:** failure classification in the fetch layer matches reality:
  transport failures mid-body are retryable (and may try the alternate URL),
  deterministic failures are not retried five times, error chains survive
  for diagnostics, and retcode handling does not depend on payload shape.

## Validate first

Re-read the cited sites: `app/fetch/src/persistent.rs` (`stream_hotfix`
error folding to `Retry::Fatal`; alternate-URL gating), `hyp.rs` retcode
path vs the `get_node` generic-`Value` path (the in-repo model for N-12),
status gating differences (`error_for_status_ref` vs `is_success()`),
checksum-mismatch retry (`stream.rs`, `digest_matches`), and over-cap
manifest retry mapping. Probe each behaviour with the existing mock servers
before changing it; several are pinned by tests — note which.

## Plan (commits, roughly one finding sub-item each)

1. **N-05 hotfix:** split `stream_hotfix`'s folded error into classes:
   transport/connect/mid-body-drop → retryable, and eligible for the
   alternate URL under the same conditions chunks use; write errors and
   over-size → keep current fatality unless validation shows otherwise;
   digest failure → still never alternate (existing negative, line 962).
2. **N-12 retcode:** parse retcode from a generic value first (as
   `get_node` does), then deserialize `data` only on the success path, so a
   non-zero retcode with non-`T`-shaped data keeps its classification,
   including the `-202 → SophonNotFound` mapping.
3. **N-14 waste:** (a) do not retry deterministic `send()` errors
   (invalid URL, redirect loop) — or, if reqwest error kinds make that
   brittle, keep retrying but preserve the error chain (`anyhow` context /
   source) instead of stringifying, and record the choice; (b) unify the
   3xx-without-`Location` treatment across JSON/blob/manifest paths —
   pick strict (`is_success()`) unless a caller demonstrably needs the
   lax behaviour; (c) empty/garbage manifest checksum → fatal content
   error like the persistent-descriptor mismatch, not five re-downloads;
   (d) deterministically over-cap manifest bodies → fatal, matching the
   chunk path.
4. **Tests:** mid-body drop on hotfix → retried/alternate attempted;
   non-zero retcode with malformed `data` → classified by retcode;
   garbage-checksum manifest → single attempt; invalid-URL base → no
   5× retry storm (or chain preserved, per the choice in 3a); 3xx-no-Location
   behaves identically on the unified paths. Update pinned tests with reasons.

## Validation

- `cargo nextest run -p girpr-fetch`; clippy on touched crates; the
  girpr-level suites exercising hotfix/persistent fetch.

## Out of scope

- Streamed-body timeouts (task 04), retry-leaf API validation (task 11),
  changing the shared retryable-status set itself (negative, line 924–928).
