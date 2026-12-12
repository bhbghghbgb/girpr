# Docs overhaul — research report

**Scope:** every tracked Markdown file, every crate's `lib.rs` header and
`Cargo.toml` description, and the test/help snapshots that duplicate prose,
in this checkout. Reference projects are the five git submodules under
`reference-projects/` at the pins listed in §2. Code is treated as evidence,
not as a thing to change: where docs and code disagree this report records
which side is stale and does not propose behavior changes.

**Method:** full reads of the workspace specs and both dev tools' readmes;
`git ls-files` inventory (43 tracked `.md` files before this report); targeted symbol/path
lookups to verify load-bearing claims (flag defaults, exit table, keep-set,
bridge driver, panic-audit sites, bundle schema consumers, cache-json
publish path); `git grep` sweeps for volatile numbers, dates, counts, and
reference-project citations. No binary was run against a game path.

---

## 1. Assumptions

1. **Audiences.** `girpr` has two real audiences: an operator who runs the
   binary unattended, and a developer/agent who maintains it. `gircap` and
   `girsync` are dev tools: their "user" is that same developer, so their
   manuals may be technical. Research notes under `tools/scripts/` are
   evidence records, not manuals for either audience.
2. **Authority must be single-owner.** A contract (flag default, exit code,
   purge keep-set, wire format) stated correctly in five places will drift
   in at least one. The tree already knows this — `docs/04` defers exit
   codes and `SUMMARY` keys to the root README instead of restating them
   (`docs/04-scope-limitation-spec.md:659-664`, `:697-703`) — but applies
   the discipline unevenly (see G3).
3. **Internal symbols, external pins.** For this repo's own code, symbol +
   targeted lookup is the right citation (line numbers rot on every edit;
   `REPAIR_FLOW.md:5-7` states this deliberately). For the five *reference*
   projects the overhaul rule is different: a claim there is only auditable
   against a pinned commit, so it needs commit hash + line + GitHub link.
   The two conventions coexist; §6 records where each applies today.
4. **Volatile content is evidence only when dated and frozen.** Measured
   numbers, test counts, byte totals, and "current version" claims belong
   in dated research records, not in living contracts. Living contracts
   name the constant/symbol instead of restating its value.
5. **No site builder.** There is no mdBook/docs.rs/mkdocs config in the
   tree; docs are plain Markdown read on GitHub and by agents. Structure
   should optimize browsing and lookup, not a publishing pipeline.
6. **Numbers are a reading order, not an organization.** `docs/01`–`06`
   work as a linear repair-spec series. They do not scale to three
   projects plus research archives (see §3).

## 2. Inventory (tracked Markdown, this checkout)

Workspace specs: `docs/01-repair-findings-and-verdict.md`,
`docs/02-repair-chunk-spec.md`, `docs/03-repair-rust-implementation-plan.md`,
`docs/04-scope-limitation-spec.md`, `docs/05-artifact-bridge-spec.md`,
`docs/06-panic-audit.md`, plus this report as `docs/07-*.md`. Root:
`README.md` (girpr manual + machine contracts + dev guide in one file),
`REPAIR_FLOW.md` (derived visual atlas). Tools: `tools/capture/README.md` +
`tools/capture/docs/00-spec.md` … `04-bundle-differ.md` +
`tools/capture/tools/README.md`; `tools/sync/README.md`,
`tools/sync/DESIGN-NOTES.md`, `tools/sync/cache-json/README.md`. Research:
`tools/scripts/sophon-minimal-research/` (2 files),
`tools/scripts/persistent-sophon-research/` (4 files),
`tools/scripts/persistent-launch-research/` (17 Markdown files). Test tooling:
`tests/scripts/io-profile/README.md`, `tests/fixtures/persistent_inputs/README.md`.

Code docs: every one of the 51 `lib.rs` files (24 `crates/` + 16 `app/` +
10 `tools/` + root `src/lib.rs`) opens with a
`//!` header (verified: all `crates/*/src/lib.rs`, `app/*/src/lib.rs`,
`tools/*/src/lib.rs`); product crates in `crates/` and `app/` have **no**
README — `lib.rs` + `Cargo.toml` description are their docs. The two dev
tools additionally have readmes. `tests/cmd/help.trycmd` pins the rendered
`--help` (see G-negatives).

Submodule pins (`git submodule status`, `.gitmodules`):

| Project | Pinned commit | Upstream |
|---|---|---|
| Starward | `df8ae07b5ad4c9c6cb70d288488ce8073ce01478` | https://github.com/Scighost/Starward |
| Collapse | `b4a3805a4af0a9f382f907fb518a5ecb11c13f30` | https://github.com/CollapseLauncher/Collapse |
| GenshinSlimmer | `f008c6467b0e6fc09ae62a15d59b7eabc85d77d8` | https://github.com/dnullptr/GenshinSlimmer |
| GI-Live-Hotfix-Downloader | `4e09a46fafac78da9937cd2631b478a4a5995937` | https://github.com/GesthosNetwork/GI-Live-Hotfix-Downloader |
| CollapseLauncher-ReleaseRepo | `862de49744c5c3c4120fc932cf7260383b8b7c54` | https://github.com/CollapseLauncher/CollapseLauncher-ReleaseRepo |

## 3. Target-structure evaluation

Three structures were evaluated against the findings below. This section
compares them; per-finding directions in §§4–7 name the structure each
finding supports. (No implementation sequence is proposed here.)

**Option A — one numbered workspace series.** Extend `docs/NN-*.md` to all
projects: renumber `tools/capture/docs/00–04` and `tools/sync/DESIGN-NOTES.md`
into the workspace sequence, keep `REPAIR_FLOW.md` at root.
*For:* single reading order; matches the 96 code comments that cite
`docs/01`–`06` by number+section (G14); `docs/01`→`02`→`03` genuinely is a
linear findings→spec→plan chain.
*Against:* numbers encode order, not topic, so lookup docs (schema,
differ, panic audit) fight the sequence; insert-anywhere is impossible
without renumbering (the `07` collision risk is the instance of the class);
two independent numbered series already collide (`tools/capture/docs/00`
vs workspace `01`); tool docs sit far from tool code on GitHub.

**Option B — per-project named docs (Diátaxis-flavored).** Each binary
product owns its docs beside its code: `README.md` = user manual,
`docs/reference.md` = contract, `docs/design.md` = rationale/invariants,
`docs/testing.md` = how tests work; crates keep `//!` headers; research
moves to a frozen `archives/` tree.
*For:* colocation (a reader of `tools/capture/src/` finds its schema next
door); matches the strongest existing precedents (capture's `docs/`,
cache-json's nested README, girsync's root policy at `README.md:40`);
audience split falls out naturally (README=operator, docs/=developer).
*Against:* the girpr repair series (`docs/01`–`03`) is one argument across
three files plus root README plus atlas — splitting it by Diátaxis kind
(evidence/spec/plan) would break the chain and the 96 anchored code
comments; five projects × four kinds risks empty categories.

