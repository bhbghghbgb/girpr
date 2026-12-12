# Docs overhaul orchestration — state

Committed checklist state. The orchestrator is the only writer, in separate
STATE-only commits (task -> `pending review` right after its implementer
returns; batch outcomes after each checkpoint review). Statuses: `todo` ·
`pending review` · `done` · `skipped` (stale/blocked premise, reason noted) ·
`reverted` (reviewer undid it; not retried unless a triaged follow-up
re-scopes it) · `blocked` (needs a decision; question in persistent notes).

Standing context (full text in ORCHESTRATION.md): never run the built girpr
binary with the repo root or `.` as `--game-path` — fresh temp directory
only, `git status` before/after, and if game artifacts unexpectedly appear
at the repo root, stop the writer and record it under Persistent notes.
Standing docs rules (full text in ORCHESTRATION.md): separate user docs from
dev/agent docs (tool manuals may be technical — the tools are dev tools for
the main projects); no volatile content in living docs where unnecessary
(test counts, line numbers, before/after results, counts, dates) except
where necessary such as a dated example (live API result); reference-project
claims always carry a specific commit hash (plus line numbers where a
focused scope is wanted) and a GitHub link; a complete rewrite is allowed —
no obligation to keep current structure or backwards compatibility. No
session mechanics/identifiers, dates, machine data, or change-history
narration in this file. Implementation must not reference this directory or
the research report; both are deleted at the end.

## Tasks (execution order; dependencies noted in each task file)

| # | Task | Status | Note |
|---|---|---|---|
| 1 | [T01](tasks/T01-structure-citation-index.md) | done | CP1 review: sound as landed |
| 2 | [T02](tasks/T02-girpr-readme-split.md) | done | CP2 review: sound as landed |
| 3 | [T03](tasks/T03-girpr-single-owner-dedup.md) | done | CP3 review: sound, one contained reviewer fix |
| 4 | [T04](tasks/T04-girpr-asbuilt-specs.md) | done | CP4 review: sound, one contained reviewer fix |
| 5 | [T05](tasks/T05-girpr-evidence-chunk-panic.md) | done | CP5 review: sound, one contained reviewer fix |
| 6 | [T06](tasks/T06-repair-flow-atlas.md) | done | CP5 review: sound, one contained reviewer fix |
| 7 | [T07](tasks/T07-gircap-spec-plan.md) | done | CP6 review: sound as landed (sweep commit also confirmed) |
| 8 | [T08](tasks/T08-gircap-schema-owner.md) | done | CP7 review: sound as landed |
| 9 | [T09](tasks/T09-gircap-single-owner-dedup.md) | done | CP8 review: sound, one contained reviewer fix |
| 10 | [T10](tasks/T10-bridge-spec-alignment.md) | done | CP9 review: sound as landed |
| 11 | [T11](tasks/T11-gircap-differ-tools.md) | done | CP9 review: sound, one contained reviewer fix |
| 12 | [T12](tasks/T12-girsync-readme.md) | done | CP10 review: sound, one contained reviewer fix |
| 13 | [T13](tasks/T13-girsync-design-cachejson.md) | done | CP11 review: sound as landed |
| 14 | [T14](tasks/T14-research-freeze.md) | done | CP12 review: sound, one contained reviewer fix (sweep commits confirmed) |
| 15 | [T15](tasks/T15-fixtures-io-profile.md) | done | CP13 review: sound as landed |
| 16 | [T16](tasks/T16-reference-citations.md) | done | CP14 review: sound, one contained reviewer fix |
| 17 | [T17](tasks/T17-crate-headers-manifests.md) | done | CP15 review: sound as landed |
| 18 | [T18](tasks/T18-volatile-sweep.md) | done | CP16 review: sound as landed |
| 19 | [T19](tasks/T19-anchors-links.md) | done | CP17 review: sound as landed |
| 20 | [T20](tasks/T20-index-final-polish.md) | done | CP18 review: sound as landed (final review) |

## Review checkpoints

