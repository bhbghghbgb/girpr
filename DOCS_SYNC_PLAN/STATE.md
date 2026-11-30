# Docs-sync checklist state

Single source of truth for orchestration. Updated by the orchestrator in
commits separate from implementation commits. See `ORCHESTRATION.md` for the
protocol, `README.md` for ordering/checkpoints, and `FINDINGS.md` for the
research baseline that every implementing session must revalidate.

Current progress is tracked in the tables below; initial state was no task
started, no reviews done, no follow-ups, no final sweep.

## Tasks

Status values: `todo`, `in progress`, `pending review`, `completed`, `reverted`,
`skipped`.

| ID | Task file | Status | Commits | Notes |
| --- | --- | --- | --- | --- |
| T01 | `tasks/T01-root-orientation-docs.md` | completed | `README.md`: docs: revalidate the root README contract and deduplicate it; `REPAIR_FLOW.md`: docs: regenerate REPAIR_FLOW lookups and diagrams | CP1 kept both commits with no fixes. Authority and naming decisions recorded in persistent context; follow-ups F01–F04 proposed. |
| T02 | `tasks/T02-repair-design-docs.md` | completed | `docs/01`: docs: revalidate launcher findings and provenance citations; `docs/02`: docs: align chunk spec with the shipped write modes; `docs/03`: docs: update the Rust implementation plan and persistent section; cross-doc: docs: converge docs/01-03 on shared terminology | CP2 kept all four commits with no fixes. Five research-handoff decisions recorded in persistent context; F03 implemented and closed. |
| T03 | `tasks/T03-repair-contract-and-audit-docs.md` | completed | `docs/04`: docs: fold README contract duplicates out of the scope spec; `docs/05`: docs: revalidate the artifact bridge spec against the harness; `docs/06`: docs: refresh the panic audit dispositions | CP2 kept all three commits with no fixes. Contract tables folded to README pointers; byte examples and symbol-not-line policy preserved; F02 verified resolved. |
| T04 | `tasks/T04-gircap-prose-docs.md` | completed | `00-spec` + `01-artifact-schema`: docs: revalidate the gircap spec and artifact schema; `02-plan` + `04-bundle-differ`: docs: align the gircap plan, design notes and differ doc; `README` + `tools/README`: docs: fix gircap cross-links and sweep volatile numbers | CP3 kept all three commits with no fixes. CLI defaults added to spec; contract/rationale/illustration boundaries preserved; F17/F18 remain open. |
| T05 | `tasks/T05-gircap-codedocs.md` | completed | `tools/capture` comments: docs: final gircap comment consistency pass | CP3 kept the commit with no fixes. Comment-only diff; F17 pointer comment added without changing emitted help; two proposed commits had no applicable work. |
| T06 | `tasks/T06-girsync-prose-docs.md` | completed | `tools/sync/README.md`: docs: revalidate the girsync README and CLI contract; `DESIGN-NOTES.md`: docs: rewrite girsync design notes and fold tracing duplicates; `cache-json/README.md`: docs: refresh the cache-json README and cross-links | CP4 kept all three commits with no fixes. CLI conflict corrected; single canonical tracing pointer added; F19 remains open. |
| T07 | `tasks/T07-girsync-codedocs.md` | completed | `tools/sync` tracing comments: docs: revalidate the tracing workaround comments across girsync; `tools/sync` provenance: docs: convert girsync source pins to symbol lookups; `tools/sync` consistency: docs: final girsync comment consistency pass | CP4 kept all three commits with no fixes. Four owned mirrors now link-only to the canonical entry; source pins converted to symbols; T09 coordination items F20/F21 remain open. |
| T08 | `tasks/T08-research-projects-docs.md` | completed | `persistent-sophon-research/README.md`: docs: recheck research external references and fix dead links; same README: docs: re-date stale measurements and fold duplicated findings; `sophon-minimal-research/README.md`: docs: fix research citation pins and cross-links | CP5 kept all three commits with no fixes. Availability recorded once; measurements qualified as dated snapshots; five handoffs confirmed already implemented; F08 closed, F23/F24 proposed. |
| T09 | `tasks/T09-product-and-shared-crate-codedocs.md` | completed | `app/fetch` + `crates/proto`: docs: convert fetch and proto parity comments to symbol lookups; `src/repair` + `app/*`: docs: refresh repair, ini, dispatch and report provenance comments; `crates/log`: docs: align shared-crate comments and the tracing caveat; product: docs: final product codedoc consistency pass | CP6 kept all four commits with no fixes. Six upstream pins converted to symbol lookups; rename caveat has one pointer per citing file; F20/F21 closed; F10/F11 left for follow-up batching. |
| T10 | `tasks/T10-test-infra-and-global-link-sweep.md` | completed | cross-task pointer fixes: docs: fix dangling relative links left by earlier rewrites | CP7 kept the commit with no fixes. Five pre-existing broken comment pointers fixed; all external URLs live or explicitly marked; F27 proposed. |

