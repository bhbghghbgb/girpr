# Docs-sync research baseline

A static inventory of the documentation surface and its external references,
used to size and locate the work in `tasks/`. It is **not** an instruction to
edit any line named here. Every claim, path, line range, URL and revision below
must be revalidated against the current tree and the live web by the session
that touches it; an unverifiable item is left alone and reported as a
follow-up. Line numbers are from the state at which this package was written.

Sections are numbered to match the task boundaries in `README.md`.

---

## 1. Documentation surface map (core)

| File | Lines | Purpose |
| --- | --- | --- |
| `README.md` | 1187 | Canonical contract: doc series 10–23, entry points 40–110, action graph 112–155, machine contracts 157–384, fast resume 386–628, build/usage 629–749, flag table 714–748, persistent contract 754–778, logging 787–985, testing 987–1187 |
| `REPAIR_FLOW.md` | 1115 | Derived visual atlas: index of 23 diagrams across five zoom levels 38–62, "Locating a node" `rg` lookups 73–129, 23 diagrams through 1305; no line numbers published by policy 5–6, 68–71 |
| `docs/01-repair-findings-and-verdict.md` | 255 | Findings/verdict vs the launchers: reference projects 7–30, citation convention 22–30, Starward/Collapse discovery 34–182, verdict 186–229, persistent evidence 249–283 |
| `docs/02-repair-chunk-spec.md` | 426 | Language-agnostic chunk-repair spec: constants 9–20, I/O/exit 22–45, steps 47–409, disk model 432–454, failure modes, non-goals |
| `docs/03-repair-rust-implementation-plan.md` | 405 | Rust module plan: provenance map 108–121, concurrency 124, testing, v1 limits/write modes, persistent tier §7 241–405 |
| `docs/04-scope-limitation-spec.md` | 727 | Shipped scope/ceiling spec: rules, flags A1–E5 199–245, pipeline order, exit codes 656–682, SUMMARY keys 701–773, modules 779–797 |
| `docs/05-artifact-bridge-spec.md` | 632 | Shipped bridge spec: claim 14–86, two gates, replay server 249–483, driver, assertions 623–629, module tree 704–714 |
| `docs/06-panic-audit.md` | 83 | Panic-safety audit: scope/rule 3–19, site/disposition table 23–50, invariants, pinning tests 68–86 |

Authority map: **README** owns CLI flags, defaults, exit codes, `SUMMARY` keys
and operator gates; **D02** owns the algorithm; **D03 §7** owns persistent-tier
design; **D04** owns scope/ceiling rationale; **D05** owns the bridge; **D06**
owns panic dispositions; **REPAIR_FLOW** is a derived visual index, explicitly
"not a second contract" (`REPAIR_FLOW.md:11-12`). Every other doc defers to
README's "Machine contracts" (`docs/02:24-26`, `docs/04:195-197`).

No GitHub URLs, commit SHAs or markdown anchors to external sites in these eight
files; their external references are API endpoint literals and reference-project
paths. Link rot here is a path/symbol problem, not HTTP availability.

## 2. Root orientation docs (`README.md`, `REPAIR_FLOW.md`)

- **Salvage symbol conflict:** `README.md:87` lists `salvage_order` as the key
  symbol of `src/repair/reuse.rs`, and `docs/04:284` says "the writer's own
  `salvage_order` liveness"; `docs/03:53,221` and `REPAIR_FLOW.md:873` say
  `salvage_order_refs` is production and `salvage_order` is test-only.
- **RepairMode ownership:** `README.md:45,79` put `RepairMode` in
  `app/repair-policy/`; `docs/03:22` still puts it in `src/config.rs`.
- **Purge classifier:** `README.md:84` and `docs/04:110-111,820` name
  `classify_purge_path_visible` as production with `classify_purge_path` the
  test-facing pure form; `docs/03:49` lists only `classify_purge_path`.
- **`game_dir` creation timing:** `docs/02:53-56` creates it in step 0;
  `README.md:235-238` and `REPAIR_FLOW.md:363,533` say no `create_dir_all`
  before the execute half.
