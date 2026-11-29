# Docs-sync research baseline

A static inventory of the documentation surface and its external references,
used to size and locate the work in `tasks/`. It is **not** an instruction to
edit any line named here. Every claim, path, line range, URL and revision below
must be revalidated against the current tree and the live web by the session
that touches it; an unverifiable item is left alone and reported as a
follow-up. Line numbers are from the state at which this package was written.

The counts, inventories and `path:line` pointers below are **locators, not a
style to copy into the result**. See `README.md` § "Volatility policy": prefer
symbol names and targeted searches in committed docs; keep a SHA pin only where
a claim genuinely needs a historical revision. A rewrite that preserves these
literals unchanged has not finished the job.

Sections are numbered to match the task boundaries in `README.md`.

---

## 1. Documentation surface map (core)

| File | Lines | Purpose |
| --- | --- | --- |
| `README.md` | 985 | Canonical user/agent contract: doc map 12–21, entry points 36–106, action graph 108–151, machine contracts 153–345, simplifications/resume 347–358, build/usage 360–443, flag table 445–477, `--with-persistent` 483–508, logging 517–706, testing 708–950, low-disk rationale 952–985 |
| `REPAIR_FLOW.md` | 1138 | Visual flow atlas: 22 Mermaid diagrams across five zoom levels, index 33–58; every node a real function and every anchor a `path:line`; sources 1127–1138 |
| `docs/01-repair-findings-and-verdict.md` | 286 | Findings/verdict vs the two launchers: reference projects 7–19, discovery 21–56, repair vs update 80–91, disk behaviour 93–168, verdict 170–210, file/API reference 212–229, persistent update 233–286 |
| `docs/02-repair-chunk-spec.md` | 476 | Language-agnostic chunk-repair spec: constants 9–20, I/O/exit 22–45, steps 0–8 47–409, disk argument 411–450, failure modes 452–467, non-goals 469–476 |
| `docs/03-repair-rust-implementation-plan.md` | 455 | Rust implementation plan: crate layout 11–66, CLI 68–99, spec→code map 101–124, testing 126–160, logging 162–185, v1 limits/write modes 187–229, persistent tier 233–455 |
| `docs/04-scope-limitation-spec.md` | 856 | Shipped scope/ceiling spec: problem 12–73, rules 76–188, flags A1–E5 191–571, pipeline order 574–634, exit codes 637–674, SUMMARY keys 677–740, modules 744–803, not shipped 806–819, persistent 823–856 |
| `docs/05-artifact-bridge-spec.md` | 778 | Shipped bridge spec: claim 14–86, placement 89–143, two gates 147–245, replay server 249–483, driver 487–530, isolation 533–613, assertions 617–675, failure modes 679–698, module tree 702–720, non-goals 724–778 |
| `docs/06-panic-audit.md` | 98 | Panic-safety audit: scope/rule 3–13, site/disposition table 23–50, invariants 56–64, pinning tests 70–86, gaps 92–98 |

No `#anchor` markdown links and no URLs in any of these eight files; their
cross-references are plain-text `§n` and `path:line`. That makes link rot a
matter of path/anchor correctness, not HTTP availability, for this set.

Authority map: **README** owns CLI flags, defaults, exit codes, SUMMARY keys
and operator gates; **D02** owns the algorithm; **D03 §7** owns persistent-tier
design; **D04** owns scope/ceiling rationale; **D05** owns the bridge; **D06**
owns panic dispositions; **REPAIR_FLOW** is a derived visual index, not an
authority.

---

## 2. Root orientation docs (`README.md`, `REPAIR_FLOW.md`)

### 2.1 README — duplication and incompleteness

- 464 and 501–502 repeat the same two links (`docs/01 §6` and `docs/03 §7`).
- The "two write modes resume differently" paragraph at 354–358 is repeated
  almost verbatim at 974–979.