## Reviews

Status values: `open`, `done`.

| Checkpoint | Reviews | Status | Outcome |
| --- | --- | --- | --- |
| CP1 | T01 | done | Both T01 commits kept, no fixes. 30/30 atlas lookups resolve; spine and diagram symbols verified; 28/28 `test(cli_contract::)` pass plus help snapshot 1/1; no contract surface changed; no external references in scope. |
| CP2 | T02–T03 | done | All seven commits kept, no fixes. T01 naming converged (including docs/04:284); citation convention has one owner; pinned clones clean; byte-critical facts and research evidence intact; 19 relative links resolve; cli_contract 28/28 and literal-byte tests 2/2 pass; no code or contract changed. |
| CP3 | T04–T05 | done | Both tasks kept, no fixes. Prose and comments agree; design-notes/volatile-field boundaries intact; emitted --help byte-identical to pre-change build; both API literals HTTP 200 and match code; 42 relative links resolve; tools README names 8 existing scripts; gircap check green and nextest 599/599. |
| CP4 | T06–T07 | done | Both tasks kept, no fixes. Comments-only diff in T07 (0 non-comment lines); one canonical tracing statement with five URLs live; CLI conflict exit 2 confirmed and F19 left for its owner; cache wire facts and ownership intact; 14/14 links/anchors resolve; girsync check green, wire tests 12/12, cited tests pass. |
| CP5 | T08 | done | All three commits kept, no fixes. Live URL sample confirms renamed repo and recorded sizes; deepwiki 429 reported as unverified; non-live caveat intact; no derived/fixture file changed; line pin converted to a resolving symbol search; five handoffs match T02 decisions. |
| CP6 | T09 | done | All four commits kept, no fixes. Upstream pins converted to resolving symbols; one rename pointer per citing file; canonical tracing entry date-qualified and still accurate; naming converged; workspace check green; diff comments-only; F20/F21 closed. |
| CP7 | T10 | done | Sole commit kept, no fixes. Five comment pointers resolve; 59 markdown files / 80 relative links / 12 anchors clean; external URL sample 10/10 live with exceptions preserved; check, clippy and nextest (2358 passed, 8 skipped) green. |

## Follow-ups

Status values: `proposed`, `accepted`, `declined`, `done`. Accepted items are
grouped into batches when treatment starts; a removed item is deleted from this
table with a one-line reason in persistent context below.

