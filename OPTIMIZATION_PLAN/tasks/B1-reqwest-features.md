# B1 — Build: trim reqwest defaults (charset/http2/json, aws-lc TLS) out of the shipped graph

- Source: `docs/07-optimization-research.md` lines 238-265 (§2 B1). The orchestrator points the implementing session at this file plus that report section; read the section first, then revalidate every claim against current code — the report is static evidence, not ground truth.
- Priority / size / risk (report estimates — revalidate): high (directional), concentrated in cold builds / L / medium.
- Depends on: before B5 re-measurement; own checkpoint.

## Goal

Remove reqwest's default-feature drag (aws-lc-sys cmake C build, encoding_rs, h2) from the shipped girpr graph by declaring the features actually used, keeping `stream`/`json` needs and explicit `system-proxy` behaviour intact.

## Suggested commits

1. Commit 1 — feature trim: `default-features = false` with the used set declared at the workspace pin and/or consumers (drop charset/http2 where unused; keep system-proxy explicitly if retained).
2. Commit 2 — TLS provider swap away from aws-lc (native-tls/schannel on Windows per the report, or another justified provider), as its own revertable commit.

## Implementation plan

- Revalidate feature resolution for `-p girpr` (normal+build edges) and each inheriting consumer (root, app/fetch, tools/capture/http) before and after; capture the package-count diff (`cargo tree`/`metadata --locked`) for the reviewer return message.
- Prove charset is unused: no `Response::text()` on the relevant paths (bodies consumed raw / `from_slice`). If that proof fails, charset stays.
- Check the client builder's TLS/proxy options and whether dropping http2 (HTTP/1.1) is compatible with the real endpoints and the already-HTTP/1-only mocks; if evidence says http2 is needed, keep it and trim only the rest.
- Note the report's platform caveat (native-tls needs system OpenSSL on Linux; project is Windows-first) and reflect the chosen provider's support story in commit rationale — not in this plan's files.

## Out of scope / do not do

- Removing `system-proxy` behaviour silently (it is the one default with real behaviour).
- Replacing reqwest wholesale (out of scope; B6 notes url/icu stays until then).

## Validation

- `cargo check -p girpr` and checks for the other reqwest consumers; fetch/hyp tests.
- Before/after shipped-graph package counts in the return message (283-package baseline is the report's locked count — re-measure, do not trust it blindly).

## Stop / skip conditions

- Stop Commit 2 if the provider swap breaks a supported platform story; Commit 1 alone is still a valid landing. Stop the http2 trim alone if real-endpoint evidence requires http2.

## Standing rules (every task)

- The goal is the optimization outcome (performance/resource use, correctness of docs/code, run/build/test time, dedupe), not literal adherence to this file. Improvise where the current code proves a better shape — and state the deviation in the return message for the reviewer.
- Implementation must not reference this plan directory or the research report (no paths, task ids, or finding ids in code, comments, docs, tests, or manifest comments). The whole package and the report are deleted when orchestration ends; dangling references would break that. (Commit messages are not files, but keep them free of plan references too.)
- Validate against the current code before changing anything. If the finding is stale, already fixed, or the shape cannot be landed safely, stop, make no commits for that task, and return the evidence — the orchestrator marks it skipped.
- Never run the built girpr binary with the repo root (or `.`) as `--game-path`. Any probe or run must use a fresh temp directory as the game path, with `git status` checked before and after (see ORCHESTRATION.md).
- Report §5 negative findings (in the research report) are do-not-do territory for adjacent code — read the relevant bullets before touching nearby machinery.
- Run the repo gate appropriate to the touch (see README's Testing section: scoped check/clippy/nextest for touched crates, workspace gate when the touch is workspace-wide) and state exactly what was run in the return message. A docs-only task says so instead of running code gates.

## Return to the orchestrator

State: done / skipped (+evidence) / blocked (+question); commits made (the orchestrator passes identifiers to the reviewer — do not record them in files); validation actually run with results; deviations from this plan and why; follow-up suggestions (suggestions only — do not implement them here; the reviewer disposes).