- **Atlas boundary tension:** `REPAIR_FLOW.md:11-12` says "not a second
  contract" while `:180` says "**Contracts pinned here**"; `:444` says
  "re-derive the split there instead of from a number repeated in this atlas"
  while `:453` prints `clamp(jobs,1,2) by default`.
- **Duplicated contract statements** (each defers to README but restates it):
  exit codes (`README:265-279`, `docs/02:38-49`, `docs/03:91-98`,
  `docs/04:656-682`, `REPAIR_FLOW:193-236`); conditional `SUMMARY` keys
  (`README:161-212`, `REPAIR_FLOW:783-787`, `docs/04:701-773`); live/settled
  byte pairs (`README:188-198`, `docs/04:713-765`, `REPAIR_FLOW:636-640`);
  fast resume (`README:386-628`, `REPAIR_FLOW:1196-1288`, `docs/04:752-760`);
  write modes (`docs/02:201-212,432-454`, `README:1255-1268`,
  `REPAIR_FLOW:850-894,992-1026`).
- **Volatile counts/values in root docs:** "5 zoom levels" and the 23-diagram
  index (`REPAIR_FLOW:3,38-62`), the ~70-row entry-point table
  (`README:40-110`), "three invocation modes" (`README:394`), "three tables"
  (`README:435`), "two distinct gates" (`README:487`), five manifest rows
  (`README:519-525`), `MAX_ATTEMPTS` (`REPAIR_FLOW:814`),
  `COARSE_MTIME_TICK_NS` = two seconds (`README:564`), "three `#[ignore]`d
  cases" (`README:649,660`), caps `1024` and `1–16` (`README:721-722`),
  `clamp(jobs,1,2)` (`REPAIR_FLOW:453`). Several are already expressed as
  symbol/pointer references and can be kept as such.
- `REPAIR_FLOW.md:73-129` gives `rg -n` lookups for every diagram node; these
  must still resolve after edits. Index ordering puts L3 diagram #22 after L4
  #19–#21 (`REPAIR_FLOW:38-62`).
- Unique caveat worth preserving: `REPAIR_FLOW.md:1111-1113` explains why
  `--scan` can miss a same-length content change and why omitting it avoids
  the issue.

## 3. Repair design docs (`docs/01`–`docs/03`)

- `docs/01:22-30` is the **canonical citation convention**: name the checkout
  pinned by the `.gitmodules` gitlink, identify code by symbol plus a targeted
  `rg` lookup, never by line number, and note the upstream rename
  `src/Starward.RPC/GameInstall/` → `src/Starward.GameInstall/`. Do not
  restate it in other docs.
- Reference-project claims: `docs/01:36,38,43-45,50-54,57-63,72-92,98-101,
  109-182,230-245`; `docs/02:157-158,343,352,356,382`; `docs/03:108-121`.
  Verified targets exist in the pinned clones.
- API endpoint literals: `docs/01:41-45` (HYP hosts, launcher/game ids),
  `docs/02:11-16` (HYP/Sophon hosts), `docs/03:431` (dispatcher template).
  These mirror code constants in `crates/model/`, `app/fetch/` and
  `app/dispatch/`; revalidate against code, do not freelance-update.
- `docs/03:53,221` says `salvage_order_refs` is production; `docs/03:22,49`
  carry the stale `RepairMode` and `classify_purge_path` names (see §2).
- `docs/03` §7.6 (`430-459`) holds a dense constants block; `docs/03:342`
  names `MASTER_KEY_BLOB_SHA256`; `docs/03:367-368,457` describe the
  `ctable.dat` copy, contested by research (§7).

## 4. Contract and audit docs (`docs/04`–`docs/06`)

- `docs/04:195-197,365,500,654,665` repeatedly defer to README's "Machine
  contracts" while restating flag/exit content; `:656-682` exit codes,
  `:701-773` SUMMARY keys, `:779-797` module layout.
- `docs/04:551` cites "a measured capture" as evidence; `:845-847` says gircap
  measures a small total — revalidate before treating as durable.
- `docs/05:44-47` "checked across version pairs", `:49-52` bundle not kept in
  tree, `:151-158` pre-pass + real run, `:258-265` route table, `:367-371`
  recorded error shapes, `:623-629` assertion table, `:704-714` module tree,
  `:735-778` shared leaf list.
