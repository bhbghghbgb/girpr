# 07 — Dispatcher URL construction and strict validation

- **Report:** N-07, lines 95–106. Guardrails: negatives, lines 936–940,
  1109–1118.
- **Goal:** substituted values cannot steal later placeholders or inject
  query parameters, and `validate_dispatcher_url` actually validates —
  a template change is the loud error the module claims it is.

## Validate first

Re-read `app/dispatch/src/url.rs` (sequential `replacen`, any-match
validation, host/userinfo/port forcing) and the happy-path-only tests.
Reproduce the probes: `version="X{2}Y"` placeholder theft;
`version="7.2.0&key_id=99"` injection; duplicate/extra params, wrong
`version`/`dispatchSeed`, `http://`, wrong path, fragment-carried version
all passing validation. Note which inputs are server-supplied
(`query_version`) vs operator config.

## Plan (commits)

1. **Single-pass substitution.** Replace sequential `replacen` with a
   single-pass template expansion (or percent-encode substituted values
   with the query-value encoding already used for sophon queries —
   negatives line 936–938). Values containing `{0}`/`{1}`/`{2}` or `&`/`=`
   must be inert in the output. Decide encode-vs-reject by what the server
   contract allows; versions/seeds are token-shaped, so rejection of
   off-shape values may be correct — but the URL builder is also used with
   operator overrides, so keep the error a normal validation error.
2. **Strict validation.** `validate_dispatcher_url` must check: scheme,
   host/port/userinfo (already forced — keep), exact path, exactly the
   expected parameter set with the expected values (no duplicates, no
   extras, no fragment smuggling), failing closed otherwise. Update the
   module doc claim only once the code matches it.
3. **Tests:** port every probe above into regression tests; legitimate
   templates for all regions (existing tests) still build and validate;
   template mismatch (simulated server change) → loud error.

## Validation

- `cargo nextest run -p girpr-dispatch`; clippy on touched crate.

## Out of scope

- `pinned_seed` version-shape rules (task 08) — but if validation shows the
  raw version string feeding this builder needs the strictness from task
  08, keep the two tasks' changes composable and note the interaction in
  the summary for the checkpoint review.
