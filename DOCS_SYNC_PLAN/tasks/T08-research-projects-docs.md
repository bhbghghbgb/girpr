# T08 — Research project docs

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Make the three research documentation trees self-consistent and honest about
their snapshot nature: availability rechecked, stale live-service measurements
removed or re-dated, duplicated findings folded into one owner, and evidence
preserved.

## Findings references (read only these)

- `FINDINGS.md` §7 — research trees, stale sizes, generated derivatives,
  golden fixtures, handoffs.
- `FINDINGS.md` §8 — external link inventory.
- `FINDINGS.md` §9 — reference-project pins (same citation convention as T02).
- `FINDINGS.md` §10 — volatility rules.

## Boundary / approach

Owns all `.md` under `tools/scripts/` (`persistent-launch-research/`,
`persistent-sophon-research/`, `sophon-minimal-research/`, including `README.md`,
`PROCESS.md`, `notes/`, `notes-short/`, `logs-short/`, `snapshots-short/`,
`samples/`, `FINDINGS.md`, `CHANNELS.md`). Does not edit `docs/` (T02) or code.
Test/infra READMEs belong to T10.

- Check the extra repos and deepwiki links at
  `persistent-sophon-research/README.md:291-293` (not checked when this package
  was written) plus every URL in §8. Record outcomes once, do not restate them
  in each note. Keep the `bt.t-ru.org/ann` non-live caveat intact.
- Re-check the raw metadata URLs; the recorded sizes at `README.md:63-64` are
  stale (920 B → 742 B, 13211 B → 8366 B). Re-date or remove numbers that are
  presented as current; keep numbers that are the experiment's result.
- Respect the "recorded measurement, not current value" framing already in
  `FINDINGS.md:3-5` and the snapshot dates. **Do not delete a measured number
  merely because it is a number.**
- **Generated derivatives are not editable sources:** `notes-short/**`,
  `logs-short/**`, `snapshots-short/**` and `FINDINGS.md` (a condensed copy of
  `README.md` + `CHANNELS.md`). Fix the owner or regenerate; never hand-patch a
  derivative. `samples/FIXTURES.md` bytes are deterministic under the committed
  test key, not volatile.
- Fold duplicated findings into one maintained doc per research project where
  safe; do not copy a correction into three places.
- Convert the prose line pin at `sophon-minimal-research/README.md:212`
  (`src/repair/phases/post.rs:147`) into a symbol search.
- Leave `tests/fixtures/**/samples/*.json` and `dispatch_fields.txt` byte-identical.
- Report the five research → `docs/02`/`03` handoffs (§7); do not edit `docs/`.

## Guardrails

- No fixture bytes, captured URLs, generated derivatives edited by hand, code
  changes or invented revisions. No submodule updates.

## Proposed commit breakdown

1. `docs: recheck research external references and fix dead links` — availability.
2. `docs: re-date stale measurements and fold duplicated findings` — rewrites.
3. `docs: fix research citation pins and cross-links` — symbol searches, pointers.

## Validation

- Every external URL in scope resolves or is explicitly marked dead/pinned; no
  hand-edited derivative in the diff; golden fixtures byte-identical.
- The five handoffs are reported and either decided by T02 or deferred.

## Done when

Each research tree has one owner per finding, measurements are labelled, and
availability claims are current.
