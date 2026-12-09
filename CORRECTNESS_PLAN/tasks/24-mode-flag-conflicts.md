# 24 — Contradictory mode flags are a usage error

- **Report:** C-01, lines 429–438. Guardrails: negatives, lines 1081–1083,
  1122–1130.
- **Goal:** `--check-only`, `--purge-only` and `--print-plan` are mutually
  exclusive operations: combining any two is a usage error (exit 1) at parse
  time instead of silently precedence-resolving into a different operation
  than the operator asked for. `--dry-run` keeps composing with each, as it
  genuinely does today.

## Validate first

Re-read the flag declarations in `src/cli.rs` (no `conflicts_with`), the
pipeline short-circuits in `src/repair/mod.rs` (`--print-plan` early return,
check-before-purge ordering, delete-ceiling filtering under check-only).
Probe the three pairs plus the triple, and `--dry-run` combined with each
single mode, recording exit code + whether any checking/purging/printing —
let alone deleting — actually happened.

## Plan (commits)

1. **Conflicts at parse:** declare the three-way mutual exclusion in clap
   (`conflicts_with` / arg group), so combinations fail as usage errors
   before any pipeline stage runs. Verify error text/exit class matches
   the repo's clap-error mapping (usage 1, negative line 1122–1124) — if
   the conflict error needs a shim tweak in `crates/cli`, keep it minimal
   and note the interaction with task 35's shim item.
2. **No pipeline reliance:** after the parse-level guarantee, the pipeline
   ordering in `mod.rs` may stay (defence in depth for library callers who
   bypass clap — check whether `RunCtx` flags can still be set
   contradictorily via the resume-record path; if yes, validate there too
   via task 26's territory and say so).
3. **Tests:** binary-level (contracts/`cli_contract`-style) cases: each
   conflicting pair/triple → exit 1, no side effects; each mode alone →
   unchanged; `--dry-run` with each single mode → unchanged. Update the
   help text if it implies combinability; help snapshot
   (`tests/cmd/help.trycmd`) updated in the same commit if it changes.

## Validation

- `cargo nextest run -p girpr` CLI/contracts subsets; `cargo nextest run -p
  girpr --test contracts`; clippy.

## Out of scope

- `--resume`/`--fast-resume` conflict rules (already correct, negative),
  other flag-pair semantics.
