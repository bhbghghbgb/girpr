# 35 — Latent leaf APIs: panics, fallbacks, test-infra leaves

- **Report:** C-07, lines 478–484; C-08, lines 485–496; S-12, lines 655–664;
  S-15, lines 677–684; S-16, lines 685–690. Guardrails: negatives, lines
  1100–1108, 1178–1180.
- **Goal:** leaf APIs fail closed or loudly instead of panicking on a bad
  fallback, silently degrading identity checks, or promising cleanup they
  don't perform — without breaking today's valid callers.

## Validate first

Per sub-item, confirm reachability from in-tree callers (several are
latent-only; the fix is then contract-tightening + tests, kept cheap):
`value-ranges` NaN/incoherent ranges; `log::filter` panicking fallback;
`PlanDocument::new` `expect` reachable via pub `DiskPlan::default()`;
`template_for` silent Global fallback; `cli` shim help-code mapping;
`TempDir::{absent,at,Drop}` reservation/clear/leak promises;
`fs-identity` zero-index and all-equal fallbacks; diagnostics seam
stale-record merge (test-only). Note the chunk-window exact-max `16`
untested boundary under C-07 — pin it here if the area is touched anyway.

## Plan (commits, one per crate/leaf)

1. **value-ranges (C-07):** require coherent bounds at construction where
   the API allows, and define NaN behaviour (never `InRange` for NaN —
   reject or return out-of-range-lowest-severity per existing error
   idiom). Add the chunk-window exact-16 boundary test.
2. **log filter (C-08a):** invalid fallback string → safe static fallback
   (or a returned error if the signature can change without churn) —
   never panic after warning. Callers pass valid names today; keep them
   working byte-identically.
3. **PlanDocument (C-08b):** replace `expect` with the `DiskPlan::new`
   coverage invariant enforced in the type (constructor refuses/default
   rejected) or a fallible `new`; binary publisher path unchanged.
4. **template_for / shims (C-08c/d):** exhaustive match with an
   unreachable-by-type design (or loud failure) for future `Region`
   variants; shim help-code mapping pinned by test for the
   no-caller-today case, code unchanged unless validation shows a caller.
5. **TempDir (S-12):** `absent` reserves its name at the use site
   (create-new semantics like `new()`); `at()` surfaces removal failure
   or redefines its promise honestly (check its one capture caller —
   task 38 owns callers; keep leaf change compatible); `Drop` leak on
   failure is at minimum not silent in test logs where cheap.
6. **fs-identity (S-15):** zero file-index on Windows filesystems →
   caller-visible "unknown" distinct from a real shared identity where
   the API can express it; no-primitive platforms' `Ok(1)` link count
   documented at the API as unmeasured (callers treating `Some(1)` as
   measured must be audited — lock is protected by path identity,
   negative lines 1134–1137).
7. **Diagnostics seam (S-16):** test-only; sweep stale owner records on
   `take()` or key by run, and guard the `Drop`-time `with` against
   teardown panic. No production behaviour change.

## Validation

- Each touched leaf's suite via `cargo nextest run -p <crate>`, then
  `cargo nextest run -p girpr` subsets for log/report paths; clippy.

## Out of scope

- Redesigning TempDir/diagnostics beyond the contract fixes above,
  lock identity redesign (task 32 — fs-identity API changes must keep the
  lock's swap check working; coordinate if both land in one checkpoint).