| Checkpoint | Tasks | Status |
|---|---|---|
| 1 — structure/citation decision (alone) | T01 | done |
| 2 — girpr README split (alone) | T02 | done |
| 3 — girpr single-owner dedup | T03 | done |
| 4 — as-built specs 03/04 (alone) | T04 | done |
| 5 — evidence/chunk/panic + atlas | T05, T06 | done |
| 6 — gircap spec/plan (alone) | T07 | done |
| 7 — gircap schema owner | T08 | done |
| 8 — gircap dedup web (alone) | T09 | done |
| 9 — bridge alignment + differ tools | T10, T11 | done |
| 10 — girsync README (alone) | T12 | done |
| 11 — girsync design notes/cache-json | T13 | done |
| 12 — research freeze (alone) | T14 | done |
| 13 — fixtures/io-profile | T15 | done |
| 14 — reference citations (alone) | T16 | done |
| 15 — crate headers/manifests | T17 | done |
| 16 — volatile sweep | T18 | done |
| 17 — anchors/links (alone) | T19 | done |
| 18 — final index + final review | T20 | done |

## Warnings sweeps

- [x] After T06 (girpr core landed)
- [x] After T13 (all three projects' content landed)
- [x] After T17 (crate headers/manifests landed)
- [x] Final sweep before deletion (mandatory)

## Flaky tests

None recorded. Entries: test name, symptom, reproduction evidence,
investigation outcome. Pre-existing flakiness is fixed independently (see
ORCHESTRATION.md) — record it here when found, do not silently retry past it.

## Follow-ups

Unevaluated suggestions land here short, from implementer/reviewer returns;
dispositions are set only by checkpoint review or triage. Format:
`- [follow-up] <one-line technical suggestion> (from: <task/checkpoint id>; disposition: unevaluated | accepted | rejected | deferred — <one-line reason>)`.
Triage batches accepted items before any is implemented; it may also delete
follow-ups to prevent run-away. Triage after the main list (all 20 tasks +
18 checkpoints done) ordered four implement-now batches:
- F1 Discard help/rustdoc peak-disk fix + trycmd — done (review: sound)
- F2 Docs pointer-ify + shipped-surface naming line — done (review: sound)
- F3 Atlas ceilings stale-sweep state — done (review: sound)
- F4 Comment/script truth fixes (probe headers, mutation HEAD, COR labels, ini path, open.rs pointers) — done (review: sound)
All other open items dispositioned at triage below (reject / defer-drop with living-doc records).
- [follow-up] Final polish retire the docs index transition paragraph and current-vs-ratified-home column once all moves land (from: T01; disposition: accepted — landed at final polish: columns and paragraph retired).
- [follow-up] Each move commit updates inbound anchors, including the runtime-read spec path in the capture emit selfcheck, and runs that consumer's checks (from: T01; disposition: accepted — landed across all move tasks under the ratified anchor rule).
- [follow-up] Add a root-README pointer to the docs index during the README split (from: T01; disposition: accepted — landed during the README split).
- [follow-up] Evidence doc's successor should point to the index-owned citation rule rather than restating it (from: T01; disposition: accepted — landed in the evidence successor).
- [follow-up] Final polish add the bundle-differ manual to the layout diagram/manuals prose and harmonize the index Home/Ratified-home column headers (from: CP1; disposition: accepted — landed at final polish: manual added to diagram/prose; header harmonization moot, columns retired).
- [follow-up] Retarget docs/01-04 references to the slimmed manual's moved sections (Machine contracts/Testing/Logging/Entry) and the docs/04 deferral target to the new girpr dev-docs homes (from: T02; disposition: accepted — landed across the owning tasks, deferral retargeted by the as-built specs task).
- [follow-up] Retarget atlas README pointers (Machine contracts, Fast resume, Entry points) to the new girpr dev-docs homes, update the development phase-glue inbound link when the atlas moves, and dedup the action graph against atlas §3 (from: T02; disposition: accepted — landed: diagram ownership to atlas, graph deleted to pointer, atlas moved with retargets).
- [follow-up] Refresh tools/sync README shared-leaf authority pointer to the development entry-point map (from: T02; disposition: accepted — landed in the girsync README rewrite).
- [follow-up] Refine remaining generic "see README" code comments that still resolve in the slimmed manual (from: T02; disposition: accepted — landed in the anchor pass for girpr sites).
- [follow-up] Fix the Discard mode rustdoc/help-text peak-disk claim to match the DiskPlan estimate/test (growth-sized peak, never a second copy), updating the pinned help output with it (from: T03; disposition: accepted — triage batch 1).
- [follow-up] When the atlas moves, verify its whole-run diagram against current pipeline code for the summary-level edges owned by its ceiling/exit sections (from: T03; disposition: accepted — landed at the atlas move: diagram edges verified and fixed against pipeline code).
- [follow-up] Pointer-ify the persistent marker-block name list restated near-verbatim in the manual Persistent tier and machine-contracts (machine-contracts owns; manual keeps gist+pointer); the findings doc's evidence list is a different genre and stays (from: T03; disposition: accepted — landed triage batch 2, narrow: name enumeration only).
- [follow-up] Pointer-ify the chunk spec's dry-run per-pass statement duplicating the machine-contracts read-only modes section (from: T03; disposition: accepted — landed in the chunk-spec successor pass).
- [follow-up] Fold the atlas entry-point-table pointer (still aimed at the manual) into the atlas-move alignment pass (from: CP3; disposition: accepted — landed at the atlas move).
- [follow-up] Consider pointer-ifying the findings doc §4 verdict instance of the restated mirror-survival gist paragraph (from: CP3; disposition: accepted — landed triage batch 2, merged with the mirror-placement item).
- [follow-up] Move the two rewritten as-built specs to their ratified slug homes when a move task runs, updating inbound anchors including depth-relative code-comment links and section-number citations (from: T04; disposition: accepted — landed at final polish moves with anchor/heading retargets).
- [follow-up] Fix the findings doc's stale "Rust module plan" name for the implementation doc (from: T04; disposition: accepted — landed in the findings successor pass).
- [follow-up] Convert the implementation doc's provenance labels to full pinned citations (from: T04; disposition: accepted — landed in the citation task: verdict claim pinned in place, table labels remain declared non-citation pointers per the ratified rule).
- [follow-up] Drop the redundant speed-limiter clause from the implementation doc §1 layout sentence, whose single not-shipped list now owns that claim (from: CP4; disposition: accepted — landed at final polish).
- [follow-up] Bulk reference-citation conversion now has its structural prerequisite (index pointer in place, five-project list correct) (from: T05; disposition: accepted — landed in the citation task).
- [follow-up] When the Rust-implementation doc moves to its ratified home, its links to the findings/chunk successors become same-folder links (incl. the plain-text section reference in the findings successor becoming a link) (from: T05; disposition: accepted — landed at final polish move).
- [follow-up] At research freeze, decide whether historical findings-doc mentions inside the archived research trees get a forwarding note (from: T05; disposition: accepted — landed at freeze: bodies stay byte-true, archive index forwards historical mentions; editing frozen records rejected).
- [follow-up] Add the stale-sweep ceiling refusal as a state in the atlas ceilings diagram, whose detail owner currently omits it (covered by the whole-run/execute diagrams) (from: T06; disposition: accepted — landed triage batch 3).
- [follow-up] When the Rust-implementation doc moves to its ratified home, its atlas links become same-folder links (from: T06; disposition: accepted — landed at final polish move, merged with the T05 same-folder item).
- [follow-up] Development doc still cites the interim scope-limitations location; update when that doc moves (from: T06; disposition: accepted — landed at final polish move).
- [follow-up] Link-ify the backticked machine-contracts path in the atlas whole-run diagram intro (cosmetic style) (from: CP5; disposition: accepted — landed at final polish).
- [follow-up] Pointer-ify the findings successor's mirror-placement restatements of the machine-contracts purge mirror rule (from: CP5; disposition: accepted — landed triage batch 2 merged in part: §4 instance only, §3 first statement stays).
- [follow-up] Retarget remaining interim capture-doc links (artifact-schema/design-notes/bundle-differ) to their ratified homes in their owning later tasks (from: T07; disposition: accepted — landed: each doc moved by its owning task with same-commit retargets).
- [follow-up] Pointer-ify the spec decisions table mirroring the implementation plan's opening section (from: T07; disposition: accepted — landed in the dedup task: single home in implementation opening).
- [follow-up] Reconcile the spec's schema_version decisions-table row and volatile-field copies (still saying HostId is synthesised) onto the schema owner's corrected record (from: T08; disposition: accepted — landed in the dedup task).
- [follow-up] Disambiguate the bare capture_id glyph used for both namespaces in the schema §1 tree diagram (adjacent bullets already disambiguate) (from: CP7; disposition: accepted — landed triage batch 2).
- [follow-up] Shrink the bridge §10 shared-leaf enumeration to a girpr-side owner/pointer (not blindly to the gircap spec ownership row — the two enumerations cover different sets) (from: T09; disposition: accepted — landed in the bridge task with girpr-side manifests/entry-map pointers).
- [follow-up] Align or pointer-ify the bridge §4.4 catalog table duplicating the schema error-shape record; its volatile sentence is already code-correct and must not be "fixed" backward (from: T09; disposition: accepted — landed in the bridge task).
- [follow-up] Reword the bridge volatile capture-case count (from: T09; disposition: accepted — landed in the bridge task).
- [follow-up] Date-or-delete the undated measured live-evidence tables retained in the spec (from: T09; disposition: accepted — landed dated via the MEASURED corpus provenance in the volatile sweep).
- [follow-up] Name the gzip-threshold constant alongside its literal in the spec CLI section (from: T09; disposition: accepted — landed in the volatile sweep).
- [follow-up] Sweep remaining bare shorthand references to not-yet-moved docs in code comments (from: T10; disposition: accepted — landed in the anchor pass: zero bare shorthands remain; full interim filenames ride their move commits).
- [follow-up] Retarget fine-grained spec citations into the bridge spec if it is ever renumbered (from: T10; disposition: deferred — dropped beyond orchestration; conditional retarget rides the renumbering commit itself).
- [follow-up] Repoint or remove the armed-probe path against the current mock (from: T11; disposition: deferred — dropped beyond orchestration as a tooling investment decision; broken-state record survives in tools manual + differ doc).
- [follow-up] Delete the inert selfcheck prose blank and reconsider the Python differ's derived set once historical-search support for pre-fix emitters is dropped or scoped (from: T11; disposition: deferred — dropped beyond orchestration as a tool-horizon decision; rationale survives in differ doc).
- [follow-up] Fix the probe-count default stated in the probe test-file header comments to match the code default (from: T11; disposition: accepted — landed triage batch 4).
- [follow-up] Resolve HEAD to a short sha in the mutation tool so its documented default works (from: CP9; disposition: accepted — landed triage batch 4).
- [follow-up] Fix the sync manifest comment still describing the old auto-discovered test-suite layout (from: T12; disposition: accepted — landed with the crate-headers task's manifest pass).
- [follow-up] Fix the cache backup docstring crediting the wrong crate for the working name (from: T12; disposition: accepted — landed with the design-notes task's comment pass).
- [follow-up] Remove the empty untracked sync benches directory from the working tree (from: T12; disposition: accepted — landed: directory removed from working tree at final polish).
- [follow-up] Fix the sync manifest comment likewise crediting the cache with tempfile working names, in the same comment pass (from: CP10; disposition: accepted — landed with the crate-headers task's manifest pass).
- [follow-up] Record one consistent naming line for routine reference-project names in shipped crate descriptions (from: T17; disposition: accepted — landed triage batch 2, recorded in docs index citation rules).
- [follow-up] Date-stamp the bridge-suite timing figures on their next hand-run (or re-measure) (from: T18; disposition: rejected — premise evaporated at triage: bridge doc states no timing figures).
- [follow-up] Add a recoverable date to the design-notes historical perf finding (from: T18; disposition: rejected — premise evaporated at triage: girsync design-notes states no perf figure).
- [follow-up] Re-anchor the sync planner's temporal comments to planner invariants in a future comment pass (from: T18; disposition: rejected — comments already state phase-order invariants; rewording would be churn).
- [follow-up] Anchor the scope-limitations fixed-amount metadata claim in the machine-contracts metadata request set if the figure matters (from: T18; disposition: rejected — qualitative parenthetical with no figure to anchor).
- [follow-up] Move the four still-interim living docs to their ratified homes in their own move commits (from: T19; disposition: accepted — landed at final polish, each own commit with heading pass).
- [follow-up] Dispose of the COR test-label taxonomy in the chunk-reuse implementation file (from: T19; disposition: accepted — landed triage batch 4: labels deleted, sentences kept).
- [follow-up] Optionally spell the sync manual path in remaining in-tree "the README" comments for uniformity (from: T19; disposition: rejected — optional uniformity only; sites unambiguous).
- [follow-up] State the manifest-relative TOML exception in the docs index anchor rules (from: CP17; disposition: accepted — landed at final polish).
- [follow-up] Thread --force through cache-json publish so mid-import destinations survive without it (behavior change, out of docs scope) (from: T13; disposition: deferred — dropped beyond orchestration as a product decision; current semantics recorded in cache-json README).
- [follow-up] Pointer pass over the cache open/retain retention comments still restating bound semantics (from: T13; disposition: accepted — landed triage batch 4; open-specific rationale kept).
- [follow-up] Past-tense the docs index's archive-move sentence in a future living-docs pass (from: CP12; disposition: accepted — landed at final polish).
- [follow-up] Decide whether the sibling recorded summaries under the archive samples (byte-identical to tests-side copies) should also be deduped (from: T15; disposition: deferred — dropped beyond orchestration pending a freeze-policy amendment decision; archive index explains keeps).
- [follow-up] Note the canonical fixtures output path in the frozen generator's header via a future freeze amendment (from: T15; disposition: rejected — would break byte-true freeze discipline; archive index forwarding note already covers it).
- [follow-up] Convert the routine "(pinned checkout)" symbol+lookup code comments (12 files, largest cluster in the ini leaf) to the ratified pinned form or pointers (from: T16; disposition: rejected — premise satisfied at triage: sites already carry symbol+checkout path+lookup, the ratified routine form).
- [follow-up] Convert or point the bare one-line reference-parity mentions scattered in code comments (from: T16; disposition: accepted — landed triage batch 4 narrow: ini leaf site only, purge site already covered in-file).
- [follow-up] Decide the routine format-name/data mentions (dispatch metadata constants, vendored proto header, crate descriptions, captured fixture URLs) under the citation rule (from: T16; disposition: accepted — landed triage batch 2 merged naming line in docs index).
- [follow-up] Name the launcher in the implementation doc provenance cell that currently says only "the launcher" (from: CP14; disposition: accepted — landed triage batch 2).
- [follow-up] Rename the schema §13 patchmaps heading glyph for consistency with the §1 tree (from: F2; disposition: deferred — frozen heading anchors; separate coordinated change only, cosmetic).
- [follow-up] Tidy the duplicated Collapse path list within the ini leaf doc comment (paths now at first mention and in later See list) (from: F4; disposition: deferred — dropped beyond orchestration; cosmetic redundancy only, paths accurate).
- [follow-up] Record one consistent line for routine reference-project naming in shipped crate descriptions (from: T17; disposition: accepted — landed triage batch 2, duplicate of the naming-line item).
- [follow-up] Sweep remaining generic/root-relative doc pointers in manifests and headers in the later comment-anchor pass (from: T17; disposition: accepted — landed manifest-relative in the anchor pass, all resolve).
- [follow-up] Dispose of the three kept notes-short summaries (fold their unique numbers into surviving notes, or accept losing them) (from: T14; disposition: rejected — unique numbers cannot be regenerated from committed material and folding them in would break frozen-body integrity; archive index already explains the keeps).

## Persistent notes

- Ratified target layout + citation rule: landed in the docs index
  (`docs/README.md`), which owns the layout, naming, citation, and anchor
  rules in full — later tasks follow it and do not re-decide it; documents
  point there instead of restating. In substance: manuals beside binary
  code, developer docs grouped per project with de-numbered kebab-case
  slugs (reading order lives in the index only), frozen research whole-tree
  under the archive home, library crates keep header+manifest docs;
  reference-project evidence claims always pinned hash + line + GitHub
  link, own code by symbol + targeted lookup. Watchpoint for the README
  split: the machine-contracts receiver scope stays under the landed
  "generated values are owned by generating code" clause.
- Old->new path/anchor mapping: migration closed at final polish — the
  docs index lists final homes only (transition columns retired); no
  living doc sits at an interim home.
- Blocked questions: none yet. A blocked question is written here in plain
  text and surfaced to the user; do not guess around it.
- Sweep leftovers, skip/revert reasons, premise corrections a session
  proved: append short technical notes here.
- Sweep leftover (environmental, not a repo warning): full Linux-target
  doc/clippy for openssl/zstd-dependent crates cannot complete on this
  host (no cross C compiler); the remaining packages document clean for
  the Linux target and a static cfg-gated-link audit found no opposite-
  platform intra-doc links. The `cargo rustdoc --all-targets` form's
  failures are invocation artifacts, not repo warnings — do not chase.
- Triage premise corrections: bridge doc states no timing figures and
  girsync design-notes states no perf figure (both date-stamp items
  rejected as evaporated, not deferred); "(pinned checkout)" comments
  with symbol+path+lookup already satisfy the ratified routine form.
- Defer-dropped beyond orchestration (records survive in living docs):
  armed-probe repoint-vs-remove, cache-json publish --force semantics,
  differ selfcheck blank reconsideration, archive-sample dedup; bridge
  renumber retargets ride any renumbering commit.
- Finish state: all 20 tasks and 18 checkpoints done; follow-up triage
  batches F1-F4 implemented and reviewed; every other follow-up
  dispositioned (rejected/deferred above, none unevaluated); final
  warnings sweep clean with zero repo warnings (environmental leftover
  above unchanged). Ready for package deletion.
- Help-text gate invocation: the snapshot test lives in the consolidated
  contracts target (filter help_output_matches_the_snapshot), not a
  cli_contract target.
