# Docs-sync checklist state

Single source of truth for orchestration. Updated by the orchestrator in
commits separate from implementation commits. See `ORCHESTRATION.md` for the
protocol, `README.md` for ordering/checkpoints, and `FINDINGS.md` for the
research baseline that every implementing session must revalidate.

Initial state: no task started, no reviews done, no follow-ups, no final sweep.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`,
`skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-root-orientation-docs.md` | completed | `docs: deduplicate the root README and complete its entry-point map`; `docs: replace REPAIR_FLOW line anchors with stable lookups`; `docs: align the two root docs on shared terminology`; `docs: drop the residual fan-out count from the flow atlas` (CP1 fix) | Findings partly stale: four real `[[test]]` roots (`autotests = false`), not twelve; `binary(cli_contract)` filter matched 0 tests, so validation used `binary(contracts)` (44/44) plus the trycmd help case. No contract drift. |
| T02 | `tasks/T02-repair-design-and-spec-docs.md` | completed | `docs(repair): revalidate the reference-project findings`; `docs(repair): sync the chunk spec with the shipped concurrency and modes`; `docs(repair): align the Rust implementation plan and persistent design` | Revalidated all four pinned clones (gitlink == checked-out HEAD); confirmed Starward upstream rename, no link retargeted; four HYP/Sophon endpoints fetched live. Fixed stale sequential-chunks claim and dispatcher-host/GI-Live-role attribution. Workspace nextest 2253 passed, 8 skipped. Kept unchanged at CP2. |
| T03 | `tasks/T03-contract-and-audit-docs.md` | completed | `docs(scope): resolve the delete-ceiling wording and revalidate the contract tables`; `docs(panic): verify the site and test tables`; `docs(panic): name the current deserializer symbol in the invariants` (CP2 fix) | B4 converged on the recorded authority (pre-flight union plus post-repair re-check); D05 verified already correct, left untouched; D06 fixed two stale symbol homes without adding line numbers. Workspace nextest 2253 passed, 8 skipped; trycmd help 1 passed. |
| T04 | `tasks/T04-gircap-prose-docs.md` | completed | `docs(capture): reduce the README to verified orientation`; `docs(capture): revalidate the spec and schema against the current tool`; `docs(capture): fix plan/design/differ anchors and duplication` | 42/42 links and anchors resolve; false §4.1 label and stray backtick fixed; `SCHEMA_VERSION = 3` confirmed with the schema doc as sole prose owner; examples marked illustrative; three endpoints fetched live (none dead); gircap check clean and nextest 599 passed / 0 skipped. No byte/schema/CLI/A-ID change. |
| T05 | `tasks/T05-gircap-codedocs.md` | completed | `docs(capture): correct emit, blobs and manifest module comments`; `docs(capture): correct select, hyp, config and orchestration comments`; `docs(capture): align http/hash/test-support comments and fixture URLs`; `docs(capture): retire the remaining run::capture migration headers` | 21 files, comment lines only (git diff filtered scan clean); gircap check clean with 0 warnings; F09 selfcheck A-ID header converged to A1–A23 with "every recorded id is fatal, exit 3"; literal CDN strings labelled as pinned recorded-capture fixtures (one 404 confirmed); claims agree with T04's prose. No code/contract/test change. |
| T06 | `tasks/T06-girsync-prose-docs.md` | completed | `docs(sync): revalidate the girsync manual and complete the anchor sweep`; `docs(sync): align design notes with the current invariants`; `docs(sync): verify the cache-json converter contract` | Findings anchors had drifted; revalidated real anchors/symbols. Fixed the stale converter temp name (girpr-cache-convert → code-derived girpr-cache-json) and reduced six duplicated passages plus the shared-leaf paragraph to one owner each. CACHE_VERSION=4 verified at cache/src/schema.rs; girsync check green, nextest 452 + 7 passed. |
| T07 | `tasks/T07-girsync-codedocs.md` | completed | `docs(sync): correct cache protocol and digest comments`; `docs(sync): correct planner, apply and effective-phase comments`; `docs(sync): align config/util/test comments with current names` | Comments only; fixed F11–F13 plus a repeated CACHE_VERSION literal and a stale cross-binary --jobs claim. girsync check clean, diff comment-only, nextest 452 passed / 0 skipped (plus cache-json 7 passed). No behaviour or published bytes changed. |
| T08 | `tasks/T08-research-projects-docs.md` | completed | `docs(research): reconcile the persistent-Sophon report, channels and fixtures`; `docs(research): sync the real-install launch notes`; `docs(research): verify the minimal-Sophon conclusions`; `docs(research): converge cross-tree wording`; `docs(research): scope the pinned-Starward layout claim accurately` (CP5 fix) | All in-scope URLs checked (tracker 403 labelled historical; all others live with recorded byte lengths); every source citation matched at its pin and converted to symbol+search (zero path:line citations remain); 3164/3168 resolved by ownership; F06 Properties/ segment fixed; fixtures and generated extracts untouched. |
| T09 | `tasks/T09-product-and-shared-crate-codedocs.md` | completed | `docs(repair): re-pin and revalidate the source links in the repair path`; `docs(fetch): re-pin and revalidate HYP/Sophon source links`; `docs(crates): align shared-leaf ownership and contract comments` | All 17 pinned links fetched and resolved as symbol lookups at the pinned checkout; zero SHA+line links remain; F01 and F05 done. Comment-only diff (67 added / 35 removed lines), workspace check clean, nextest 2253 passed / 8 skipped; submodules and gitlinks unchanged; five tracing links live. |
| T10 | `tasks/T10-test-infra-and-global-link-sweep.md` | completed | `docs(tests): revalidate the I/O profiler and fixture READMEs`; `docs: reconcile external references across the workspace`; `docs: converge cross-document facts and anchors` | All distinct external references checked with status lines; 44 Markdown files / 73 relative links with 0 broken; workspace check, clippy -D warnings and nextest 2253 passed / 8 skipped green; F04/F15/F16/F19/F20 implemented, F17/F18 reviewed with decline recommended; no fixture, contract, submodule or generated-extract change. |

## Reviews

Status values: `open`, `done`.

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01 | done | T01 kept; one in-scope fix commit removed the last residual fan-out count from the flow atlas. Revalidated: four test roots, 26/26 lookups, 22/22 index rows, six local links, contract gates green. No external URLs, no volatile facts, no contract drift. F01–F03 remain proposed. |
| CP2 | T02–T03 | done | T02 kept as-is; T03 kept with one in-scope fix (D06 §2 invariants retired symbol name converged, no line numbers). D05-untouched claim confirmed. Pinned clones clean, upstream Starward rename noted, seven live hosts HTTP 200, no volatile facts added, nextest 2253 passed / 8 skipped and trycmd help green across the batch. No reverts. |
| CP3 | T04–T05 | done | T04 and T05 both kept as-is; no fix or revert. F10 declined as redundant (T04 already added the src/lib.rs module-map pointer). Revalidated 42/42 links/anchors, live endpoints and fixture labels, SCHEMA_VERSION=3 sole prose owner, A1–A23 agreement, zero volatile facts added, gircap check clean and nextest 599 passed, T05 diff comments-only. |
| CP4 | T06–T07 | done | T06 and T07 both kept as-is; no fix or revert. F11/F12/F13 confirmed resolved without contract change. All relative links resolve, no conflicting facts or new volatile literals, T07 diff 31 lines all comment-only, girsync check clean and nextest 452 + 7 passed. F04 and F14 remain open; new observation F15 recorded. |
| CP5 | T08 | done | T08 kept with one in-scope fix: the over-broad pinned-Starward layout claim in the minimal-research README was narrowed to the three real symbol homes. F06 confirmed resolved at the pinned Collapse checkout. All ten specified endpoints returned 200 with byte lengths matching recorded measurements; tracker 403 labelled historical; 3164/3168 ownership consistent; no volatile citations or SHA pins added; fixtures, generated extracts, Python behaviour and submodules untouched. No reverts. |
| CP6 | T09 | done | T09 kept as-is; no fix or revert. All 17 pinned links re-read at pinned checkouts and confirmed as symbol lookups; zero SHA+line links remain; F01/F05 confirmed; CP5 Starward layout correction honoured; comment-only diff (67 added/35 removed), proto wire bytes and submodules untouched; five tracing links live; workspace check clean and nextest 2253 passed / 8 skipped. F15 and F20 remain T01-owned follow-ups. |
| CP7 | T10 | done | T10 kept as-is; no fix or revert. All distinct external references re-checked live (bare HYP/Sophon roots 404 documented as prefixes, tracker 403 labelled historical), 73 relative links / 20 anchors with 0 broken, F04/F15/F16/F19/F20 confirmed resolved, F17/F18 confirmed review-only. No new volatile facts; check, clippy -D warnings and nextest 2253 passed / 8 skipped green. F17/F18/F21 remain non-blocking. |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| F01 | T01 | Fix `app/util-hash/src/md5.rs` doc comments for the throughput tests: they still give `-p girpr --lib`, but the tests live in `girpr-util-hash` (T09 scope; README is already correct). | done |
| F02 | T01 | Converge `docs/04` B4 wording (around the delete-ceiling section) on the authority recorded in persistent context; the "once over the union, not per pass" sentence is the outlier (T03 scope). | done |
| F04 | T02 | README `--jobs` row still says chunks per file are sequential ("HDD-friendly"), contradicting `--chunk-window` and `src/repair/file/mod.rs`; the README CLI authority should carry the current staged-disjoint-window rule (T01-owned doc; route for correction). | done |
| F05 | T02 | The three `HoYoPlayClient.cs` SHA line-range links cited in D01 are stale even at their pin, and the other Starward links carry the old SHA; T09 owns these code comments and should use symbol lookups or pinned-and-rederived ranges. | done |
| F06 | T02 | Verify and fix the missing `Properties/` segment in the Collapse `launchSettings.json` citation in the Sophon research tree (§8.4; T10 scope). | done |
| F07 | T03 | README's `--sophon-base` row names only `getBuild`; the code also routes the best-effort `getPatchBuild` stale-sweep call through that base. Consider naming it for completeness (T01-owned doc). | done |
| F08 | T03 | D04 still restates exit codes and SUMMARY keys in full tables rather than pointing only to README. Likely declinable because they are contracts, not inventory counts; flagged for review. | declined |
| F09 | T04 | `tools/capture/src/emit/selfcheck.rs` header still says "The A1–A17 assertion log" and a comment says the spec exits non-zero only for A1–A14, while the module emits A19/A21–A23 and the spec makes every recorded id fatal (T05 scope; code comments outside T04). | done |
| F10 | T04 | `02-plan.md` still carries a full module-tree and dependency-feature inventory; consider a pointer to the `src/lib.rs` module map plus targeted searches if the checkpoint treats inventories as volatile (T10/review). | declined |
| F11 | T06 | `tools/sync/cache-json/src/ndjson.rs` module-doc example hardcodes `"version":4`; name `CACHE_VERSION` there so a version bump cannot leave a stale example (T07 scope). | done |
| F12 | T06 | `tools/sync/src/main.rs` header says "Exit codes are 0, 3 and 4" while the body pins clap's 2; complete it or point to README's exit-code authority (T07 scope). | done |
| F13 | T06 | `tools/sync/tests/sync.rs` conversion-temporary fixture names still spell `girpr-cache-convert-…`; valid reserved `girpr-cache*` names but no longer match the converter prefix — retarget or label illustrative (T07/fixtures scope). | done |
| F14 | T07 | Remaining "used to live in …" migration headers in girsync comments (test-support/src/lib.rs, cache/src/helpers.rs, src/commands/sync/plan/mod.rs) could be converged to current fact plus reason; left in place because they already carry the rationale for the split. Accepted as batch 2. | done |
| F15 | CP4 | Root README's shared-leaf map names `gircap` and `cache-json` as `crates/cli/` consumers but omits girsync, although `tools/sync/Cargo.toml` depends on `girpr-cli` and `src/main.rs` calls `parse_or_report_error(..., 2, ...)`; the girsync README is code-correct, the root authority is stale (T01-owned doc / final sweep). | done |
| F16 | T08 | Six research-doc pointers cite docs/01 §6.4.x/§6.2.x and docs/03 §7.x.y subsection numbers that no longer exist in the core docs; converge to §6/§7 or named anchors once the core-doc owners confirm the replacement content. | done |
| F17 | T08 | If the tracker-Evidence label should live inside the generated file, regenerate `notes-short/torrent-summary.md` from its gitignored source dump; generated extracts must not be hand-edited (authority README is already labelled). | declined |
| F18 | T08 | Issue #19's body concerns silent manifest updates causing redownload, not literally a `res_revision_eternal` dual-write rule; the stronger original claim was softened in notes/04 — review only if it must be preserved verbatim elsewhere. | declined |
| F19 | T08 | The four `.gitmodules` clone URLs (§8.2) were not re-fetched over HTTP (outside T08's boundary); submodules are present at recorded gitlinks. Route the availability check to T10. | done |
| F20 | T09 | README lines around 516–517 say the log policy is shared with gircap, girsync and girsync-cache-json, but cache-json has no direct `girpr-log` dependency; consider narrowing to the two direct consumers (T01-owned prose). | done |
| F21 | T10 | No permanent doc links to `REPAIR_FLOW.md` or `docs/06-panic-audit.md`; these are standalone root docs, not fold orphans, so this is discoverability only — consider adding them to the root README doc map. | done |
| F22 | Batch 1 review | Frozen `--help` text in `src/cli.rs` and `tests/cmd/help.trycmd` still says only `getBuild` is redirected, disagreeing with the corrected README, docs/04 D1 and the code. Contract-frozen: a fix would change published `--help` output and the golden, forbidden in this docs-only effort; flag for a separate contract-aware task. | declined |
| F23 | Batch 1 review | Root doc-map lead-in says "Docs are organized into series" while two new rows are labelled standalone; the labels already disambiguate, so softening the lead-in is discoverability polish only. | declined |
| F24 | Batch 2 review | Residual migration-story comments outside the batch's three leading headers: test-support/src/lib.rs section comment, tests/common/mod.rs header, crates/tempdir/Cargo.toml and tools/sync/Cargo.toml dependency comments. All carry genuine rationale, so conversion is cosmetic, not a correctness issue. | declined |

## Final sweep

Status values: `todo`, `in progress`, `done`.

| ID | Status | Commits | Outcome |
| --- | --- | --- | --- |
| FS1 | done | none — no fix commit | Whole-workspace sweep over the full diff from package creation: all external references re-checked (no dead links, moves or superseded revisions; 16 Starward + 1 Collapse pins replaced by symbol lookups, zero blob/SHA links remain); all changed facts revalidated against code; one authority per fact with 75 relative links and 20 anchors resolving; code-doc ownership and contracts agree; zero references to this package or FINDINGS.md outside it; no new volatile documentation; clippy -D warnings clean and nextest 2253 passed / 8 skipped. Documentation stands on its own after deletion. |

## Persistent context

Decisions, discovered constraints, skip and revert reasons, accept/decline
decisions and reasons. No dates, session ids, commit hashes or machine paths.

- Initial decision: the findings report is a static research baseline. Every
  factual claim, path, line number, link and revision is revalidated against the
  current tree and the live web before it is changed; an unverifiable reference
  is left alone and reported as a follow-up.
- Initial decision: tasks are assigned by documentation subsystem/project, not
  by individual file or single link. A task may rewrite, fold, split or create
  documents inside its boundary when that produces a cleaner result.
- Initial decision: behaviour, published output and test contracts are out of
  scope. A docs task that discovers a real code/doc mismatch reports it instead
  of changing code.
- Initial decision: no volatile documentation. Implementors convert the
  findings' counts, inventories and line pointers into semantic anchors or
  targeted searches; SHA pins are kept only where a historical revision is
  genuinely required. Record a stable-reference decision in a task report when
  it changes how a subsystem's docs are written, so later tasks follow it.
- T01 stable-reference decision (applies to T02–T10): a claim about a reference
  project names the pinned local checkout at its recorded gitlink/commit; when a
  web link is present it names that same pinned revision. Never assert
  upstream-head behaviour for the local clone, and prefer a symbol/targeted
  search over a SHA-plus-line link. For CLI/exit/report behaviour, README's
  "Machine contracts" section is the single authority; other documents name the
  symbol and point there instead of restating values.
- Discovered constraint (T01): `Cargo.toml` sets `autotests = false` and declares
  four `[[test]]` roots; the other `tests/*.rs` files are `#[path]` modules of
  those roots. The `binary(cli_contract)` nextest filter matches 0 tests; use
  `binary(contracts)` for the CLI-contract gate. Later task validation briefs
  that name the stale filter should be read with this correction.
- T01 authority wording for the docs/04 B4 delete ceiling (for T03): README's
  `--max-delete-bytes` row and the `check_delete` doc comment in
  `src/repair/scope/limits.rs` describe a pre-flight check over the union of
  both purge passes plus a separate post-repair re-plan check before deletion.
  The docs/04 sentence saying the ceiling is evaluated once over the union "not
  per pass" is the outlier to converge.
- T02 ownership decisions (for T03–T10): chunk concurrency is a staged,
  disjoint fetch window governed by `--chunk-window`; D02 owns the algorithm,
  README owns flag defaults/exit codes/SUMMARY keys, D03 owns persistent-tier
  design and D04 owns scope/ceiling rationale. The reference-project convention
  was applied symbol-by-symbol: `src/Starward.RPC/…` is explicitly the pinned
  layout, never an upstream-head claim; no SHA pin or line pointer was added.
  Upstream Starward head renames that tree to `src/Starward.GameInstall`, so any
  later retarget must re-derive paths and claims.
- T04 ownership map (for T05): gircap semantics, failure shapes, CLI/exit codes,
  bridge procedure and the A-ID vocabulary belong to `00-spec.md`, which
  self-declares "code wins"; bytes, fields, key order and the sole prose
  `schema_version` value belong to `01-artifact-schema.md` (pointing at
  `SCHEMA_VERSION`); `README.md` is orientation only; `02-plan.md` owns crate
  structure/tests/risks; `03-design-notes.md` §3 owns the gate/blind-spot
  comparison; `04-bundle-differ.md` owns differ mechanics; `tools/README.md`
  owns how to run the scripts. Verified gircap defaults: gzip 1,048,576;
  max-response 67,108,864; max-decompressed 268,435,456; error-body budget
  8,388,608; rejection cap 512; audio `en-us`; per-class 1; out `artifacts`.
  The A-ID set is A1–A23 (A18/A20 verify-only in code); example bundle values
  from an older capture are marked illustrative, not current.
- CP3 decision: F10 declined as redundant — T04 already added the pointer from
  `02-plan.md` to the `src/lib.rs` module map with a symbol search; the remaining
  module-tree text is that document's owned structural content, not a newly
  introduced volatile count. T04 and T05 were kept with no fixes.
- T06 ownership map (for T07): girsync README owns CLI flags/defaults/exit
  codes/event keys; cache-json README owns converter commands, NDJSON shape,
  exit-3 cases and temp/publish protocol; `CACHE_VERSION` in
  `cache/src/schema.rs` owns the version value (docs name the symbol, not a
  repeated 4); DESIGN-NOTES owns the "why" for two independent verify reads,
  plan-before-rename, the fold/rename-as-index rules, the stuck stat-only row and
  the `hashes_differ` silence; README owns backup accumulation and `girpr-cache*`
  reservation; shared-leaf ownership is root README's authority (T01-owned).
  The converter temp name is code-derived `girpr-cache-json-<random>.redb`
  (`JSON_TEMP_PREFIX`), not the old `girpr-cache-convert-…` spelling.
- T08 authority map (for T10 and the final sweep): per-biz manifest row counts
  (2631 res + 533 data + 4 silence = 3168/biz) belong to
  `persistent-sophon-research/CHANNELS.md` § "NDJSON schema"; the 3164 figure is
  a 2026-11-23 res+data-only measurement kept with context in the Sophon README
  §2.3 and its condensed FINDINGS. Fixture digests/provenance belong to
  `samples/FIXTURES.md`; launch findings/procedure to `notes/00`–`05` and
  `notes/PROCESS.md` (research README is an index); minimal-Sophon
  conclusions/reproduction to that tree's README/PROCESS. The
  `http://bt.t-ru.org/ann` tracker returned 403 and is labelled historical
  evidence in the authority README; generated `*-short/` extracts were not
  hand-edited. The missing `Properties/` segment (F06) is fixed against the
  pinned Collapse checkout, and no `path:line` citation remains in the three
  trees. The named 0x1A control characters were already absent on arrival.
- CP5 correction for T09: at the pinned Starward checkout, `GameConfig` and
  `GameChannelSDK` live under `src/Starward.Core/HoYoPlay/`, and the launcher
  version-detection site under `src/Starward/Features/GameLauncher/` — not all
  cited symbols live under `src/Starward.RPC/GameInstall/`. Keep the pinned
  scoping and the upstream-rename note when re-pinning source links.
- T09 resolution (for T10 and the final sweep): all 17 SHA-pinned source links
  were replaced by symbol lookups at the pinned local checkout rather than
  re-pinned — the pin only preserved a line number, and the code is findable by
  symbol. No SHA-plus-line link remains in the product/shared-crate boundary;
  the vendored proto header's bare SHA was removed. Channel values now point at
  `Biz::channel_tuple` (girpr's own authority) instead of implying a Starward
  literal. Transient GitHub 503s during repeat fragment fetches were rate
  limits, not dead links; the same files/SHAs were fetched successfully.
- T10 integration outcomes (for the final sweep): every distinct external
  reference was checked with a status; the four `.gitmodules` URLs are live
  (two benign `.git` canonicalization redirects) and Collapse/Starward upstream
  heads are 5 ahead of the local pins; bare HYP/Sophon roots 404 but documented
  full endpoint paths return 200; the tracker URL returns 403 and is labelled
  historical. Workspace-wide check found 44 Markdown files / 73 relative links
  with 0 broken. `DOCS_SYNC_PLAN` appears only inside the plan package itself;
  no permanent doc or code references it.
- Batching-review decisions: F03 REMOVED — its only subject is the plan package,
  and the `binary(contracts)` correction is already in persistent context; no
  permanent doc uses the stale filter. F08 declined — exit codes and SUMMARY keys
  are contracts, and D04 already points to README's "Machine contracts" as the
  authority. F17 declined — the gitignored source was unavailable, generated
  extracts must not be hand-edited, and the authority README is already labelled.
  F18 declined — the issue title/URL is recorded and the softened observation
  survives as local research evidence. F07 and F21 accepted as batch 1 (root
  README accuracy and discoverability, `README.md` only); F14 accepted as batch 2
  (girsync migration-header convergence, comment-only in
  `test-support/src/lib.rs`, `cache/src/helpers.rs`,
  `src/commands/sync/plan/mod.rs`). No new follow-ups were created.
- Batch 1 outcome: kept as-is, no fix or revert. F07 and F21 done via one
  README-only commit. The batch review surfaced two non-blocking items: F22 is a
  real prose/contract mismatch but frozen `--help`/golden output is explicitly
  out of scope for this docs effort; F23 is cosmetic lead-in wording only.
- Batch 2 outcome: kept as-is, no fix or revert. F14 done via one comment-only
  commit rewriting the three leading girsync module headers. The review flagged
  F24 (four residual migration-story comments) as cosmetic rather than a
  correctness issue; the list grew after both batch reviews, so a shrinking
  review decides F22/F23/F24 before the final sweep.
- Shrinking-review decisions: F22 declined — the frozen `--help`/golden text is
  an explicit non-candidate and needs a separate contract-aware task. F23
  declined — cosmetic only; the standalone row labels already disambiguate the
  doc-map lead-in. F24 declined — cosmetic only; each residual comment states the
  current fact and carries load-bearing rationale for the shared-leaf split.
  No new follow-ups were created; all follow-ups are now terminal.
- Final-sweep outcome: all nine duties passed with no fix commit and no new
  follow-ups. F22 remains an acknowledged prose/contract mismatch but is
  contract-frozen and declined; it needs a separate contract-aware task.
  `git grep DOCS_SYNC_PLAN` found matches only inside this package, so deleting
  the package leaves no dangling reference.
