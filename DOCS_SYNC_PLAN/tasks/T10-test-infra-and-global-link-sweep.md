# T10 — Test/infra docs and global link sweep

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Close the documentation surface not owned by earlier tasks: test and infra
READMEs, plus a workspace-wide external-reference and citation integrity pass
that catches links no single task owned.

## Findings references (read only these)

- `FINDINGS.md` §7 (test/infra slice) — `tests/scripts/` and `tests/fixtures/`
  READMEs.
- `FINDINGS.md` §8 — external reference inventory and availability outcomes.
- `FINDINGS.md` §10 — cross-cutting risks and volatility rules.

## Boundary / approach

Owns `tests/scripts/**/*.md`, `tests/fixtures/**/README.md`, and the workspace-
wide sweep of external URLs, relative links and citations in any doc or comment
not already finalized by T01–T09. Does not re-open a completed task's files
except to fix a broken link found by the sweep (record the fix in the report).

- Revalidate `tests/scripts/io-profile/README.md` and fixture READMEs against
  the scripts/files that exist; remove stale counts. Keep
  `tests/fixtures/persistent_inputs/README.md:9-11`'s statement that recorded
  URLs are capture evidence, not live endpoints.
- Sweep every external URL in the workspace: dead links are repaired to the
  live canonical location, archived with an explicit archive URL, or removed
  with their information folded into a local doc. Never leave a silent 404.
- Check branch/SHA-pinned links against the upstream default branch head; update
  only when the file still exists and the claim still holds. Keep a pin with a
  one-line reason when it is the only support for a claim.
- Prefer targeted symbol searches over line numbers; flag any surviving count,
  line pin or live measurement in a maintained doc for the final sweep.
- Verify every relative link and markdown anchor after earlier tasks' rewrites,
  moves and folds; fix dangling pointers.
- Do not edit fixture bytes, captured URLs, generated derivatives, code or
  submodules.

## Guardrails

- Docs and comments only; no behavior, golden output, test names or fixture
  bytes. No invented hash, URL, version or line number.

## Proposed commit breakdown

1. `docs: revalidate test and infra READMEs` — `tests/scripts`, `tests/fixtures`.
2. `docs: repair workspace-wide external references` — link fixes only.
3. `docs: fix dangling relative links left by earlier rewrites` — pointers only.

## Validation

- Every external URL in the workspace resolves or is explicitly marked
  dead/pinned; no dangling relative link or anchor remains after the sweep.
- `cargo check --workspace --all-targets --all-features`,
  `cargo clippy --workspace --all-targets --all-features` and
  `cargo nextest run --workspace` green.

## Done when

The whole documentation surface is link-clean, and any remaining exception is
recorded in the report with its reason for the final sweep.
