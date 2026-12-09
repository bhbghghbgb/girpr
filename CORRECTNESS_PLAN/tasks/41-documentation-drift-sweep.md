# 41 — Documentation drift sweep and cross-cutting pattern re-grep

- **Report:** D-01…D-11, lines 845–891; cross-cutting observations, lines
  1235–1247. Runs last: many D-items describe consequences of behaviours
  tasks 01–40 change, so most should already be fixed — this task verifies
  that, fixes what remains, and greps for the three recurring shapes in
  whatever code the earlier tasks didn't touch.
- **Goal:** surviving docs (README, REPAIR_FLOW, docs/01–06, tools READMEs,
  DESIGN-NOTES) describe the post-orchestration code accurately, and a fresh
  grep for the report's recurring shapes finds no unrecorded instances.

## Validate first

Work D-01…D-11 one by one against current docs *and* current code. Several
are already resolved by earlier tasks (e.g. D-01 by task 37, D-04 by task
34's area, D-06 partly by task 39, D-11 partly by task 27) — check
`STATE.md` notes and verify in-tree before editing; an item found already
correct closes with no change. For items still wrong, fix the doc side
unless the doc is the contract (A5: README machine contracts outrank) and
the code is wrong — code fixes discovered here are follow-up suggestions
for the orchestrator, not silent edits in a docs task, unless trivially
the same line.

## Plan (commits, grouped by document)

1. **README.md:** runner-safety claim (D-01) once task 37's outcome is
   known; `repair_machinery` binary claim (D-02); unsafe-env test count
   (D-03); sync-cache literal-pin claim (D-06, per task 39's outcome);
   stale-sweep ceiling wording (task 19 changed the contract — if 19
   didn't update it, do it here); anything tasks 16/17/22/31 decided that
   touches user-visible promises.
2. **docs/01–06:** keep-set list (D-11), test-root descriptions and
   build.rs claim (D-05), transient-file and function-name/location errors
   (D-06), `limit=` example (D-07), `CHUNK_FETCH_WINDOW` location (D-06).
3. **REPAIR_FLOW.md / tools docs / comments:** lookup-table mislinks
   (D-09), sync DESIGN-NOTES claim (D-10), bridge-test header (D-08),
   test-file header comments that contradict the harness they sit in.
   Doc comments in `summary.rs` (D-04) if task 34 didn't already fix.
4. **Cross-cutting re-grep (lines 1237–1247):** search the tree for the
   three shapes — check-after-allocate (size validated after buffering/
   allocation), exact-string identity where the filesystem folds case
   (equality/`HashSet` on paths without `path_key`), and
   documented-but-unpinned dialects (behaviour described in comments/
   READMEs with no test). New instances beyond the report's list →
   follow-up suggestions with locations; do not implement them inside this
   docs task. The negatives sections mark where each shape is already
   handled correctly — re-check those spots still hold after tasks 01–40.
5. **Final consistency:** `STATE.md` follow-ups from earlier tasks that
   were "docs later" items are all either done here or explicitly dropped
   with a note; no task's promised doc sync is left dangling.

## Validation

- Docs build/links are not CI-gated in-tree beyond help snapshot — run
  `cargo nextest run -p girpr --test contracts` (help snapshot) if any help
  text changed; otherwise a grep-based self-check listing each D-item's
  disposition in the session summary. This task changes no behaviour.

## Out of scope

- New documentation, restructuring docs, implementing re-grep findings
  (follow-ups phase, ORCHESTRATION.md §7), touching
  `docs/07-correctness-research.md` itself.