- `docs/06:23-50` site/disposition table, `:68-86` test names, `:19` states
  sites are named by symbol not line — least stale-prone; keep that policy.
- Cross-reference from `README.md:1204` to `docs/05`, and from `docs/05:717-720`
  to `app/fetch/src/sophon/stream.rs`.

## 5. `gircap` documentation surface

- `tools/capture/README.md` (170 lines) — orientation, links to the five docs,
  tests, artifacts, status; `:201` has a local loopback URL (not external).
- `tools/capture/docs/00-spec.md` (1001) — spec, invariants A1–A23, CLI,
  bridge; `:106,117` full HYP/getBuild URLs (API literals, §1 rule).
- `tools/capture/docs/01-artifact-schema.md` (1046) — bundle byte layout and
  fields; example host URLs and status `200`/`404` at `:255,257,355,363,
  435-436,982,999` are CLI defaults/examples, not live measurements.
- `tools/capture/docs/02-plan.md` (294) — crate shape, test strategy, risks;
  `:171-193` describe the orchestrator and runtime.
- `tools/capture/docs/03-design-notes.md` (162) — explicitly "nothing here is
  a contract" at `:3-8`; measurements at `:35-39` are already marked
  illustrative — preserve that framing.
- `tools/capture/docs/04-bundle-differ.md` (280) — `:41-105,264-297` name
  exactly which fields are volatile and exempt them; preserve the distinction.
- `tools/capture/tools/README.md` (49) — describes `tools/capture/tools/*.py`.
- Measured counts ("~55 files", coverage numbers) appear in the spec; compare
  against the generators/tests before rewriting.

## 6. `girsync` documentation surface

- `tools/sync/README.md` (1507) — usage/CLI/contracts/tables; carries no
  live-world measurements.
- `tools/sync/DESIGN-NOTES.md` (791) — cache, planner and durability rationale;
  `:722` notes a trait was rejected as ceremony with no second implementor.
- `tools/sync/cache-json/README.md` (77) — NDJSON wire format and CLI.
- Tracing-issue explanation is duplicated in four **code** comment sites
  (`crates/log/src/test_support.rs`, `tools/sync/test-support/src/lib.rs`,
  `tools/sync/tests/stat_trust/main.rs`,
  `tools/sync/src/commands/sync/apply/test_support.rs`) — those belong to T07,
  not this prose task. Keep one canonical entry and link to it.
- Revalidate cache schema/codec and CLI claims against `tools/sync/cache/`,
  `tools/sync/src/`, `tools/sync/cache-json/`.

## 7. Research-project documentation surface

Three trees: `tools/scripts/persistent-launch-research/`,
`tools/scripts/persistent-sophon-research/`, `tools/scripts/sophon-minimal-research/`.

- **Dated by design.** `persistent-sophon-research/FINDINGS.md:3-5` says its
  numbers are recorded measurements with a 2026-11-23 context, not current
  values. Snapshot dates and "re-run the scripts" caveats are throughout.
  Do not delete a measured number merely because it is a number; qualify it.
- **Generated derivatives — do not hand-edit:** `notes-short/**`, `logs-short/**`,
  `snapshots-short/**` are extracts of gitignored dumps; the short README says
  so. `FINDINGS.md` is a condensed copy whose owners are the research
  `README.md` + `CHANNELS.md`. Fix the owner or regenerate.
- **Stale live-service measurements:** `persistent-sophon-research/README.md:
  63-64` records `config_master.json` = 920 B and `config_GIGlb.json` = 13211 B;
  rechecked values are 742 B and 8366 B. Status `200`, byte counts 1529/912/
  1019/4519/4461/8221/5888/5575/370958/71416/523/19 and "5 results"/"0 results"
  at `:59-174,187-233,287-289` need revalidation or re-dating.
- **Golden fixture data — do not edit:** `tests/fixtures/**/samples/*.json`,
  `dispatch_fields.txt`, and `persistent-sophon-research/samples/FIXTURES.md:
  24-51` (deterministic under the committed test key).
  `tests/fixtures/persistent_inputs/README.md:9-11` already says the recorded
  URLs are evidence of a capture, not live endpoints to refresh.
