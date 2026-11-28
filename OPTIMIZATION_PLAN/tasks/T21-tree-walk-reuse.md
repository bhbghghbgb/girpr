# T21 — Carry the path set forward instead of re-walking trees

> Temporary plan: these files and the report are deleted at completion. Do not
> reference them from code or permanent docs. Validate every claim against the
> current tree before editing; stop if the task is stale or blocked.

## Goal

Remove redundant directory traversals in close-out and verify by carrying the
collected path set forward, while keeping the late-file detection that one walk
deliberately provides.

## Report references (read only these)

- `docs/07-workspace-optimization-research.md:436-443` — F43, the repeated walks
  and the `a16_scoped` exception.
- `docs/07-workspace-optimization-research.md:28-33` — A3, membership findings
  and proof output are contracts.

## Boundary / approach

`tools/capture/src/emit/index.rs:286-375` walks once for `write_manifest_files`
(`closeout.rs:172`); `membership_findings` (`index.rs:638-698`) walks again and
builds two `BTreeSet<String>` of cloned paths; `a16_scoped` (`:562`) walks a
third time; `verify/report.rs:150` walks for findings and `:184` builds a chunk
index separately. Carry the path set forward to remove two traversals.

The report is explicit that `a16_scoped` must keep re-walking to catch files
that appeared after the first pass, and that the digest re-read is the proof.
Do not collapse that walk. Reuse the paths it collects for the chunk index
where that does not change the proof.

## Guardrails

- Late-file detection stays intact; a file added mid-run is still covered by
  A16.
- Membership findings and chunk-index output are byte-identical.
- The digest re-read remains the proof, not a cached result.
- No references to this package or the report.

## Proposed commit breakdown

1. Carry the collected path set into `membership_findings` and the chunk index.
2. Keep `a16_scoped`'s re-walk and add a late-file regression test.

## Validation

- Relevant `cargo nextest run` targets for capture are green, including A16
  scoped tests.
- Count tree traversals before/after on a large fixture.
- A fixture that adds a file after the first walk is still detected by A16.
- Findings output is byte-identical.

## Done when

Two redundant traversals are removed, `a16_scoped` still re-walks for late
files, and all findings are unchanged.
