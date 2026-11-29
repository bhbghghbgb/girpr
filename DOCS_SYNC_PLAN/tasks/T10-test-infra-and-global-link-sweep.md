# T10 — Test/infra docs and workspace-wide link integrity

> Temporary plan: these files and `FINDINGS.md` are deleted at completion. Do
> not reference them from code or permanent docs. Validate every claim against
> the current tree before editing; stop if the task is stale or blocked.

## Goal

Close the documentation surface that no earlier task owned, and reconcile all
external references workspace-wide before the final changes review sweep. This
task is the integration point: it verifies that the authority decisions made by
T01–T09 produced a workspace where no link is dead, no relative path is broken,
and no shared fact has two different values.

## Findings references (read only these)

- `FINDINGS.md` §8.2 — unpinned GitHub links, release-repo URLs, search queries,
  issue references, the split Python URL and nextest/tracing links.
- `FINDINGS.md` §8.3 — live endpoint URLs and deliberately redacted placeholders.
- `FINDINGS.md` §8.4 — no-URL citations of reference-project files.
- `FINDINGS.md` §10 — cross-cutting risks and contract surfaces.
- `FINDINGS.md` §1–§7 — authority rankings, for the cross-document check.

## Boundary / approach

This task owns `tests/scripts/io-profile/README.md`,
`tests/fixtures/persistent_inputs/README.md`, the documentation value of
`.config/nextest.toml` (its releases URL and comments), and any external
reference not explicitly owned by T01–T09. It may make small cross-document
corrections in other files to fix a broken link or a two-valued shared fact,
but a structural change that belongs to another subsystem becomes a follow-up
instead of a new implementation batch here.

- **Test/infra docs.** Revalidate the profiler README's script paths, output
  paths, CSV names and host-specific examples (`tests/scripts/io-profile/
  README.md:18–24,32–41,46–51,59–60,69,79–99`); fix only what is demonstrably
  wrong. Keep `tests/fixtures/persistent_inputs/README.md:5–6` pointing at
  `FIXTURES.md` as digest authority.
- **Availability sweep.** Build a complete table of distinct external
  references from §8.2–§8.3 and actually check each: `.gitmodules` clone URLs;
  the seven unpinned GitHub links in the Sophon research README; nextest
  releases; five tracing issue/PR links; the raw release-repo metadata URLs and
  their fixture copies; the dispatcher/HYP/getBuild/manifest examples; and
  `http://bt.t-ru.org/ann`. Distinguish live, redirected, moved, dead and
  deliberately redacted. Update only where a checked replacement exists; a
  dead reference is either replaced, archived with an explicit archive URL, or
  folded into the local doc with its information preserved.
- **No-URL references.** Check the plain-text GitHub search queries and issue
  references (Sophon research README `:255,270–275`, launch notes issue #19),
  the split release URL in `fetch_metadata.py:43–44`, and any reference-project
  path left over from §8.4. Do not edit fixture JSON bytes to change a URL
  that is captured evidence; add an explanatory note instead.
- **Cross-document consistency.** Walk the authority map in §1 and §7 and check
  that duplicate statements of CLI defaults, exit codes, SUMMARY keys, schema
  version, row counts, marker names, cache version and shared-leaf ownership
  now say the same thing everywhere. Fix small mismatches in place; record a
  follow-up for a subsystem-level disagreement.
- **Link hygiene.** Verify all relative Markdown links and anchors in the
  workspace still resolve after the earlier rewrites, including links into
  renamed or folded documents. Confirm no document is orphaned by a fold.

## Guardrails

- Fixture bytes and captured URLs as evidence are not rewritten; neither is
  behaviour, CLI/golden output, cache schema or test names.
- Do not hand-edit generated `*-short/` extracts to change a fact.
- Do not invent a replacement URL or revision. Unverifiable items stay and are
  reported with the reason.
- Apply `README.md` § "Volatility policy": the availability table belongs in
  the implementor's report, not in a new permanent link inventory that would
  start rotting on day one. Fix links in place, prefer semantic anchors and
  targeted searches over `path:line` pointers, and do not add counts or file
  inventories to docs as a way to describe a stable rule.
- No references to this plan package or `FINDINGS.md` may be introduced.

## Proposed commit breakdown

1. `docs(tests): revalidate the I/O profiler and fixture READMEs` — infra docs.
2. `docs: reconcile external references across the workspace` — the availability
   table and every actual link/revision fix in one reviewable unit.
3. `docs: converge cross-document facts and anchors` — small consistency fixes
   only; structural disagreements become follow-ups.

## Validation

- The implementor's report contains one status line per distinct external
  reference, with the checked result; no "assumed live" entries.
- A workspace-wide relative-link check finds no dangling target or broken anchor.
- `cargo check --workspace --all-targets --all-features`, `cargo clippy` and
  `cargo nextest run --workspace` are green; no contract or fixture change.

## Done when

Every external reference has a checked outcome, every relative link resolves,
shared facts have one value across the workspace, and the tree is ready for the
single final changes review sweep described in `ORCHESTRATION.md` §9.