**Option C — hybrid: named project folders under one dev-docs home.**
Root `README.md` shrinks to the girpr operator manual. `docs/` becomes
developer/agent space grouped by project (`docs/girpr/`, `docs/gircap/`,
`docs/girsync/`, `docs/research/` frozen), files named by topic with the
repair chain's reading order preserved by an index file rather than by
numbers. Crate `//!` headers and `Cargo.toml` descriptions stay as the
per-crate dev docs; only binary tools get readmes.
*For:* keeps the repair argument intact as a chain (index-ordered);
unifies naming across projects (the brief's requirement) without forcing
tool docs into a global sequence; audience separation is structural
(root README vs `docs/`); frozen research stops masquerading as living
docs. *Against:* highest link/anchor churn — 96 code comments cite
`docs/NN §x.y`, two use depth-relative links (G14) — and a move of
`REPAIR_FLOW.md` off the root; the numbered filenames developers have
memorized (`docs/05 §4.1`) would need a redirect index during transition.

The findings support **C for cross-project structure** and **B's
README/docs split inside each tool** — i.e. C with B's per-tool layout —
while keeping Option A's numbered repair chain recognizable via the index
(and, if anchor churn is judged too expensive, keeping the `NN-` prefixes
inside `docs/girpr/` only). Options A and pure B are both rejected: A
because lookup-shaped docs (schema, differ, audits) dominate the tree by
count, B because it fragments the one genuinely linear argument in the
repo. §8 lists the decision this leaves open.

---

## 4. Findings — `girpr` (root README, `docs/01`–`06`, `REPAIR_FLOW.md`, crate docs)

### G1. Root README mixes three audiences in one 1,100+ line file — misplaced
`README.md:1-23` (product + series table, operator-facing) →
`:25-446` ("For developers / AI agents", entry-point table, machine
contracts) → `:447-740` (fast-resume dev contract, ~290 lines) →
`:741-906` (requirements/build/usage + full flag table, operator) →
`:907-937` (logging) → `:939-1110` (testing/lints/runner mechanics, dev) →
`:1112-1147` (disk-usage rationale, both). An operator must scroll past
~400 lines of dev contract to reach the flag table; an agent must scroll
past the flag table to reach testing rules it needs first. **Direction
(C+B): root README = operator manual (install, flags via `--help` pointer,
exit/`SUMMARY` summary, logging, write modes, persistent + fast-resume
operator summaries); dev contract (entry map, machine contracts in full,
fast-resume record spec, testing) moves under `docs/girpr/`.**

### G2. Entry-point table is incomplete and its symbol column fights its own disclaimer — stale + volatile
`README.md:38-40` calls the table "an index of module boundaries … not a
count or a contract: find a symbol with a targeted search", then maintains
a `Key symbols` column for 80 rows (`:42-121`). The table has **no rows**
for `src/repair/plan.rs`, `src/repair/execute.rs`, `src/repair/persistent.rs`,
`src/repair/persistent_exec.rs`, `src/repair/diagnostics.rs`,
`src/repair/file/mode.rs`, `src/repair/file/inplace.rs` (+`verify`/`window`),
`src/repair/file/temp.rs` (+`sink`/`reuse_slice`),
`src/repair/phases/post/{audio_move,purge_after,stale_sweep}.rs` (all present
in `git ls-files src/repair/`; `REPAIR_FLOW.md:94-95,110,122` knows plan/
execute exist). Leaves are documented; facade glue is not — the inverse of
what an agent needs first. Sampled symbols do exist (e.g.
`scan_ranges` `app/chunk-verify/src/lib.rs:67`), so the column is maintained
but cannot stay complete. **Direction: drop the symbol column (lookup is
the stated method), add the missing facade rows or explicitly scope the
table to "shim + leaves" and point at `REPAIR_FLOW.md` §§5/9 for phase
glue; long term derive the map from `cargo metadata` as `REPAIR_FLOW.md:1026-1034`
already suggests for its own §21.**

### G3. Purge keep-set is restated in full at least four times despite a declared single authority — duplicated
Declared authority: `README.md` machine contracts purge bullet
(`:385-404`). Full restatements: `docs/01-repair-findings-and-verdict.md:183-197`
and again `:236-245` (twice in one file), `docs/02-repair-chunk-spec.md:400-427`
(Step 7), plus value-level restatement in the `REPAIR_FLOW.md` §10 diagram
rules (`:557-575`). `docs/03:69` and `docs/04:659-703` show the intended
discipline (point, don't restate) — the keep-set just doesn't follow it.
Each restatement is a drift surface: the `ctable*`/locale/audit markers
lists differ in granularity between `README.md:387-394` and `docs/02:400-426`.
**Direction: keep-set spelled once (README contract or `purge::keep_set`
docs); specs/atlas keep the rule shape ("expected set + keeps; else purge")
and link. Same treatment for the disk model (G5) and whole-run diagram (G4).**

### G4. Two whole-run diagrams — duplicated
`README.md:123-168` (action graph) vs `REPAIR_FLOW.md` §3 (`:253-302`):
same pipeline, different detail, both hand-maintained. **Direction: one
owner (the atlas, self-declared "derived visual index" at
`REPAIR_FLOW.md:12-16`); README keeps a link, or the README graph is
deleted. REPAIR_FLOW §21's deferral pattern (`:1026-1034`) is the model.**

### G5. Disk model stated twice — duplicated
`README.md:1126-1139` (write-mode table) vs `docs/02:477-481` (§3 table),
with `docs/02:465-472` explicitly deferring operator claims to README and
then restating the model anyway. **Direction: `docs/02` §3 owns the model;
README keeps the operator rows (peak extra disk per mode) as summary.**

### G6. README duplicates itself: flag table vs machine contracts vs logging — duplicated
Logging facts appear at `README.md:855-858` (flag rows), `:273-277`
(contracts), and `:907-937` (Logging section, admitted at `:919` "the flag
table above gives the same facts row by row"). Exit codes, ceilings,
purge, audio, and lock contracts (`:183-431`) restate flag-table rows
(`:826-860`) at greater length. Some restatement is load-bearing (the
contract carries *why*), but defaults/values now live in three places
(RREADME table, contracts prose, `src/cli.rs` help pinned by trycmd).
**Direction: values/defaults owned by `--help` (generated, pinned) +
flag table as index; contracts keep semantics and rationale only, quoting
values minimally. Under G1's split most of this duplication leaves the
operator file entirely.**

### G7. Plan-tense language for shipped behavior — stale genre
`docs/03` is titled "Rust implementation plan" (`:1`) with "v1 limits
(documented, not bugs)" (`:121`) and "deliberately not implemented yet"
(`:143`) tables for a shipped binary. `docs/04` (header: "Status: shipped",
`:3`) still organizes shipped flags by proposal priority P0/P1
(`:194-195`, `:200`, `:248`, `:255`, `:321`, `:339`, `:376`, `:425`, `:493`,
`:517`, `:538`), narrates the pre-feature problem in present tense
("What it cannot yet do", `:19`), and splits not-shipped items across
E3–E5 (`:552-590`) and §8 (`:832-849`) with overlapping rationale.
**Direction: rewrite both as as-built specs (drop plan tense and P-labels);
one "deliberately not shipped" list per file. `docs/03` §7 (persistent)
is already as-built in substance and survives the rewrite.**

### G8. Naming: numbered series, `repair-` prefix, and root atlas don't unify — misplaced
README declares "The `repair-` prefix is load-bearing" (`README.md:10`;
`docs/03:7-10`) for `01`–`03`, but `04-scope-…`, `05-artifact-…`,
`06-panic-…` carry no prefix; `REPAIR_FLOW.md` sits at root outside the
numbered home its siblings use (`README.md:17` lists it as a series peer);
`tools/capture/docs/00–04` is a second numbered series whose numbers
collide conceptually with the first. **Direction: one naming rule across
projects under Option C (topic names + index); if numbers are kept for
the repair chain, they live in one folder and tool series drop numbers.**

### G9. `docs/02` names the wrong file for the chunk-window fetcher — stale (minor)
`docs/02:185-187`: "`window_download_chunks` in `src/repair/file/inplace.rs`".
Definition is `src/repair/file/inplace/window.rs:138`
(`pub(super) async fn window_download_chunks`); `inplace.rs:31` imports it.
`CHUNK_FETCH_WINDOW` attribution (`src/repair/file/mod.rs:119`) is correct.
**Direction: fix the path (symbol lookup still finds it; this is the class
of error G2's symbol column invites at scale).**

### G10. `src/lib.rs` describes the core as `_tmp` streaming repair — stale
`src/lib.rs:7-9`: "Starward's repair-in-chunk-mode (… per-file `{path}_tmp`
streaming repair, verified local-chunk reuse, atomic promote)". Girpr's
default is in-place writes of only the wrong bytes
(`README.md:1114-1116`, `docs/02` Step 6); `_tmp` is the opt-in `temp`
mode of one of three. Read cold, the crate doc inverts the product's
headline property. **Direction: align with README/`docs/02` wording
(in-place default, temp named as the mode).**

### G11. Panic audit §2 frames a test seam as the production bound — misleading (minor)
`docs/06:63-64`: "the file-task window is bounded by `join_file_tasks`".
`join_file_tasks` is the test-only whole-plan driver
(`src/repair/file/mod.rs:58` "is a test seam", definition `:610`); production
goes through `repair::jobs::run_units`. The §1 table itself is accurate
(see negatives). **Direction: §2 sentence names `run_units` for production
and `join_file_tasks` as the test driver.**

### G12. `docs/04` §7 diagram interleaves two directories — misplaced (minor)
`docs/04:772-790`: `app/repair-plan/src/path_scope.rs` is typeset inside
the `src/repair/scope/` block (between `mod.rs` and `limits.rs`), reading
as if `PathScope` lived in `scope/`. It lives in the leaf
(`app/repair-plan/src/path_scope.rs`; `src/repair/scope/mod.rs` header
says so). **Direction: regroup the diagram by directory.**

### G13. Volatile enumerations — volatile
- `docs/05:181`: "runs none of the **six** capture cases" — true today
  (six `capture_test!` invocations, `tests/artifact_repair_bridge.rs:888+`)
  but a count in a living contract; the next capture class silently
  falsifies it.
- `.config/nextest.toml:3-10`: header enumerates 21 crates as "every crate
  here"; the workspace has 51 members (`Cargo.toml:45`). Already incomplete.
- `Cargo.toml:240-242` (code comment): "~141k incremental files / 50 GB"
  historical measurement justifying `incremental = false` — acceptable as
  dated rationale in a comment, but the same numbers must not migrate
  into Markdown contracts.
**Direction: name the constant/selector ("the capture cases", "every
workspace crate") instead of restating values/counts.**

### G14. Code comments anchor to `docs/NN §x.y` — coupling any restructure must budget
96 `*.rs` references to `docs/01`–`06` (e.g. the `docs/05 §4.1`–`§4.7`
chain throughout `app/test-fixtures/src/artifact_server.rs`, `docs/03 §7`
in `app/persistent-plan/src/lib.rs:19`). Two are depth-relative Markdown
links that break on any move: `app/report/src/summary.rs:291`,
`app/test-fixtures/src/artifact_server.rs:5`. Zero code references
`REPAIR_FLOW.md`. **Direction: preserves-or-rewrites must be decided
explicitly (Option A/C tradeoff in §3); prefer symbol/file anchors over
section numbers in new comments.**

### G15. Missing: docs index and operator quickstart — missing
There is no `docs/README.md`; the map is scattered across
`README.md:12-18` (series table) and each file's header. There is no
short operator path (install → run → read `SUMMARY`) distinct from the
full contract; the manual-verification operator step exists only buried
at `README.md:894-898`. **Direction: index file under Option C; operator
quickstart at top of the slimmed root README (G1).**

### Girpr negative findings (accurate — do not churn)
- **Flag defaults spot-verified:** `DEFAULT_JOBS=4`/`MAX_JOBS=1024`/
  `MAX_CHUNK_WINDOW=16` (`src/cli.rs:26,34,67`) match `README.md:833-834`;
  chunk-window default 4 (`src/repair/file/mod.rs:119`) matches `:834`.
- **Exit codes have a generated owner:** `define_exit_table!`
  (`src/config.rs:29`, macro `crates/cli/src/exit_table.rs:27`); README
  prose is rationale over a pinned table. `REPAIR_FLOW.md` §2 defers
  values correctly (`:213-216`).
- **`--help` is pinned mechanically:** `tests/cmd/help.trycmd` +
  `tests/cli_contract.rs:134-140`; help-text drift fails a test. This is
  the healthiest contract surface in the tree — G6's direction extends it.
- **Panic-audit §1 sites current:** files and symbols verified
  (`manifest_size_hint` `app/fetch/src/sophon/stream.rs:268`,
  `may_write_body` `app/lock/src/lib.rs:208`, `finish_plan`
  `src/repair/purge.rs:219`); pinning tests named in §3 exist
  (`malformed_chunk_ranges_are_refused_at_plan_time`
  `app/repair-plan/src/plan.rs:1145`).
- **`REPAIR_FLOW.md` lookups sample-valid:** `parse_args`
  (`src/main.rs:184`), `PlanOutcome` (`src/repair/mod.rs:189`),
  `publish_plan` (`src/repair/plan.rs:1167`), `check_one`
  (`src/repair/phases/check.rs:726`) all resolve. The no-line-numbers
  policy (`:5-7`) is deliberate and right for internal symbols.
- **Bridge spec driver claims accurate:** `--repair-mode inplace` except
  purge-only `removed` (`tests/artifact_repair_bridge.rs:639-648` =
  `docs/05:420-425`); module-tree §9 correctly shows `artifact_server.rs`
  as a `tests/contracts.rs` module (`tests/contracts.rs:14-15`).
- **Crate docs uniform:** all 50 `lib.rs` headers present; sampled
  `Cargo.toml` descriptions match `//!` scope (e.g. chunk-verify).
  The `crates/`+`app/` no-README convention is coherent — keep it.
- **Deferral done right:** `docs/04:659-703` (exit/`SUMMARY` owned by
  README), `docs/03:18-24` (crate map owned by README table + manifests),
  `REPAIR_FLOW.md:1026-1034` (map derived from `cargo metadata`). G3/G4
  ask the keep-set/diagram to follow these examples.

## 4A. Findings — `gircap` (`tools/capture/`)

Scope read in full: `tools/capture/README.md`, `tools/capture/docs/00-spec.md`
… `04-bundle-differ.md`, `tools/capture/tools/README.md`,
`tools/capture/src/lib.rs`, the five capture `Cargo.toml`s, and
`docs/05` for gircap-facing claims. Spot-checked against `src/cli/mod.rs`,
`src/emit/**`, `src/select/**`, `src/blobs/**`, `src/verify/**`, the
`hash`/`http`/`test-support` crate docs, `tools/*.py|ps1|rs`, `tests/**`,
and `app/test-fixtures/src/artifact_server.rs`.

### C-A. Stale claims (doc says X, code does Y)
- **A1. `gircap-hash` dependency claim false.** `docs/00-spec.md:44` says
  it depends on "only `girpr-digest` and the `gircap-http` leaf";
  `tools/capture/hash/Cargo.toml:27-42` lists `girpr-digest`, `zstd`,
  `flate2`, `serde`, `thiserror` — no `gircap-http` (corroborated by
  `hash/src/lib.rs:5-9`). *Rewrite the clause.*
- **A2. `gircap-http` enumeration incomplete.** Spec `:43` lists only
  `girpr-retry`/`girpr-digest`/`girpr-time`; `http/Cargo.toml:26-54` also
  has `girpr-hyp-wire`, `girpr-async-join`, `bytes`/`reqwest`/`tokio`.
  *Delete enumerations from spec/plan; point at manifests (see C-B1).*
- **A3. §6 recorded-id set omits A21–A23.** Spec `:703-706` "records
  A1–A17 and A19" vs `src/emit/selfcheck.rs:197-207,727-750` (WORDING and
  `is_fatal` include A21–A23). *Rewrite the sentence.*
- **A4. Schema skipped-row shape does not exist.** `docs/01-artifact-schema.md:1224-1226`
  ("`ok` is absent and the row is listed under `skipped`") vs
  `src/emit/selfcheck.rs` (`Selfcheck` has no `skipped` field;
  `Assertion.ok` always serialised) and `src/emit/closeout.rs:368-369`
  ("a *skipped* id has no row"). *Rewrite §16: skipped ids are absent
  rows; `result:"incomplete"` is the record.*
- **A5. Differ armed-probe coverage describes a dead mock.** `docs/04-bundle-differ.md:191-199,222-241`
  presents `mockpatch.py` armed profiles as working coverage;
  `tools/probe.ps1:61-66` patches `tests/common/mod.rs`, now a thin shim
  (`tests/common/mod.rs:1-10`, no `impl Mock`/`serve`); the live mock is
  `test-support/src/server.rs:65` and `zz_probe_arm.rs:99-100` calls
  `arm_fail`/`arm_body` methods that no longer exist. *Mark the armed
  path broken/removed until repointed; do not list as coverage.*
- **A6. Cascade table omits `selfcheck.json`; a Python blank is dead.**
  `docs/04:116-125` lists only `MANIFEST.json`/`README.md`/`checksums.json`
  and §2 (`:59-64`) says `selfcheck.json` is compared byte-for-byte;
  `tools/bundle_differ.py:67-72` DERIVED includes it, while `:138-140`
  blanks a marker no longer emitted (`src/emit/index.rs:694`), and the
  Rust gate deliberately excludes it (`tests/bundle_diff.rs:44,158`) —
  doc, Python, and Rust disagree three ways. *Rewrite §§2–3 to one
  behavior; delete/repoint the dead blank.*
- **A7. `02-plan` tree predates test consolidation.** Plan `:151-162,243-254`
  lists nine per-file test binaries and `tests/capture_layout` etc.;
  `tools/capture/Cargo.toml:33-54` declares four `[[test]]` roots
  (`capture`, `bundles`, `case_coverage`, `differ_smoke`) with module
  pull-ins (`tests/capture.rs:11-21`). Plan also omits
  `blobs/error.rs`, `manifest/error.rs`, `verify/error.rs` (all tracked).
  *Rewrite in terms of the four roots, or delete the tree (plan itself
  `:168-174` says search symbols, don't judge by the tree).*
- **A8. `bounded_store` missing from plan/spec http enumerations.**
  `tools/capture/http/src/bounded_store.rs` exists (`http/src/lib.rs:5-7,49`);
  absent from `docs/02-plan.md:94-100` and spec §2. *Cover via A2 fix.*
- **A9. `lib.rs` module map omits declared modules.** Map table
  `tools/capture/src/lib.rs:11-30` (18 rows) lacks `encoding` (`:55`),
  `pathmap` (`:66`), `rejections`, `tasks` (`:68,72`) — all declared at
  `:49-73`. Plan `:72,104-107` covers them; the two maps drifted.
  *One map, in `lib.rs`; plan links to it.*
- **A10. README bundle-tree comment omits `diagnostics/`.**
  `tools/capture/README.md:198` vs schema tree `docs/01:77-79` and emitters
  `src/rejections.rs:181`, `src/pathmap.rs:129`. *Fix or delete enumeration.*
- **A11. Design-notes filenames predate `mod.rs` layout.**
  `docs/03-design-notes.md:62-67` heads rows `biz.rs`/`exit.rs`/`report.rs`;
  actual files are `biz/mod.rs`, `exit/mod.rs`, `report/mod.rs`. *Fix labels.*
- **A12. Reuse-pool example contradicts its own key-order claim.**
  `docs/01:12-13` promises written order; example `:790-796` puts
  `files_with_a_cross_file_only_chunk` before `cross_file_only_chunks`,
  struct order is the reverse (`src/manifest/diff.rs:236-255`).
  *Reorder example.*

### C-B. Duplication (multiple authorities, drift already visible)
- **B1. Shared-leaf enumeration ×3, README copy rotted.**
  `tools/capture/README.md:3-20`, spec `:42`, `src/lib.rs:46-47`, per-crate
  manifest comments, and again from the girpr side at `docs/05:671-716`.
  README list omits `girpr-chunk-identity/-cost/-layout`, `girpr-path-shape`,
  `girpr-async-join`, `girpr-util-ini`, `girpr-hyp-wire`, `girpr-request-url`,
  `girpr-loopback-mock` (all in spec `:42` and `tools/capture/Cargo.toml:101-114`).
  *Delete README enumeration (one-line pointer to spec §2); shrink
  `docs/05` §10 to a link.*
- **B2. Decisions table verbatim twice.** Spec §9 (`:1210-1220`) repeats
  plan §0 (`docs/02-plan.md:16-24`) and links back to it. *Delete spec §9.*
- **B3. Error-shape contract ×4 with drift.** Spec `:131-155` and again
  `:428-460` (same table twice in one doc), schema `:352-430`, bridge
  `docs/05:310-347`. Volatile-field sentence differs: spec `:459-460` and
  schema `:418-419` synthesize `RequestId`/`HostId`/`Key`; bridge
  `docs/05:326-328` says `RequestId`/`Key` only — code sides with the
  bridge (`app/test-fixtures/src/artifact_server.rs:710-772` writes empty
  `HostId`). *Schema §5a owns the record; spec keeps one measured table
  (delete §4.1a repeat); fix the volatile sentence everywhere.*
- **B4. Bridge procedure duplicated and misplaced.** Spec §8
  (`:958-1206`, ~250 lines) restates `docs/05` §§5–7 and bridge-test docs,
  despite spec scope `:3-5` ("nothing about `girpr`'s behaviour beyond
  what is needed") — §8 cites girpr internals (`:1044-1046`, `:1095`, `:1152`).
  *Shrink §8 to the gircap-facing consumer contract + pointer to `docs/05`.*
- **B5–B8. Smaller repeats (currently consistent, still single-owner fixes).**
  Output channels ×3 (`lib.rs:32-39`, plan `:228-234`, spec `:880-900`);
  test-runner contract README `:56-90` vs plan §3 `:238-301`;
  exit table spec `:850-865` vs `src/exit/mod.rs:7-18` (already diverging:
  spec `:856` includes writer `io::Error` (= `src/failure/mod.rs:132-140`),
  exit doc `:11` omits it); gzip rule ×4 (schema `:22-27`,
  `hash/src/lib.rs:24-31`, differ `:130-142`, plan `:313-314`).
  *Keep one authority each (spec §7, schema + hash crate doc), link the rest.*
- **B9. `schema_version` authority self-contradicts.**
  `docs/01:5-8` claims the doc is the one place stating the value while
  also saying code's `SCHEMA_VERSION` is authority; `src/lib.rs:88-94`
  says the opposite direction. Value matches today (`src/lib.rs:95` = 3;
  examples repeat `3` at `:126,327,363,…`). *Rewrite preamble once:
  code owns the value, schema owns history/layout.*
- **B10. Plan §1 is bridge-spec content.** `docs/02-plan.md:40-57`
  restates girpr scope semantics owned by `docs/05` and `src/cli.rs`.
  *Two-line pointer to `docs/05`.*

### C-C. Volatile content
- **C1. Undated "measured" live-API tables.** Spec `:98-100` ("**measured**
  against `hk4e_global`"), tables `:131-155,206-241,445-455` — no date,
  no bundle id; the mechanism already records this per-bundle in
  `api/error_shapes.json` (`src/http/probe.rs:489-539`). *Date-stamp or
  delete tables, point at schema §5a.*
- **C2. Default literals in schema examples** (`1048576`, `268435456` at
  `docs/01:146-147`; `8388608` at `:443,465`) — correct today
  (`src/cli/mod.rs:97`, `src/config/mod.rs:47`, `http/src/transport.rs:77`),
  will rot silently. *Name the constants alongside literals.*
- **C3. Measured sizes in `hash` docs.** `hash/src/lib.rs:60-63,154-155,729-731`
  ("~27 MB", "3 689 476 B at its largest", "~30 MB") back a past bundle,
  duplicated in-file. *Delete or label with bundle/date.*
- **C4. Undated perf/quality verdicts.** `docs/03:171-177` (self-labelled
  historical but undated/machine-unspecified), plan `:341` ("clippy is
  clean today"), `:323-324` (live-exercised biz), differ `:273-274,298-302`
  (real-bundle outcomes as present fact). *Date or delete.*
- **C5. Counts as facts.** `docs/05:181` "six capture cases" (= G13),
  plan `:164` "three ignored checks", `tools/capture/Cargo.toml:33`
  "thirteen auto-discovered suites". *Reword to avoid counts.*
- **C6. Version pin in comment.** `test-support/Cargo.toml:53` "axum
  0.8.9" (matches root `Cargo.toml:61` today). *Delete version.*

### C-D. Missing documentation
- **D1. Differ tools' flags/env/exits undocumented.** `tools/README.md:39-57`
  omits `case_coverage.py` invocation/`--section`/`--json`
  (`tools/case_coverage.py:28-31`), `probe.ps1 -Arm/-NoCache` (`:13-22`),
  `search.py --repo/--since/--profile` (`:102-106`), `bundle_differ.py
  --strict/--limit/--out-root` (`:271-279`); env vars
  `GIRCAP_PROBE_ARGS/N/OUT/ALLOW_FAIL` (`tools/zz_probe.rs:9-10,84-98`);
  exit codes 7/2/3/6 (`tools/probe.ps1:66,87,104,119`) in neither
  `tools/README.md` nor `docs/04` §10. *Expand Running section; §10 links.*
- **D2. `search.py` precondition undocumented.** Docs imply bare
  invocation works (`tools/README.md:46`, `docs/04:327`); `search.py:89`
  invokes `$GIRCAP_PROBE_HOME/probe.ps1` (`:28-30`) with no copy step.
  *Document the copy step or fix the script to use `Path(__file__)`.*
- **D3. Env/help mapping absent from spec §7.** `GIRCAP_LOG_FILE_LEVEL`
  (`src/cli/mod.rs:80`), `GIRCAP_TEST_ZERO_BACKOFF` (`src/run/mod.rs:36-43`),
  `--help`/`--version`→0 and missing-subcommand→1 (`src/cli/mod.rs:459-477`)
  all missing from `docs/00-spec.md:852-858` area. *Add to §7.*
- **D4. No field tables for capture/verify/materialize SUMMARYs.**
  Prose only (`docs/00-spec.md:766-774,841-848`); fields live in
  `src/run/mod.rs:717-741,839-855`. *Add compact tables or declare code authority.*
- **D5. Small coverage gaps.** `test-support/src/python.rs` helper
  (`test-support/src/lib.rs:51,58`), `manual-tests/tests/common/mod.rs`
  shim, typed `error.rs` modules — cover in one line each via A7/A9 fixes.

### C-E. Structure / references
- **E1. Numbering collision with workspace docs.** Capture `00–04` vs
  workspace `01–06`; titles don't match numbers (plan titled
  "Implementation — `gircap`", `docs/02-plan.md:1`). Bare "docs/05 §4.4"
  refs (`artifact_server.rs:67`) resolve in a different tree than capture
  "§5a" (`docs/01:352`). *Prefix (`gircap-spec.md`…) or `docs/gircap/`
  subdir — decide once (see §3); at minimum unambiguous paths in capture
  README's docs table (`tools/capture/README.md:46-52`).*
- **E2. Letter-suffixed sections are anchor-fragile.** Schema `5a/5b/5c`,
  spec `3.3a`, `4.1a`, `8.1.1–8.1.3`. Links resolve today; renumbering
  silently breaks `A1–A23` external references (`docs/00-spec.md:637-639`).
  *Freeze numbering; add by letter/word.*
- **E3. One unpinned external citation.** Spec `:236-239` (Collapse
  `Helper/Extension.cs:TryReadFromCached`) — no URL/commit/line.
  *Add hash+link+line per R1 rule or keep only the measured fact.*
- **E4. Ambiguous lint pointer ×4.** "README lint section" in
  `tools/capture/Cargo.toml:18`, `hash/Cargo.toml:17`, `http/Cargo.toml:11`,
  `test-support/Cargo.toml:11` — capture README has no lint section;
  target is root `README.md:986-1004`. *Spell `../../README.md`.*
- **E5. Two `capture_id` namespaces conflated.** Schema `:85-86` vs code:
  `MANIFEST.json capture.id` is a timestamp (`src/emit/index.rs:74,1011`);
  matrix/patchmap ids are class ids. *Name both explicitly in §§1–2.*

### C-P. Gircap negative findings (accurate — do not churn)
- **P1. Schema↔emit agreement spot-checked throughout** (MANIFEST fields
  `docs/01:124-174` vs `src/emit/index.rs:950-1099`; patchmaps vs
  `src/assemble/types.rs:12-179`; candidates vs `src/select/mod.rs:1032-1051`;
  NDJSON vs `http/src/record.rs:134-173`; error-shape ids vs
  `src/http/probe.rs:489-539`; chunk index vs `src/blobs/props.rs:202-262`).
  Sole exceptions A4/A12. Pinned by tests — this is the schema's job.
- **P2. A-ID vocabulary single-sourced and test-pinned** (§6 authority
  declared `docs/00-spec.md:637-639`; wording enforced by test at
  `src/emit/selfcheck.rs:1111-1140`). Only A3's prose needs fixing.
- **P3. CLI defaults/exits match code and are test-pinned** (spec
  `:806-838` vs `src/cli/mod.rs:109-254,723-743`; exit table vs
  `src/exit/mod.rs:28-49,115-128`). README already delegates correctly
  (`tools/capture/README.md:41-42`) — imitate this pattern for B1–B8.
- **P4. Anti-volatile disclaimers already right** (`docs/01:29-33`,
  spec `:962-965`, `docs/03:35-39`, differ `:276-279`). Extend, don't rewrite voice.
- **P5. Gate delegation works where used** (`docs/03:85-116` owns
  gate/blind-spot comparison; plan `:298-301` and differ `:15-19` link
  instead of restating). Model for B3–B6 fixes.
- **P6. Differ mutation/smoke claims accurate** (`docs/04:151-162` vs
  `tools/mutation_control.py:170-180`; `tools/README.md:31` vs
  `tests/differ_smoke.rs:65-66,105-135`). Only §§2–3/§6 + D1/D2 need work.
- **P7. Bridge-spec delegation style sound** (`docs/05:252-258,291-308,362-375`
  hand mechanics to `artifact_server.rs` docs; verify precondition,
  purge-only keying, resolution order all checked against code hold).
  `docs/05` is the authority B4/C-B4 should defer to — do not churn it.
- **P8. `docs/05` bundle claims overlapping capture docs are accurate**
  (`:16-22`, `:156-160`, `:332-341`); on volatile `HostId`, `docs/05:326-328`
  is the *correct* side — fix spec/schema to match (C-B3).

---

## 5. Findings — `girsync` (`tools/sync/`)

File sizes this checkout: `tools/sync/README.md` ~1,790 lines,
`DESIGN-NOTES.md` ~930, `cache-json/README.md` ~110 (line counts themselves
drift; treat as scale only). Root entry rows for girsync leaves live at
`README.md:58-64`.

### S1. Bench section describes a dead harness and a wrong path — stale
`tools/sync/README.md:1638-1667` describes per-shape output lines with
`fixture_files`/`fixture_bytes`; the harness is criterion
(`tools/sync/bench/benches/tree_shapes.rs:44,218,242-243`), and
`fixture_files` occurs nowhere in code. `:75-77` says "Benchmark under
`benches/`"; only `tools/sync/bench/benches/tree_shapes.rs` is tracked
(`tools/sync/benches/` is an empty untracked dir). **Direction: rewrite
against criterion or replace with `bench/README.md` (F/S4); delete the
empty directory.**

### S2. Cache-json README contradicts itself on schema versions — stale
`tools/sync/cache-json/README.md:7-11`: "The current schema version only
is accepted on both sides, previous readable versions included" — the two
clauses conflict. Code is current-only both ways
(`tools/sync/cache-json/src/convert.rs:136-144`,
`ndjson.rs:73-76`; `CACHE_VERSION=4`, `PREVIOUS_READABLE_VERSION=3` at
`tools/sync/cache/src/schema.rs:27,40`); v3 migration is the cache-open's
business. Root `README.md:63` ("current schema only") is the accurate
wording. **Direction: one sentence, root wording.**

### S3. Cache-json `--force` race claim is false — stale (docs vs code; docs lose)
README `:80-81` and the `convert.rs:284-287` docstring claim a destination
appearing mid-import survives without `--force`. The upfront check
(`convert.rs:199-204`) is the only `force` gate;
`replace_destination` (`:288-294`) receives no `force` and branches on
`dst.is_file()` at publish time — a late-appearing file takes `persist`
(overwrite). **Direction: docs rewritten to "upfront check only" unless
code is changed to pass `force` through (code change out of scope here;
recorded as docs-side stale with evidence).**

### S4. `DESIGN-NOTES.md` forbids what the code now does — stale
`tools/sync/DESIGN-NOTES.md:756-762`: "Do not add `bitflags` … this crate
hand-rolls…" vs `tools/sync/cache/Cargo.toml:36` + `cache/src/hash/set.rs:4,8-9`
(`bitflags!`). Also `:156-162` names `util::has_cache_prefix`; the
definition is `tools/sync/cache-names/src/lib.rs:28`. **Direction: delete/
rewrite the bitflags bullet; fix the namespace. The file is otherwise a
good dev record (§D in negatives below) — do not merge it into the README.**

### S5. Source-layout table predates consolidations — stale + missing
`tools/sync/README.md:44` lists a cache `lock` module (no `lock.rs` in
`git ls-files tools/sync/cache/src`; lock mechanics moved to
`girpr-redb-batch`); `:63` claims recursive-copy helpers "now live in
cache/" (`cache/src/helpers.rs` has only `ts_now` + identity helpers);
`:1420` says "`glob`-crate patterns" (code uses globset via
`girpr-filter`, `tools/sync/leaves/src/filter.rs`); `:10` credits the cache
crate with direct `postcard`/`tempfile` deps (direct deps are `redb` +
`girpr-redb-batch`, `cache/Cargo.toml:21-25`). The same table omits
`cache-names` and `heartbeat` entirely, while root `README.md:62,64` has
both rows — the root index is ahead of the tool's own map. Test structure
(`:1742-1768`) describes per-directory test targets; `tools/sync/Cargo.toml:8`
sets `autotests=false` with exactly four `[[test]]` roots (`:29-43`).
**Direction: rewrite the layout rows (add `cache-names`, `heartbeat`,
`test-support`; fix `lock`/`glob`/helpers/deps; four test roots). Root
rows stay as index.**

### S6. Command synopses misstate accepted flags — misleading
`tools/sync/README.md:90-93`: `--no-trust-*` absent from update, `--why`/
`--show-identical` compare-only. Both live in `CommonArgs`
(`tools/sync/src/cli.rs:45,95-107`) flattened into every subcommand
(`:332-334,394-397`); update accepts-and-warns (`commands/update.rs:63-69,86-90`).
The `--hash-any-of`-stores-all consequence on update is undocumented.
**Direction: one shared-flags line + accepted-but-ignored-per-command table.**

### S7. Copy-publish/retention semantics stated 4–5× with internal drift — duplicated
`DESIGN-NOTES.md:425-714` ≈ `tools/sync/README.md:976-1092` ≈
`tools/sync/src/lib.rs:4-11` ≈ `src/cli.rs:182-205` ≈ `BackupPolicy`
docs (`src/config/common.rs:371-400`); README `:961-963` oversimplifies
vs its own `:965-974` and `DESIGN-NOTES.md:560-591`. Same pattern, smaller:
two-read verify (DESIGN `:21-44` ≈ README `:356-374` ≈ `copy.rs` comments),
pre-drop (×4), coverage/false-clean (×4 in README alone), fold sites (×3).
**Direction: README keeps operator contract at ~⅓ length; DESIGN-NOTES
keeps only non-derivable invariants (impossibility arguments, ordering);
code comments point, not restate.**

### S8. Volatile numbers in living text — volatile (minor)
Heartbeat "2,000" (`tools/sync/README.md:1578`; constant
`HEARTBEAT_ENTRIES` `src/scan.rs:23`), bench timing rationale
(`bench/benches/tree_shapes.rs:57-61`), "sixteen auto-discovered suites"
(`tools/sync/Cargo.toml:26`, also structurally wrong per S5). The
"88 bytes" DigestSet size (`DESIGN-NOTES.md:207-209`) is test-pinned
(`cache/src/hash/tests.rs:347-348`) — enforced, keep. **Direction:
name constants, drop counts.**

### Girsync negative findings (accurate — do not churn)
- **Exit codes exact:** `tools/sync/README.md:1474-1479` vs
  `src/main.rs:5-6,18,40-44`, `commands/mod.rs:131-133,243` (incl.
  rw-conflict→2, zero-value→3 paths). Add only "`--help` → 0".
- **Output event/field table exact:** README `:630-640` vs
  `src/report/mod.rs:256-306` and `commands/sync/plan/records.rs:23-44`.
- **CLI defaults exact:** `--hash-all-of md5`, `--max-depth 10`,
  backup-retain keep-all all match `src/cli.rs` / `config/common.rs`.
- **No test-count/date rot:** README `:1531-1534` explicitly refuses a
  case count; no dates or line-counts in any girsync `.md`. Model policy.
- **Cache-schema layering is defensible:** README `:1263-1265` ("not a
  second wire spec") + `cache/src/lib.rs:15-16` NDJSON pointer; only S2 drifts.
- **cache-json README otherwise accurate:** line shapes, refusal list,
  publish/residue behavior verified against `ndjson.rs`/`convert.rs`;
  fix only S2/S3.
- **DESIGN-NOTES scope discipline honored** (`:3-12` current-truth
  invariants; verified against `copy.rs`, `rw/gate.rs`, `plan/safety.rs`)
  except S4. "Known limits" duplication (`:809-812`) is admitted in-file.
- **No external-project citations** in girsync docs — no pin obligations arise.

---

## 6. Findings — research scripts, fixtures, and reference citations

Submodule pins are in §2. The overhaul citation rule (commit hash + line
where focused + GitHub link) is applied below as the standard.

### R1. No reference claim in the tree carries a hash, line, or permalink — rule conflict (policy, not accident)
Sweep result: commit-hash literal in **0 sites**, reference line number in
**0 sites**, GitHub `blob/<hash>` permalink in **0 sites**, across docs,
readmes, and Rust comments. The tree follows a deliberate local convention
instead: `docs/01:27-28` "identifies code by symbol plus a targeted lookup,
**never by a line number**", "pinned checkout" phrasing via `.gitmodules`
gitlink (e.g. `app/fetch/src/hyp.rs:69-70,416-418`,
`crates/proto/src/lib.rs:37-39`), and bare provenance labels elsewhere
(`docs/03:56-69` "Starward"/"Collapse-handling" cells; `README.md:7,9`;
`Cargo.toml:14`). Spot-checked load-bearing claims **hold at the pins**,
e.g. Starward last-match `game_version` parse —
`GamePackageService.cs` at
[Scighost/Starward@df8ae07…:47](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GamePackageService.cs#L47)
(definition; `Matches`/`[^1]` at `:53,:58`) — and `ClearDeprecatedFiles`
post-task-only gating at
[Scighost/Starward@df8ae07…:722](https://github.com/Scighost/Starward/blob/df8ae07b5ad4c9c6cb70d288488ce8073ce01478/src/Starward.RPC/GameInstall/GameInstallService.cs#L722).
So this is a **policy conflict to decide**, not mass staleness:
symbol+lookup is drift-proof but unauditable offline; hash+line+link is
auditable but rots when submodules bump. **Direction: decide once in
`docs/01`'s successor (evidence file): hash+line+link for load-bearing
verdict claims, symbol+lookup for routine parity comments; strip bare
provenance labels from shipped tables/help text into pointers.**

### R2. `docs/01` reference list omits the fifth project — missing
`docs/01:17-25` lists four submodules. `CollapseLauncher-ReleaseRepo`
(`862de49…`, §2) — the metadata source the persistent tier unwraps
(`docs/03:277-281`) — has no bullet and zero mentions in `docs/01`.
**Direction: five bullets.**

### R3. Frozen experiment evidence sits in the living tree as if current — misplaced/volatile
All three `tools/scripts/*-research/` trees are dated 2026-11-23/24
experiment records (machine-local `E:`/`F:` paths, present-tense verdicts,
exact byte/MD5 inventories). Their committed-vs-generated boundaries are
**accurate** (verified against each tree's `.gitignore`), so this is not
leakage — it is genre mixing. Duplication/absorption specifics:
- `persistent-sophon-research/FINDINGS.md:3-5` declares itself a
  "condensed derivative" of its `README.md`+`CHANNELS.md` — pure duplicate.
- `sophon-minimal-research/README.md:198-224` (§4 conclusions) duplicates
  `docs/01:291-301` + `docs/03` §7; `:59-117` inventories duplicate
  `PROCESS.md:44-51`; `:160` cites a nonexistent "§2.5" in `docs/01`.
- `persistent-launch-research/README.md:36-37` claims all `*-short/` files
  are generated/do-not-edit; `notes-short/README.md:5-6` says hand-written,
  and `scripts/make_short.py:76,107` regenerates only `logs-short/` +
  `snapshots-short/` files. `notes-short/*` duplicates `notes/` summaries.
- `persistent-sophon-research/CHANNELS.md:68-72` ("acceptance criteria do
  not include codename") is superseded by `docs/03:284-286`.
- Unique, unabsorbed evidence that must survive any cleanup: ablation
  causality (`notes/03:44-48`, `notes/04:27-35`, `notes/05:26-37` — only
  ablation A's consequence reached `docs/03:259-262`), the Sophon ==
  torrent-minus-editor set equivalence, CDN Range/206 probe results,
  three-biz byte-identical manifest finding.
**Direction (Option C): freeze all three trees under one research archive
with date headers and past-tense fixes; delete `FINDINGS.md` and
`notes-short/*`; keep scripts + fixtures live (R4); shipped conclusions
stay only in `docs/01`/`docs/03`/README.**

### R4. Fixtures exist in two identical copies with dual authority — duplicated
`tools/scripts/persistent-sophon-research/samples/fixtures/` and
`tests/fixtures/persistent_inputs/samples/fixtures/` are byte-identical
(verified); `tests/fixtures/persistent_inputs/README.md:3-7` names the
research copy (`FIXTURES.md`) as authority, but the canonical consumers
read the tests copy (`app/dispatch/src/tests.rs:35-62`,
`app/persistent-plan/src/plan.rs:160-164`, `app/fetch/src/persistent.rs:1030-1036`,
`tests/repair_persistent.rs:24-28`). No consumer index exists.
**Direction: one canonical copy (tests, where consumers are) + pointer
from research; add the consumer list.**

### R5. `tests/scripts/io-profile/` is live tooling, not research — keep in place (minor volatile)
README accurate against tracked files; "neither tool is part of the gate"
(`:80-84`) is a true negative to preserve. Volatile bits: manual `redb`
pin duplication (`:94-95` vs `iot-bench/Cargo.toml` `:9` `=5.0.0`),
`target/` authority split between root and local `.gitignore`.
**Direction: keep; de-number the pin claim.**

### R6. Research `.gitignore`/generated discipline is accurate — negative
Committed/generated claims in all three research trees verified via
`git check-ignore` (e.g. `sophon-minimal-research/.gitignore:2`
`generated/`; launch `logs/`,`snapshots/`,`notes/*.txt` ignored).
The `torrent-summary.md:44` committed `uapc={…}` identifiers should be
redacted in any freeze (sensitive-ish metadata in tracked docs).

---

## 7. Workspace-wide findings

### W1. Three naming systems — unify (see §3)
Numbered workspace specs (`docs/01–06`), numbered tool specs
(`tools/capture/docs/00–04`), unnumbered tool notes
(`tools/sync/DESIGN-NOTES.md`, the tree's only `SCREAMING-CASE.md` besides
`REPAIR_FLOW.md`), nested readmes (only `cache-json/`), zero readmes
(all `crates/`/`app/`). Each has a local justification; together they are
unlearnable. **Direction: Option C naming (topic files, project folders,
index); keep the nested-README precedent only for standalone binaries
(cache-json, bench).**

### W2. Duplication is the dominant failure mode — one owner per contract
Keep-set ×4 (G3), whole-run diagram ×2 (G4), disk model ×2 (G5),
copy-publish ×5 (S7), cache schema ×5 layered-but-drifting (S2),
flag values ×3 (G6), research conclusions ×2–3 (R3), fixtures ×2 (R4).
The tree's own deferral examples (docs/04 §§5–6, REPAIR_FLOW §21,
cache-json pointer) prove the fix pattern exists. **Direction: every
finding above names its surviving owner; restatements become pointers.**

### W3. Genre mixing: specs that are also histories — rewrite as as-built
`docs/03` plan tense (G7), `docs/04` proposal priorities (G7),
capture `02-plan` (see §4A), girsync bench section (S1), research trees
(R3). **Direction: living docs describe current behavior + rationale;
history/decisions-that-were-overturned go to the frozen archive or a
single "decisions" note per project.**

### W4. What is already healthy — keep the mechanisms, not just the text
Generated/pinned contracts (exit table, trycmd help), deferral pointers,
`//!`-everywhere crate docs, no-README-for-libraries, test-count refusal
(girsync), dated-snapshot discipline in research headers. These are
mechanisms that prevent drift; the overhaul should extend them (W2) rather
than churn the prose around them.

---

## 8. Open decision for the implementing pass

One question was not resolvable from the tree alone and is left as a
finding, not a plan: **the reference-citation rule (R1).** The tree's
deliberate symbol+lookup convention (`docs/01:27-35`) and the overhaul
rule (hash+line+GitHub link) conflict. Recommendation recorded in R1:
split by claim weight (verdict claims get hash+line+link; routine parity
comments keep symbol+lookup). The implementing pass should ratify or
replace that split explicitly in the evidence file's successor, since
~68 tracked files cite reference projects today.

---

*Evidence method note: line numbers are this checkout's. Reference-project
lines are at the §2 pins. Counts of files/lines are scale indicators only
and are themselves volatile — do not copy them into living docs.*