- `kept_bytes` at 203–206 effectively duplicates `D02:443–450`.
- The entry-point table 99–106 lists only ~9 test binaries and omits existing
  `tests/repair.rs`, `repair_plan.rs`, `repair_scan.rs`, `repair_scope.rs`,
  `repair_limits.rs`, `repair_purge.rs`, `repair_post.rs`, `repair_writer.rs`,
  `repair_persistent.rs`, `run_lock.rs`, `process.rs`, `contracts.rs`.
- 456 says `--max-delete-bytes` is re-checked on the post-repair pass's own
  candidates; `D04:351–355` says it is evaluated **once over the union of both
  passes**. README, D02 and FLOW agree with README; D04 is the outlier.
- Stale-prone exact claims: 259–273 exit codes, 277–279 channel pairs, 330 lock
  path, 342 legacy lock, 362–366 toolchain/MSRV, 374–383 dev tools and the
  standalone `bundle_shapes` package, 450–451 flag ceilings, 719 consolidated
  test root, 738–751 bench names/env vars, 780–784 `no unsafe` claim, 797–800
  doctest locations, 802–830 host-skip switches, 933–935 `-202` fallback,
  464/483–502 persistent contract, 504–508 manual verification steps.

### 2.2 REPAIR_FLOW — anchor drift

The document states at 4 that `path:line` anchors point at the current checkout
and at 1127–1129 that its sources are README, D02, D03 and the Rust sources.
Verified drifted anchors (claimed → actual):

| FLOW | Actual |
| --- | --- |
| 161 `failed_file_outranks_limit` `mod.rs:1558` | `src/repair/mod.rs:1597` |
| 297 `fetch_plan_network` `:369` | `:378` |
| 302 `build_and_assert_plan` `:500` | `:536` |
| 305 `publish_plan` `:988` | `:1026` |
| 421 `plan_work_and_purge` `:698` | `:736` |
| 449 `execute_phase` `:1069-1218` | starts `:1107` |
| 458 `prepare_install` `:1229` | `:1268` |
| 459 `acquire_lock` `:1263` | `:1302` |
| 717 `repair_all` `mod.rs:327` | `src/repair/file/mod.rs:365` |
| 718 `repair_one_file` `mod.rs:642` | `src/repair/file/mod.rs:693` |
| 774 `attempt_inplace_inner` `inplace.rs:92` | `:83` |
| 801/810 `verify_and_retry`/`read_after_redo` `inplace.rs:720`/`:810` | `:825`/`:915` |
| 820 `attempt_temp` `temp.rs:32` | `:32` is `Absent,` |
| 865 `stream_chunk_to` `stream.rs:430` | `app/fetch/src/sophon/stream.rs:512` |
| 1082 `run_check_only` `mod.rs:1415` | `:1454` |

Accurate samples include `src/main.rs:15/77/106/124/130/153/154`,
`src/repair/mod.rs:104/135`, `app/repair-policy/src/lib.rs:81/109`,
`check.rs:60/111/291`, `Cargo.toml:41/44`. Other stale-prone counts: 3/13/39
"22 diagrams / seven stages / five-way fan-out", 369–371 "four-slot peak, two
slots each", 402–406 "5 attempts, 64 MiB cap, misspelled `chuncks`", 689 "10 s
ticker", 954–958 "53 members / 42 / ten dev tools", 875/907 retry statuses.
Unique caveat worth preserving: 1111–1113 explains why `--scan` can report a
same-length content change as intact and why omitting it avoids that.

---

## 3. Repair design and spec docs (`docs/01`–`03`)

- `D01:7–19` defines the four reference-project roles; 25–56, 60–78, 84–86,
  123–168 and 214–229 cite reference-project files and exact line ranges.
  30–31 carry the only URLs in D01 (HYP hosts). 32–34 launcher/game ids are
  duplicated in `D02:13–14`. 262–264 attributes key/seed to Collapse release
  metadata without naming a revision.