- **External URLs to check:** raw metadata files (§8), GitHub repos/PRs/issues
  (§8), extra repos and deepwiki links at `persistent-sophon-research/README.md:
  291-293`, `http://bt.t-ru.org/ann` at `persistent-launch-research/README.md:21`
  and `notes-short/torrent-summary.md:15` (documented as non-live, 403 from CI —
  keep the caveat).
- **Research → spec handoffs** (report, do not silently edit `docs/`):
  - `sophon-minimal-research/README.md:223-231` — `ctable.dat` copy in `docs/03`
    §7.3 should be a conditional no-op when the source is absent (compare
    `docs/03:367-368,457`).
  - same doc `:205-208` — C16's "omit `base_res_version_hash` if missing" is
    argued unreachable; ablation A says omission is catastrophic (compare
    `docs/03:318`).
  - `docs/03:328` calls `DownloadPref` "launcher metadata"; launch notes call it
    game-written progress state (conclusion agrees, premise differs).
  - `CHANNELS.md:47-57` — codename check in `docs/03` §7.3 must accept
    `hk4e_cn` for `--biz hk4e_bilibili`.
- Test/infra docs for T10: `tests/scripts/io-profile/README.md`,
  `tests/fixtures/**/README.md`.

## 8. External reference inventory

Checked while writing this package; revalidate.

| Reference | Where | State at writing |
| --- | --- | --- |
| `tokio-rs/tracing` issues #3611/#2874/#2400, PRs #3614/#3615 | `crates/log/src/test_support.rs:227-234` and three sync mirrors | All five resolve (200). Short `#3611` forms elsewhere lack a link. |
| `CollapseLauncher/Hi3Helper.Sophon`; `CollapseLauncher/Collapse` PRs #608/#505/#504 | `persistent-sophon-research/README.md:276,279,283-284` | All resolve (200). |
| `dnullptr/GenshinSlimmer` issue #19 | `persistent-launch-research/notes/PROCESS.md:103`, `notes/04-ablation-B-revisions.md:35` | Resolves (200). |
| `raw.githubusercontent.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/main/metadata/v3/stable/*` | `app/dispatch/src/metadata.rs:24-26`, research README, JSON samples | All 200; recorded sizes stale (§7). |
| `GesthosNetwork/HK4E-Sophon-Downloader`, `yaagl/yet-another-anime-game-launcher`, deepwiki links | `persistent-sophon-research/README.md:291-293` | Not checked at writing — check in T08. |
| `http://bt.t-ru.org/ann` | `persistent-launch-research/README.md:21`, `notes-short/torrent-summary.md:15` | Intentionally non-live (403 from CI); keep caveat. |

No literal submodule SHA is written in any doc or comment — the pin is always
identified via the `.gitmodules` gitlink. Keep it that way.

## 9. Reference-project revisions

- Submodules: `Collapse`, `Starward`, `GenshinSlimmer`,
  `GI-Live-Hotfix-Downloader`, `CollapseLauncher-ReleaseRepo`. Re-read
  `git submodule status` and `.gitmodules` for the actual pins.
- Verified: pinned `Starward` checkout has
  `src/Starward.RPC/GameInstall/`; upstream default branch `main` has
  `src/Starward.GameInstall/` and no `Starward.RPC`. `docs/01:28-29` states this
  correctly.
- Verified existing pinned paths: `Collapse/.../GenshinInstall.cs`,
  `Fetch.cs`, `PresetConfig.cs`; `Starward/.../GamePackageService.cs`,
  `Sophon.proto`, `HoYoPlayClient.cs`.
- Upstream-rename caveat appears in only 3 of ~11 code comments that reference
  the renamed tree (`crates/proto/src/lib.rs:33-34`,
  `app/fetch/src/sophon/proto.rs:6`, `src/repair/file/mod.rs:775-776`).
- `docs/01:60-61`: pinned proto calls tag 6 `unknown`; local wire type freezes
  it as `unknown_field6` — a byte contract, not a docs-only change.

## 10. Cross-cutting risks