| ID | Source | Recommendation | Status |
| --- | --- | --- | --- |
| F01 | T01 validation | The prescribed `binary(cli_contract)` nextest filter selects 0 tests; the cases live at `cli_contract::` in `tests/contracts.rs`. Use `test(cli_contract::)` in maintained validation wording. | done |
| F02 | T01 report | T03 stale lines: `docs/03:22` misplaces `RepairMode` in `src/config.rs` (owner is `app/repair-policy`); `docs/03:49` names only `classify_purge_path` (production form is `classify_purge_path_visible`); `docs/04:284` says `salvage_order` liveness (production entry point is `salvage_order_refs`). Converge on the naming decision in persistent context. | done |
| F03 | T01 report | T02 stale lines: `docs/02:54-56` says `game_dir` is created during the plan phase if missing; the current code defers `create_dir_all` to `prepare_install` in the execute half. Point at `prepare_install`. | done |
| F04 | T01 report | Optional structural: README's entry-point table and long module-ownership prose restate several crate boundaries; consider one canonical module map so each boundary has a single statement. | declined |
| F05 | CP1 review | REPAIR_FLOW "How to read this atlas": the L3 bullet still lists "write-mode resolution", but the index now classifies it as L4 (#20). Make the level agreement strict in a later tidy pass (pre-existing, not introduced by T01). | done |
| F06 | CP1 review | Several atlas mermaid nodes embed exit codes and `--repair-mode … default auto` although the boundary sentence says nodes do not stipulate values; values agree with README, so convert labels to symbol-only form only if a literal reading is wanted. | declined |
| F08 | T02 report | T08 scope: research-tree live-service measurements (stale config sizes, HTTP statuses and byte counts) need re-dating or explicit qualification. T02 left the research evidence untouched as required. | done |
| F09 | T03 report | README.md still says a 4xx costs nothing on its own although 408/429 are retried (`should_retry_status`). T03 fixed its copy in docs/04; README is T01-owned and was out of scope. | done |
| F10 | T03 report | `src/repair/scan.rs` doc comment cites test-only `reuse::salvage_order` for the production rule; production is `salvage_order_refs`. Code-doc drift needs an owner fix. | done |
| F11 | T03 report | `app/fetch/src/sophon/stream.rs` note says the bridge parses that line; the bridge actually reads the server Hit log. docs/05 §9 records the mismatch; code comment needs an owner fix. | done |
| F12 | T03 report | `app/test-fixtures/src/artifact_server.rs` Hit doc names `expectations.must_not_fetch` as the log assertion; the driver asserts patchmap plan[] verdicts plus the log, and must_not_fetch is unused. Low-priority code-doc drift. | done |
| F13 | T03 report | Harness gap: the bridge never inspects recorded getBuild hits for the old tag; only `local_manifest == ok` covers it. docs/05 §7/§8 now state this instead of the stronger guarantee. Consider a harness follow-up if a direct assertion is wanted. | declined |
| F16 | CP2 review | docs/04 retains a pre-existing qualitative "measured against a live pair" parenthetical (no number or status) that could be tightened in a later docs pass. | declined |
| F17 | T04 report, T05 partial | Code-doc drift: the emitted `--help` still says `--log-file-level` defaults to debug, but the owning policy (`crates/log/src/plan.rs`) and spec §7 say debug in debug builds / info in release. T05 added a pointer comment in `cli/mod.rs` but did not change emitted text. Correcting published wording needs a CLI-contract/golden change owned outside a docs-only task. | declined |
| F18 | T04 report | Instrument cleanup: `bundle_differ.py::normalize_doc` still blanks a prose number matching " B, every digest re-hashed" in `verify/selfcheck.json`, but A16's current wording no longer matches that branch. Digest rows are still correctly blanked via DERIVED. Script is outside the owned files. | declined |
| F19 | T06 report | Root README logging narrative still says `--no-log-file` wins over `--log-file`, while its own flag table and emitted --help say the two conflict. T06 corrected the girsync copy; root README is T01-owned and was out of scope. Corrected premise: girpr maps the conflict to exit 1 (girsync uses 2). | done |
| F20 | T07 report (T09 item) | `crates/log/src/test_support.rs::keep_callsites_interested` is the canonical tracing entry and still owns the full five-link explanation and the locked-version claim. T09 should add an explicit as-of qualifier to the still-affected wording so it stays durable if a fix lands; T07 left it untouched as out of boundary. | done |
| F21 | T07 report (T09 item) | `app/fetch/src/sophon/patch.rs::install_warn_capture` still uses short tracing issue forms with no canonical link. T09 should point it at the canonical entry. | done |
| F22 | CP4 review | Optional tidy: DESIGN-NOTES says not to restate the upstream explanation in prose or crate comments, while a few pre-existing test-local comments still describe the Interest::never() mechanism (no issue links or version). Narrow that sentence to the linked upstream explanation if strict wording is wanted. | declined |
| F25 | CP5 review | sophon-minimal-research README says the util-ini crate; the Cargo package name is girpr-util-ini (directory app/util-ini). Path and symbol are correct; name it exactly if strict spelling is wanted. | declined |
| F27 | T10 report | Add a relative-link check to CI or a rustdoc broken-link lint so off-by-one comment pointers are caught mechanically. Structural/tooling, out of scope for a docs sweep. | declined |
| F28 | Batch B review | docs/05 §9 still describes the old stream.rs defect (a note claiming the bridge parses the trace line). After F11 the note is accurate; update §9 so it agrees with §4.7/§7. Small defect assigned to the final changes review sweep. | done |

## Final sweep

Status values: `todo`, `in progress`, `done`.

| ID | Status | Commits | Outcome |
| --- | --- | --- | --- |
| FS1 | done | `docs/05` §9 + `docs/03` §5: docs: align final-sweep prose with the bridge and log contracts | No dead link, moved file or superseded revision; all changed facts match code; 59 markdown files / 80 relative links / 20 anchors clean; no plan-package reference outside the package; no behaviour or contract changed. Gates pass: workspace check and clippy (with -D warnings), cli_contract 28/28, full nextest 2358 passed/8 skipped after re-running a transient flake. F28 fixed; one stale log-precedence copy in docs/03 also fixed. No structural follow-ups. |

## Persistent context

Decisions, discovered constraints, skip and revert reasons, accept/decline
decisions and reasons. No dates, session ids, commit hashes or machine paths.

- Initial decision: the findings report is a static research baseline. Every
  factual claim, path, line number, link and revision is revalidated against the
  current tree and the live web before it is changed; an unverifiable reference
  is left alone and reported as a follow-up.
- Initial decision: tasks are assigned by documentation subsystem/project, not
  by individual file or single link. A prose docs task and a codedocs task for
  the same tool are kept serial so their claims agree. A task may rewrite,
  fold, split or create documents inside its boundary when that is cleaner.
- Initial decision: behaviour, published output and test contracts are out of
  scope. A docs task that discovers a real code/doc mismatch reports it instead
  of changing code.
- Initial decision: no new counts, line numbers or live HTTP measurements go
  into maintained docs. A dated research observation is evidence, not a current
  value; keep it labelled or fold the finding into prose.
- Initial decision: external facts get one canonical statement; other docs link
  to it. `docs/01:22-30` already owns the reference-project citation convention
  and must not be duplicated.
- Known cross-task contradiction to resolve: `salvage_order` versus
  `salvage_order_refs`, `RepairMode` ownership and the purge classifier name
  appear differently in `README.md`, `REPAIR_FLOW.md`, `docs/03` and `docs/04`.
  T01 owns the root docs and T03 owns `docs/`; they must converge on one name.
- T01 decision (authoritative naming, T03 must converge): production salvage
  entry point is `salvage_order_refs` (`src/repair/reuse.rs`); `salvage_order`
  is the `#[cfg(test)]` owned form only. `RepairMode` is owned by
  `app/repair-policy` (`src/config.rs` and `src/cli.rs` only import it). The
  production purge classifier is `classify_purge_path_visible`
  (`src/repair/purge.rs`); `classify_purge_path` is the `#[cfg(test)]` wrapper.
  `game_dir` timing: the plan phase only canonicalizes; `create_dir_all` is
  deferred to `prepare_install` in the execute half.
- T01 decision (authority): `README.md` is the sole authority for CLI
  flags/defaults, exit codes, `SUMMARY` keys (including the conditional tail
  order) and operator gates; `REPAIR_FLOW.md` is a derived visual index and
  points to README or the owning symbol rather than restating values. Later
  tasks follow this; point at `docs/01:22-30` as the canonical citation rule.
- T01 constraint discovered: the prescribed `cargo nextest run -E
  'binary(cli_contract)'` filter selects 0 tests; the cases are the
  `cli_contract::` module of `tests/contracts.rs`. The equivalent working gate
  is `test(cli_contract::)`. Validation wording in later tasks should use it.
- T02 decision (research handoffs, T08 must consume): `ctable.dat` copy is
  already correct — copy only when the source exists and the target differs,
  missing source is a no-op; owner is `prerequisites`
  (`src/repair/persistent_exec.rs`). `base_res_version_hash`: keep the omit
  branch as a last-resort signal (a missing marker makes the game wipe
  Persistent state). `DownloadPref` is game-written download/progress state,
  not launcher metadata; `girpr` does not write it. Bilibili codename:
  `check_response_channel` accepts `hk4e_cn` for `hk4e_bilibili`, with strict
  assertion via `properties_2` (22102 bili / 22101 CN) or `cnqd`/`cngf` host.
  `game_dir` timing consumed T01's decision (F03 done).
- T02 decision (external references): keep the Starward citation pinned to the
  gitlink checkout. Upstream `main` exposes `src/Starward.GameInstall` and no
  `src/Starward.RPC`, so retargeting would require re-deriving every cited line
  range; do not retarget without that work. HYP CN/global endpoints returned
  `retcode 0`; both release-repo metadata files are live. The dispatcher
  template is explicitly a non-fetchable shape; no status claim was added.
- T02 structural decisions: `docs/01` §5 became an explicit file index rather
  than a second set of claims; duplicate test-fixture entries in `docs/03`'s
  module tree were folded; plain document names became relative links;
  exit-code numerals in narrative prose were kept under an explicit
  README-ownership sentence rather than rewritten wholesale. Byte-critical
  facts (`chuncks` tag 1, opaque `unknown_field6` tag 6, `compressed_md5` tag 7)
  were preserved and verified against the pinned `Sophon.proto` and
  `crates/proto/src/lib.rs`.
- T03 decision (bridge evidence): the error-shape table is attributed to the
  recorded fixture, not presented as a live measurement; the route table gained
  the synthesized `POST getPatchBuild` row. Hostname literals were revalidated
  with real requests but no live status or size was promoted into the spec.
  Unverifiable claims (checked across version pairs, gircap measures only a
  small total) were replaced with reproducible statements/commands; no recorded
  dataset was deleted.
- T03 decision (byte contracts): `plan_record` owns PLAN key order; the two PLAN
  examples and the §7 assertion table match the harness literal-byte tests;
  docs/06 keeps its symbol-not-line policy and all dispositions now describe
  the leaf-helper architecture.
- T04 decision (gircap boundaries): `03-design-notes.md` is explicitly not a
  contract; its illustrative measurements stay and are scoped to a captured
  pair. `04-bundle-differ.md` keeps its volatile-field list. Status 200/404 and
  byte values in `01-artifact-schema.md` are CLI defaults/examples, never live
  measurements. The stack was already largely cleaned before this effort, so
  T04 made targeted verified corrections and left design notes unchanged rather
  than forcing an edit. Schema facts match `SCHEMA_VERSION` and the emit/verify
  code; both API literals are live (HTTP 200) and match code constants with no
  status or size promoted into docs. A stale cross-tool symbol in `00` §8.1.1
  was converged on `repair::purge::classify_purge_path_visible`.
- T05 decision (code-comment surface): gircap comments were already clean — no
  upstream line pins, reference-project paths, raw SHA pins or tracing short
  forms under `tools/capture`. Measured observations remain explicitly labelled
  and incident hashes remain historical; "no applicable work" was reported
  rather than forcing empty commits. The F17 pointer sits in the
  `global_args!` docs token tree above the help literal, so it cannot alter
  emitted help bytes; the published wording drift stays a follow-up because
  fixing it is a contract/golden change.
- CP3 observation for the final sweep: the T05 task file and FINDINGS §11 name
  `tools/capture/src/measured_fixture.rs`, which does not exist in the current
  tree; the labelled measurements live in `src/hyp/types.rs` and
  `http/src/tests.rs`. Plan files are stale hypotheses, not a shipped-doc
  defect. No new follow-up.
- T06 decision (girsync ownership): the single prose tracing-workaround pointer
  lives in `tools/sync/DESIGN-NOTES.md`; it keeps only the girsync consequence
  and links to the code owner `crates/log/src/test_support.rs::keep_callsites_interested`,
  which T07/T09 own — if that canonical entry moves, update the one prose link.
  The cache wire paragraph is a reader's summary pointing at `wire.rs`/`schema.rs`,
  not a second wire spec. girsync README owns the synopsis/operator view;
  cache-json README owns wire shape and failure rules; the cache crate owns
  API/version/vocabulary. `--no-log-file` and `--log-file` are mutually
  exclusive (clap conflict, exit 2), not a precedence. All five tracing
  issue/PR URLs returned HTTP 200; no live-world measurements were introduced.
- T07 decision (tracing authority): four owned girsync mirrors keep only the
  girsync consequence plus an identical pointer to
  `girpr_log::test_support::keep_callsites_interested`; mechanism, issue links
  and the locked-version claim were removed from that crate and remain owned by
  the canonical `crates/log` entry (T09). `DESIGN-NOTES.md` owns the girsync
  consequence prose; cache-json README owns NDJSON shape. FINDINGS named three
  sync mirrors; a fourth de-facto mirror in the test output file was included
  for consistency. Source-path pins were converted to symbol names, not line
  numbers.
- T08 decision (research evidence): the stale-size premise was partly wrong —
  the recorded metadata sizes still match live Content-Length and the finding's
  replacement values did not reproduce, so no measured number was deleted or
  overwritten; a single section-header qualification marks every
  status/byte count as a dated snapshot observation. Availability outcomes are
  recorded once, not per note; the non-live caveat stays. The renamed Sophon
  repo was updated with the old name preserved; deepwiki remains unverified
  after rate limiting. No generated derivative or golden fixture was
  hand-edited. All five research handoffs were already implemented by T02, so
  none was newly deferred.
- T09 decision (parity provenance): six upstream line pins became symbol
  lookups, each verified in the pinned clone; real upstream misspellings and
  byte-critical proto names were preserved verbatim. The renamed Starward tree
  now has one short pointer per citing file to the single explanation owner
  (`docs/01`); HoYoPlay and Collapse paths are not part of that rename. The
  canonical tracing entry keeps the full explanation with an as-of qualifier
  based on the revalidation; T07's mirrors and T06's prose pointer remain valid.
  F10 and F11 were deliberately left untouched for a follow-up batch.
- T10 decision (link sweep): five pre-existing broken file-relative comment
  pointers in previously completed files were fixed in place using the
  repository's existing convention; prose targets outside the item namespace
  were kept as file paths rather than converted to Rust intra-doc links. Every
  external URL is live or explicitly marked non-live/unverified; bare API hosts
  and the torrent URL are host literals/capture evidence, not cited live links.
  The I/O profiler and fixture READMEs were already revalidated before this
  effort, so no change was forced. A stale label in the plan (FINDINGS §7 names
  the research surface, with the test/infra inventory later in that section)
  is a hypothesis error, not a shipped-doc defect.
- Follow-up batching decision: accepted Batch A (F05, F09, F19) — root
  orientation prose, one implementing session; accepted Batch B (F10, F11, F12)
  — product code-comment drift, one implementing session. Each batch is
  implemented as a unit and then reviewed as §8 requires. No new follow-ups
  were created.
- Follow-up decline reasons: F04 has no demonstrated contradiction and
  whole-workspace one-authority work belongs to §9; F06 has no drift (the atlas
  boundary sentence already covers node values and they agree with README);
  F16 and F22 and F25 are optional wordings with no factual error and, for F25,
  a research note rather than a contract. F13, F17, F18 and F27 require a
  harness assertion, emitted `--help`/golden change, instrument script or CI
  tooling change respectively — all outside a docs-only effort, so they are
  external-owner items. F01 is already satisfied: the stale filter string
  exists only in temporary package files, and maintained docs name the test
  file, while the working gate is recorded in persistent context and was used
  by CP1.
- Follow-up removal reasons: F07 was a lockstep-only note with no current edit,
  covered by §9 revalidation; F14 was speculative with evidence already
  preserved; F15 was a standing caution rather than an action; F23 was a
  conditional deepwiki re-run with no URL asserted, covered by §9; F24 was a
  conditional current-size claim when a dated observation already exists; F26
  was conditional on a PR merging and is covered by the as-of qualifier and §9.
- Batch A outcome (follow-up batch review): F05, F09 and F19 kept with no
  fixes. The retry set now matches `should_retry_status`, the log section keeps
  only path precedence and states the mutual exclusion, and the atlas level
  bullets agree. Corrected premise from the implementor: girpr maps the CLI
  conflict to exit 1, while girsync uses 2; the earlier note said 2 for both.
  Two reviewer observations were declined by the same rule used for optional
  wordings: README's log-plan ownership phrase is narrowly scoped but not
  wrong, and docs/05's 404 wording differs from README/docs/04 in phrasing
  only, with no contradiction in facts or authority.
- Batch B outcome (follow-up batch review): F10, F11 and F12 kept with no
  fixes. The production salvage symbol is now cited, the stream note names the
  operator fallback and the server hit log, and both Hit/chunk_ids comments
  narrow the assertion to what the driver checks. One new item (F28) was
  created because the comment fix left docs/05 §9 describing a defect that no
  longer exists; it is a small, unambiguous prose fix assigned to the final
  sweep (§9 point 8) rather than a new implementation batch.
- Final sweep outcome: whole-workspace review kept the effort and made one
  dedicated fix commit covering F28 and a second stale log-precedence copy in
  docs/03 §5. Every external reference in scope was rechecked with real HTTP
  requests; known exceptions remain explicitly non-live/unverified. All changed
  facts, code-doc surfaces and authority boundaries agree with current code.
  No structural follow-ups were raised. A single transient gircap case-coverage
  test failure did not reproduce in a targeted run or two full runs and is
  unrelated to the docs-only diff.