- `D02:11,15–16` carries the HYP/Sophon host URLs; 153–155, 336, 345, 349,
  365, 375–376 cite Collapse/Starward paths. **163 says chunks within a file
  are strictly sequential — stale against README:451 and FLOW:720–721**
  (`--chunk-window`, staged tier). 166–178/425–441/428–432 restate write modes;
  434–435 is verbatim-duplicated at `D03:205`. 55–56 vs 92/461 describe the
  legacy `-202` fallback differently. 443–450 `kept_bytes` duplicates README.
  D03 §7 is the authority for persistent design; D01 §6 agrees on marker names.
- `D03:8,85,150,243–244` hold the doc cross-links; 427 is a dispatcher template
  URL; 339–340 names release metadata files; 251/338–345 attribute the key/seed
  unwrap. Stale-prone: 22 (`RepairMode` now in `app/repair-policy/`), 32, 53,
  66, 88–95 (exit-code duplicate and an ambiguous `1` vs `3` for a bad game
  dir), 109, 114, 121–124 (claim of a fixed pool cap not scaled by `jobs`),
  151–160, 195–217, 227–228, 283–345, 399, 427–448.

---

## 4. Contract and audit docs (`docs/04`–`06`)

- `D04` has one markdown link (826) and many plain-text `§` refs; no external
  URLs. **351–355 ("union of both purge passes") contradicts README:456,
  D02:384–389 and FLOW:630** — the clearest substantive drift. Other
  stale-prone ranges: 198–211 glob rules, 221–226 "selected nothing" exit 1,
  244–249 B1, 260–268 B2/A6, 304–315 CAS, 331–355 B3/B4, 437–459 PLAN/
  `--plan-out`, 477–492 D1 base override, 516–517 retries, 547–560, 617–666,
  714–727 SUMMARY keys, 755–772 modules, 845–848 persistent keys.
- `D05` has no markdown links and no external URLs; 29–35 duplicates README:
  921–929 and 81–85 duplicates README:930–932. Stale-prone: 149–190 Gate 1
  commands, 203–245 resolution, 251–355 replay routes/rewrite/`-202`,
  365–390 not-found shapes, 431–483 caching/trace parsing, 495–529 flag table,
  541–646 PLAN lines and assertions, 717–720 trace-log note. The operator gate
  commands at README:730–735/891–895 agree with D05:165–169/179–181 today.
- `D06` is the least stale-prone (symbols, not lines) and authoritative for
  panic dispositions; 25–50 symbols, 56–64 invariants, 70–86 pinning tests,
  92–98 gaps. Keep that policy when updating it.

---

## 5. `gircap` documentation surface

38 first-party Markdown files were inventoried across `tools/` and `tests/`;
one vendored licence file under a `.venv` is excluded, and the generated
`artifacts/.../README.md` is regenerable and not a task target.

| File | Lines | Authority |
| --- | --- | --- |
| `tools/capture/README.md` | 227 | Orientation only: links 45–49, nextest config 57, manual-tests 67–75, `--out` layout 93–100, `schema_version: 3` 133–143, status table 152–162, gate commands 184–198, bridge spec link 208, duplicated doc table 212–215 |
| `tools/capture/docs/00-spec.md` | 1223 | **Spec authority**; URLs 106, 117; retcode shapes 139–148; protobuf/zstd/MD5 facts 188–241; A1–A23 table 637–664; CLI defaults 781–851; bridge procedure 978–1158; self-declares "code wins" at 6–8 |
| `tools/capture/docs/01-artifact-schema.md` | 1217 | **Byte authority**; `schema_version: 3` 5/118, gzip/budget/cap defaults 16–21/138–139/426/488/503, tree 31–75, escaping 80–90, atomicity 98–110, illustrative URLs 250/252/350/358/430/431/977/994, example file names 634/682/966/1002/1123 are from an older bundle |
| `tools/capture/docs/02-plan.md` | 349 | Crate structure authority; links 5–7/55/304/306, module tree 61–160, "largest modules" 166, dependency claims 176–207, test layers 238–252, gate blind-spots 287–307 (duplicated), risk table 313–323, deferrals 329–349. `:304` has a stray backtick in a link label |
| `tools/capture/docs/03-design-notes.md` | 160 | Rationale only, "nothing here is a contract"; box leak 75–81, gate table 91–96, mutation examples 125–131, PowerShell/rename trap 135–149, perf finding 170–190. §3 duplicated in `02-plan` and `04-bundle-differ` |
| `tools/capture/docs/04-bundle-differ.md` | 350 | Differ authority; scrub predicate 89–90, raw-diff list 45–49, mutation list 143–154, search complexity 241–245, volatility table 277–288, reproduce commands 316–322 |
| `tools/capture/tools/README.md` | 49 | Script usage; links 3/15 (`:15` claims §4.1 but the target has no such anchor), file inventory 14–21, commands 27–41 |

