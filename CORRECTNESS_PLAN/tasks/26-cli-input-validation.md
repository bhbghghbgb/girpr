# 26 — Glob, audio-token and resume-record validation

- **Report:** C-04, lines 454–461; C-05, lines 462–467; C-06, lines 469–477.
  Guardrails: negatives, lines 1095–1099 (scope semantics), 1125–1130.
- **Goal:** operator inputs that can never match anything fail loudly
  instead of silently (especially `--exclude`, which fails open), audio
  tokens with stray whitespace mean what the operator typed, and hand-built
  resume records can't smuggle inconsistent explicitness/business rules.

## Validate first

Re-read `crates/filter` + `app/repair-plan/src/path_scope.rs` (empty,
`./`-prefixed, trailing-slash, `//` pattern shapes; include-side usage-error
mitigation vs exclude-side silence), `src/cli.rs` audio token comparison
vs `Level::parse` trimming precedent, and the `--resume` record
cross-field handling (`audio_explicit`, `repair_mode_explicit`,
`plan_out_requested`, recorded mode validity). Probe each shape before
fixing; check what typed `--audio none` guarantees that hand-built records
break.

## Plan (commits, one sub-item each)

1. **Glob shapes (C-04):** reject (usage error) or normalise — pick per
   shape by least surprise: empty pattern → error (both sides);
   `./`-prefix and `//` → normalise or error consistently for include and
   exclude; trailing-slash directory forms → error with a hint, since they
   match neither the dir nor its children today. The rule must be
   symmetric: `--exclude` gets the same validation `--include` effectively
   has via matched-nothing. Keep canonical-rel matching semantics and
   ASCII folding (negatives) untouched.
2. **Audio tokens (C-05):** trim tokens before comparison/normalisation
   (caller trims, per the audio-language crate's documented contract),
   fail-closed unknown-language errors unchanged for genuinely bad tokens.
3. **Resume record consistency (C-06):** validate cross-field invariants
   when loading a record: explicitness bits consistent with values
   (`audio=[] & explicit=false` → autodetect is the bug-shaped case;
   `repair_mode` with `explicit=false` still applies mode but must not
   suppress/affect SUMMARY keys incoherently — validate or normalise with
   a warning), recorded mode must be a known value, `plan_out_requested`
   consistent with recorded output-affecting fields per the resume matrix
   (negative lines 1125–1127). Product-written records must round-trip
   unchanged — test that first.
4. **Tests:** table-driven per shape incl. exclude-side failures;
   whitespace audio tokens; inconsistent hand-built records → usage error;
   chunk-window exact-max boundary (report C-07 note) only if touched
   naturally here — otherwise leave to task 35.

## Validation

- `cargo nextest run -p girpr` CLI subsets, `crates/filter` and
  repair-plan scope suites; clippy per touched crate.

## Out of scope

- Scope semantics redesign (empty=open, exclude-beats-include, `*` crosses
  `/` — all pinned negatives), resume fingerprint/completeness (negative).
