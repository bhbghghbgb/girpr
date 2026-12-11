# B9 — Build: small-fry manifest trims — each a separate trial, land only what pays

- Source: `docs/07-optimization-research.md` lines 378-397 (§2 B9). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): tiny each / M (grouped trials) / low (chrono/futures) to medium (zstd legacy, rsa).
- Depends on: after B1/B2/B4a so attribution is clean; coordinate with B10 (no double-claiming the tracing-subscriber item).

## Goal

Run each listed micro-trim as its own trial (unused futures dev-dep, futures->futures-channel narrowing, chrono default trim, zstd feature caution, rsa defaults experiment) and land only those that measurably trim without breaking their package.

## Suggested commits

1. One commit per landed trim, each revertable alone; skipped trials leave no trace except the return-message list for the reviewer.

## Implementation plan

- For each item, revalidate the report's usage evidence first (e.g. grep the claimed-unused dev-dep; confirm chrono consumers add only `clock`; confirm no dict-builder usage for zstd).
- Zstd caution: legacy-frame decompression of old game artifacts is a real risk — that feature stays unless evidence proves it dead; when in doubt skip.
- RSA caution: defaults pull pkcs8 needed only in tests — one experiment, test-suite verdict decides.

## Out of scope / do not do

- Bundling trials into one manifest commit.
- The redundant tracing-subscriber declaration item (that belongs to B10 combined with the leaf feature declaration).

## Validation

- Per-package check + its tests for each landed trim; workspace metadata parses.
- Before/after tree evidence in the return message where a graph change is claimed.

## Stop / skip conditions

- Any item that breaks its package or cannot show a graph/build saving is skipped, with the reason returned.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