Duplication: the doc table at `capture/README.md:41–49` and `:212–215`;
`README:145–167` ↔ `00-spec` §4/6/7; `README:179–204` ↔ `00-spec:978–1158`;
A-IDs in `00-spec` §6 ↔ `01-artifact-schema` §16 ↔ `02-plan:344`; gate
blind-spots in `02-plan:287–307` ↔ `03-design-notes` §3 ↔ `04-bundle-differ`
§1–3.

---

## 6. `girsync` documentation surface

| File | Lines | Authority |
| --- | --- | --- |
| `tools/sync/README.md` | 1750 | **User-facing behaviour/flags**; anchors 120/170/449/732/830/1122/1493 (all resolve today), source layout 28–63, flags 90–104, NDJSON 108–117, stat-trust 178–204, exit-3 rules 237–281, rw defaults 290–306, canonical digest order 380–393, `COMMIT_INTERVAL` 414–418, cache rules 434–467, comparison 498–528, output table 629–770, exit codes 1443–1448, env switches 1526–1594, bench 1602–1619, cache names 1238–1272. No external URLs |
| `tools/sync/DESIGN-NOTES.md` | 919 | **Why/invariants**; disclaims historical claims at 10–12; lock-order 52–59, path helpers 101–171, digest set 178–207/365–399, link validation 211–245, mkdir/hard-link/shared-storage safety 262–351, copy-name/lock protocol 425–705, "not on the table" 714–778, limits 792–848, thresholds 908–919 |
| `tools/sync/cache-json/README.md` | 77 | **Converter authority**; commands 13–22, exit-3 cases 27–29, stream shape 41–48 (`CACHE_VERSION = 4` verified in `cache/src/schema.rs:27`), canonical digests 52–57, temp names 66–74, read seams 91–96 |

Duplication: the long shared-leaves paragraph at `sync/README.md:10` overlaps
core-doc crate prose; `README:106–117` ↔ `cache-json/README`; six passages
(354–359, 871–880, 1383–1389, 1659–1661, 1675–1683, 1684–1693) overlap
`DESIGN-NOTES`.

---

## 7. Research-project documentation surface

Authority within this tree is `notes/*.md` for findings, `notes/PROCESS.md`
for procedure, and the full report/converter README for conclusions;
`*-short/` directories are regenerated derivatives from gitignored dumps and
must not be hand-edited as a way to change a fact.

- `tools/persistent-sophon-research/README.md` (383) — authoritative full
  report; URLs 62–63, 72, 87, 103, 122–123, 144–148, 158, 164, 259, 262, 266,
  374, 380; source line-ranges 68, 79–81, 130, 172, 234–235, 240, 244, 248,
  299–300, 325; headline 3–20; counts 126 (3164), 166–183, 193–210, 222–225;
  caveats 284–305; reproduction 338–349; corrupted control chars 270/272.
- `tools/persistent-sophon-research/CHANNELS.md` (87) — three-biz authority;
  source ranges 15–16, seed/fingerprint tables 21–37, MD5 checks 63,
  res/data/silence tables 67–88, **3168 rows** at 92–98 contradicting
  `README.md:126` and `FINDINGS.md:11` (3164).