- Counts, line numbers and live HTTP measurements must not be promoted into
  maintained docs. Existing policy statements to preserve:
  `REPAIR_FLOW.md:5-6,68-71` (no line numbers), `docs/01:22-30` (symbol +
  targeted lookup), `docs/03-design-notes.md:3-8,35-39`,
  `docs/04-bundle-differ.md:41-105,264-297`,
  `persistent-sophon-research/FINDINGS.md:3-5`,
  `tests/fixtures/persistent_inputs/README.md:9-11`.
- A SHA pin is stable but should yield to a targeted symbol search where one
  holds better under changes.
- Never edit captured fixture bytes/URLs or generated derivatives to "fix" a
  doc. Never change code, exit codes, key order, schemas, `--help`, golden
  output, test names or timestamps in a docs task.
- Cross-task contradictions in §2 must converge on one name across `README.md`,
  `REPAIR_FLOW.md`, `docs/03` and `docs/04`.

## 11. Code-documentation surface

- **Upstream line pins to convert to symbol searches:**
  `src/repair/purge.rs:483,540` (`GenshinInstall.cs:232-241`),
  `src/repair/phases/post.rs:655` (`GameInstallService.cs:427-445,643-661`),
  `src/repair/file/mode.rs:24` (`GameInstallService.cs:232-236`),
  `src/repair/persistent_exec.rs:373,394` (`Check.cs:91-145`),
  `app/report/src/emit.rs:173` (`GameInstallService.cs:788-849`), and
  `tools/scripts/sophon-minimal-research/README.md:212`
  (`src/repair/phases/post.rs:147` — a prose line pin, T08).
- **Recursive `rg -n 'Symbol' reference-projects/...` recipe** appears in only
  three comments: `src/repair/purge.rs:33`, `src/repair/file/temp.rs:467`,
  `crates/proto/src/lib.rs:32`; ~13 other comments cite a path/symbol without
  a reproducible lookup.
- **Explicit `reference-projects/` paths:** `src/repair/purge.rs:29-33`;
  `src/repair/file/temp.rs:464-477,752-754,924-926`;
  `src/repair/file/mod.rs:773-776`; `crates/proto/src/lib.rs:31-34`;
  `app/util-ini/src/ini.rs:83-84`; `app/dispatch/src/url.rs:34-50`;
  `app/fetch/src/hyp.rs:46-51,385-387`; `app/fetch/src/sophon/filter.rs:7-8`,
  `patch.rs:18-20`, `proto.rs:5-6`, `stream.rs:19-20`.
- **Paths cited without the prefix:** `app/util-ini/src/ini.rs:366-367,394-399`;
  `src/repair/purge.rs:483,540`; `src/repair/phases/post.rs:654-655`;
  `src/repair/file/mode.rs:23-24`; `src/repair/persistent_exec.rs:373,394`;
  `src/repair/phases/metadata.rs:307`; `app/fetch/src/hyp.rs:715`;
  `app/report/src/emit.rs:173`; `app/persistent-plan/src/placement.rs:2`.
- **Tracing bug references:** full links in
  `crates/log/src/test_support.rs:227-234`; short `#3611/#2874/#2400` forms in
  `tools/sync/test-support/src/lib.rs:839`,
  `tools/sync/tests/stat_trust/main.rs:95-96`,
  `tools/sync/src/commands/sync/apply/test_support.rs:11`,
  `app/fetch/src/sophon/patch.rs:320-321`. Version claim
  "`tracing-core` 0.1.36, upstream `main` still affected" at
  `crates/log/src/test_support.rs:234` and three mirrors needs rechecking.
- **Labelled historical observations — keep, do not erase:** measured dates
  and byte counts in `tools/capture/src/hyp/types.rs`,
  `tools/capture/src/measured_fixture.rs`, `tools/capture/http/src/tests.rs`,
  `tools/sync/leaves/src/link.rs:19`; short commit-hash incident notes
  (`d745680`, `f9352f7`) in `tools/capture/tests/capture_layout.rs` and
  `tools/capture/http/src/tests.rs`.
- **Upstream spelling to preserve:** `GetAvaliableGameSophonPatchManifests` in
  `app/fetch/src/sophon/filter.rs:19-20` is a real upstream name, not a typo to
  fix.
- No Rust comment cites `reference-projects/GenshinSlimmer` or
  `GI-Live-Hotfix-Downloader`; no comment contains a raw SHA pin.