- `tools/persistent-sophon-research/FINDINGS.md` (45) — condensed duplicate,
  stale on 3164 at `:11`; authority is README + CHANNELS.
- `tools/persistent-sophon-research/samples/FIXTURES.md` (64) — authoritative
  for fixture digests/provenance (XXH64 vectors 19, size/MD5 table 26–33,
  fingerprint 35–36, descriptor 49–65).
- `tools/persistent-launch-research/README.md` (91) — index only; 48–73
  duplicates `notes/00`, 75–86 duplicates `notes/01`–`05` and `*-short/`.
- `tools/persistent-launch-research/notes/PROCESS.md` (109) — procedure;
  paths 18–22, snapshot command 45, counts 50/54/61–62/71–72/78, ablation
  paths 107–109, `issue #19` at 103.
- `tools/persistent-launch-research/notes/00`–`05` (116/89/52/42/30/32) —
  original findings with exact byte counts, hashes, marker values and log line
  quotes; these are evidence, not claims to be silently rewritten.
- `tools/persistent-launch-research/notes-short/` (5 files + README),
  `logs-short/` (2), `snapshots-short/` (2) — generated extracts; keep the
  "regenerated, do not hand-edit" warnings (e.g. `notes-short/README.md:3–5`,
  `logs-short/README.md:3–10`, `snapshots-short/README.md:3–10`).
  `notes-short/torrent-summary.md:15` holds `http://bt.t-ru.org/ann`.
- `tools/sophon-minimal-research/README.md` (231) — authoritative conclusions;
  Starward line-range audit 144–174, set equivalence 78–100, MD5s 104–132,
  conclusions 190–220, caveats 222–231.
- `tools/sophon-minimal-research/PROCESS.md` (64) — reproduction; local venv
  path 23, commands 26–34, `rg` audit 40–41.
- `tests/scripts/io-profile/README.md` (102) — Windows job-object profiler;
  all referenced scripts exist; CSV names 21–24, host-specific paths 36/59–60.
- `tests/fixtures/persistent_inputs/README.md` (6) — points at
  `persistent-sophon-research/samples/FIXTURES.md` as digest authority.

---

## 8. External reference inventory

Counts are for tracked text files outside `reference-projects/`, `target/` and
`artifacts/`: ~1,564 URL-bearing lines, 732 `github.com` lines (696 are
`Cargo.lock` registry boilerplate and are **not** in scope), 18
`raw.githubusercontent.com` lines, 5 `tracing` issue/PR links, 16 SHA-pinned
Starward links and 1 SHA-pinned Collapse link. Mock/test URLs
(`127.0.0.1:*`, `*.test`, `*.example`, `*.invalid`) are not external resources
and need no availability check.

### 8.1 SHA-pinned source links — the highest-priority revalidation

Starward pin `3e2da5ffecde252211edb74b850ee13d6b93f6dd` is used by 16 links of
the form `https://github.com/Scighost/Starward/blob/<sha>/<path>#L<a>-L<b>`:

| File:line | Target |
| --- | --- |
| `app/fetch/src/hyp.rs:50` | `src/Starward.Core/HoYoPlay/HoYoPlayClient.cs#L108-L113` |
| `app/fetch/src/hyp.rs:362` | `.../HoYoPlayClient.cs#L106-L126` |
| `app/fetch/src/hyp.rs:363` | `.../HoYoPlayClient.cs#L224` |
| `app/fetch/src/sophon/filter.rs:7` | `src/Starward.RPC/GameInstall/GamePackageService.cs#L742-L769` |
| `app/fetch/src/sophon/patch.rs:18` | `.../GamePackageService.cs#L322-L341` |
| `app/fetch/src/sophon/proto.rs:5` | `src/Starward.RPC/GameInstall/Sophon.proto#L8-L30` |
| `app/fetch/src/sophon/stream.rs:19` | `.../GamePackageService.cs#L822-L864` |
| `app/util-ini/src/ini.rs:83` | `.../GamePackageService.cs#L47-L70` |
| `crates/proto/src/lib.rs:31` | `src/Starward.RPC/GameInstall/Sophon.proto#L8-L30` |
| `src/repair/file/mod.rs:754` | `src/Starward.RPC/GameInstall/GameInstallHelper.cs#L330-L331` |
| `src/repair/file/mod.rs:755` | `.../GameInstallHelper.cs#L443-L459` |
| `src/repair/file/temp.rs:464` | `src/Starward.RPC/GameInstall/GameInstallFile.cs#L100-L131` |
| `src/repair/file/temp.rs:465` | `src/Starward.RPC/GameInstall/GameInstallHelper.cs#L347-L360` |
| `src/repair/file/temp.rs:473` | `.../GameInstallHelper.cs#L342-L343` |
| `src/repair/file/temp.rs:748` | `.../GameInstallHelper.cs#L374-L412` |
| `src/repair/file/temp.rs:918` | `.../GameInstallHelper.cs#L443-L459` |

The same SHA is named without a URL in the vendored proto header
`crates/proto/proto/Sophon.proto:1-2`.

Cross-check at research time: the SHA exists as a local object dated
2026-09-04 but is not reachable from any local ref and is not an ancestor of
the checkout; the local/remote-ancestor checkout HEAD is `df8ae07…`. Of the
cited files, only `HoYoPlayClient.cs` changed between the pin and that HEAD
(+421/−104, 326 → 586 lines): at the pin L106–L126 is the `BuildHypUrl`
construction and L222–L225 `GetGameDeprecatedFileConfigAsync`, while at HEAD
L106–L126 is XML-doc plus `GetGameInfoAsync` and L224 `GetGameChannelSDKAsync`;
`BuildUrl` moved to L88. The other 13 links target files with no diff, so only
their SHA is old, not their line ranges. Upstream head renamed
`src/Starward.RPC/GameInstall` to `src/Starward.GameInstall`, so a blind retarget
to the latest upstream commit breaks every `Starward.RPC` link.

Collapse pin `dc47259171794596331dffcf90db85a6ac0415ac` is used once:
`src/repair/purge.rs:30` → `CollapseLauncher/Classes/InstallManagement/Genshin/GenshinInstall.cs#L177-L263`.
It is an ancestor of the local checkout `b4a3805…`; the file changed by 3/3
lines and `GetUnusedFileInfoList` still begins at L177 there.

### 8.2 Unpinned GitHub / release-repo links

- `.gitmodules:3,6,9,12` — the four clone URLs (availability check; no line
  ranges).
- `tools/persistent-sophon-research/README.md:259` Hi3Helper.Sophon repo,
  `:262` PR 608, `:266` PR 505 and 504, `:374` CollapseLauncher-ReleaseRepo,
  `:380` GenshinSlimmer repo.
- `.config/nextest.toml:18` nextest releases.
- `crates/log/src/test_support.rs:213,214,216,218,219` — five tracing
  issue/PR links explaining test-support behaviour.
- `app/dispatch/src/metadata.rs:24-26` — production
  `raw.githubusercontent.com/CollapseLauncher/CollapseLauncher-ReleaseRepo/main/metadata/v3/stable`
  constants, mirrored in `tools/persistent-sophon-research/README.md:62-63`
  and the two `metadata_summary.json` fixtures
  (`tests/fixtures/persistent_inputs/samples/` and
  `tools/persistent-sophon-research/samples/`, lines 4-6, 89, 169, 249).
- `tools/persistent-sophon-research/README.md:255,270,272,274-275` —
  plain-text search queries and two named projects without URLs;
  `:270,272` also contain stray `0x1A` control characters that need repair.
- `tools/persistent-launch-research/notes/04-ablation-B-revisions.md:34` and
  `notes/PROCESS.md:103` — `GenshinSlimmer issue #19` with no URL.
- `tools/persistent-sophon-research/fetch_metadata.py:43-44` — the release
  URL is split across two source lines; still valid when concatenated.
- `tools/persistent-launch-research/notes-short/torrent-summary.md:15` —
  `http://bt.t-ru.org/ann`, likely unreachable from CI.

### 8.3 Live endpoint URLs in docs (availability + currency)

- `docs/01-repair-findings-and-verdict.md:30-31` — HYP bases.
- `docs/02-repair-chunk-spec.md:11,15,16` — HYP/Sophon bases.
- `docs/03-repair-rust-implementation-plan.md:427` — `query_cur_region`.
- `tools/capture/docs/00-spec.md:106,107,117` — full `getGameConfigs`,
  `getGameBranches`, `getBuild` URLs.
- `tools/persistent-sophon-research/README.md:72,87,103,122-123,144-148,158,164`
  — dispatcher template, two full dispatcher queries, a `7.2_live` URL,
  `output_<id>_<hash>` manifest URLs, a full HYP query and a full `getBuild`
  URL with an embedded password, a manifest URL, a chunk URL.
- Redacted/placeholder URLs that cannot be fetched are deliberate:
  `tools/capture/docs/01-artifact-schema.md:250,252,350,358,430,431,977,994`
  and `tools/persistent-sophon-research/README.md:148,164`. Do not "fix" them
  into invented live URLs; verify that each still reads as an obvious
  placeholder.
- Captured-production-URL fixture sets that pin an old game version
  (`7.2_live`, `output_49530578_62f1ec6cdb`, `output_49419538_604495f667`,
  `output_49291486_c25ba650a6`):
  `tests/fixtures/persistent_inputs/samples/{dispatch_summary.json,hk4e_cn.dispatch_summary.json,hk4e_bilibili.dispatch_summary.json,metadata_summary.json,dispatch_fields.txt}`
  and their copies under `tools/persistent-sophon-research/samples/`. These are
  evidence of a capture, not live references; a note stating that is preferable
  to rewriting fixture bytes.
- In-code literal CDN URLs that are documentation-adjacent, not
  availability-checked runtime dependencies:
  `app/fetch/src/sophon/stream.rs:1400`, `app/fetch/src/sophon/patch.rs:571`,
  `tools/capture/src/hyp/types.rs:797,801`, `tools/capture/src/http/tests.rs:15,27`,
  `app/dispatch/src/tests.rs:317,326,331`, `crates/model/src/region.rs:38,39,46,47,212,216,220,224`.

### 8.4 No-URL citations of reference-project files

All paths listed in `docs/01`, `docs/02`, `docs/03`, `README.md`,
`tools/sophon-minimal-research/*` and `tools/persistent-sophon-research/*`
were checked against the local clones and exist, with one exception:
`Hi3Helper.Sophon/Test/SophonUpdatePreload/launchSettings.json` (cited around
`tools/persistent-sophon-research/README.md:237` and `:379-380`) is actually at
`Hi3Helper.Sophon/Test/SophonUpdatePreload/Properties/launchSettings.json`;
the cited line 5 is the `getPatchBuild`/`ScatteredFiles` command line.

---

## 9. Reference-project revisions

`.gitmodules:1-12` declares four gitlinks; all are clean and the recorded
gitlink equals the checked-out HEAD.

| Project | Local pin | Local date / subject | Upstream default head | Delta |
| --- | --- | --- | --- | --- |
| Collapse | `b4a3805a4af0a9f382f907fb518a5ecb11c13f30` | 2026-11-17, plugin ComObject leak fix | `97725b0bed7883ee4f9d29fe3adeff9893bd122c` (2026-11-28) | 5 behind |
| Starward | `df8ae07b5ad4c9c6cb70d288488ce8073ce01478` | 2026-10-12, fusioncache filecache | `acb272dfc4cad2267f0e3486276633b11b478626` (2026-11-26, 0.19.2) | 5 behind |
| GenshinSlimmer | `f008c6467b0e6fc09ae62a15d59b7eabc85d77d8` | 2026-11-15, live revision auto-fetch | same as local | up to date |
| GI-Live-Hotfix-Downloader | `4e09a46fafac78da9937cd2631b478a4a5995937` | 2026-07-19 | same as local | up to date |

Collapse has 12 nested submodules of its own; the cited `Hi3Helper.*` code
lives there (for example `Hi3Helper.Sophon` at
`4518394d08ae4dd1f279a02331c09baf8dfee41b`). A "newest revision" check for a
`Hi3Helper.*` file must resolve the nested gitlink, not just the Collapse
superproject head.

Locally, every cited file exists and every checked line/range matches the
claim except the `launchSettings.json` path in §8.4. At Starward's upstream
head the `src/Starward.RPC/GameInstall` tree was renamed, so path-and-line
claims are valid against the pinned checkout, not automatically against the
newest upstream commit. This is the central revalidation decision of the
effort: **update a link only when its claim still holds at the target
revision; otherwise update the claim and the link together, or keep a
clearly-labelled pin to the local checkout.**

---

## 10. Cross-cutting risks

- Three `HoYoPlayClient.cs` line-range links are stale even at their own pin
  (§8.1); 13 others carry only an old SHA.
- The two large reference checkouts are 5 commits behind upstream, but their
  newer heads move or rename cited files; "newest revision" is not
  automatically "correct revision".
- Research notes pin exact line numbers in reference-project files. A rewrite
  that retargets the revision must re-derive those line numbers or explicitly
  scope them to the pinned checkout.
- One corrupted-control-character pair in
  `tools/persistent-sophon-research/README.md:270,272` and one missing path
  segment in a Collapse citation are concrete defects to fix.
- Documentation-adjacent contract surfaces that must not drift while prose is
  rewritten: `--help`/golden output, exit codes, report key order, artifact
  schema version links, and fixture path names.
- Nearly every item in this report is volatile by construction: line ranges,
  counts, member/file inventories, "latest" labels and example values. The
  tasks must convert them into stable references, not migrate them verbatim.

---

## 11. Code-documentation surface

Documentation is not only Markdown. Code comments carry the same claims, and
the SHA-pinned source links from §8.1 live mostly in `///` blocks:

- 16 Starward links plus the vendored proto header (§8.1) sit in
  `app/fetch/src/{hyp.rs,sophon/filter.rs,sophon/patch.rs,sophon/proto.rs,sophon/stream.rs}`,
  `app/util-ini/src/ini.rs`, `crates/proto/src/lib.rs`,
  `crates/proto/proto/Sophon.proto`, `src/repair/file/{mod.rs,temp.rs}`.
- The one Collapse SHA link sits in `src/repair/purge.rs:30`; no-URL
  reference-project claims also sit in `app/dispatch/src/url.rs`,
  `app/dispatch/src/metadata.rs`, `app/persistent-plan/src/placement.rs`,
  `src/repair/phases/post.rs`, `crates/log/src/test_support.rs`, and the
  `tests/fixtures` JSON samples.
- Comment-heavy modules by `//!`/`///` line count include
  `tools/sync/cache/src/open.rs` (879), `cache/src/db/cachedb.rs` (530),
  `tools/capture/src/emit/index.rs` (503), `tools/capture/test-support/src/lib.rs`
  (454), `src/repair/file/inplace.rs` (423), `app/util-path/src/path.rs` (397),
  `src/repair/file/mod.rs` (391), `tools/sync/tests/sync.rs` (389),
  `src/repair/mod.rs` (383), `tools/sync/src/util.rs` (381),
  `app/test-fixtures/src/lib.rs` (366), `app/fetch/src/sophon/stream.rs` (348),
  `tools/capture/src/blobs/mod.rs` (341). Every one of these is a "docs"
  surface for this effort; none is a behaviour change.
- The root `Cargo.toml` dependency comments and `README.md:517–706` describe the
  same shared-leaf ownership policy; they must agree after any rewrite of
  either. `REPAIR_FLOW.md:1131–1138` lists the same leaves.
