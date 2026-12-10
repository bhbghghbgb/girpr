# `girpr` repair process — visual flow atlas

From **process launch** to **process exit**, one diagram per stage and phase, from the OS
view down to the value leaves and resume state machines. Every node names a real function,
type, event or constant in this repository;
**no line numbers are published** because they drift with every edit. Use the targeted
lookups under **Locating a node** to find a symbol in the current tree. The binary is a
thin shim — `src/main.rs` — that owns CLI parsing, logging bootstrap, the single
`SUMMARY` emission and the exit mapping, and consumes the report plane directly
(`src/main.rs`). All repair behavior lives in the library, coordinated by `repair::run`
in `src/repair/mod.rs`, which owns **only** phase order and the exit-code contract.
`README.md` is the authority for CLI flags, defaults, exit codes, `SUMMARY` keys and
operator gates; this atlas is a derived visual index, not a second contract. When a node
names a flag default, an exit code or a `SUMMARY` key it is naming the node, not
stipulating its value: read the value from `README.md`'s Machine contracts or from the
owning symbol named on the node. Repair and check-only work run through one bounded
unit executor in `src/repair/jobs.rs`: persistent assets and base files share a single
`--jobs` window and one progress ticker, and check-only is that executor in verify-only
mode (base files in plan order, then one persistent block).

> **How to read this atlas**
> - **L0** — the operating-system view (process, runtime, exit status).
> - **L1** — the top-level stages, split into a read-only **plan half** and a
>   write-capable **execute half**.
> - **L2** — one diagram per phase (metadata, manifest, plan, check, repair, post,
>   purge, persistent, ceilings, reporting).
> - **L3** — the per-file algorithm: in-place tiers, temp mode, streamed chunk
>   download.
> - **L4** — the supporting value/decision leaves, including write-mode
>   resolution, and the resume state machines.

Colour legend used in flowcharts:

| Class | Meaning |
|---|---|
| `plan` (blue) | read-only; no install mutation |
| `exec` (orange) | write-capable; may mutate the install |
| `net` (purple) | network / server call |
| `data` (green) | data artifact handed between phases |
| `exit` (red) | a terminal outcome with an exit code |

---

## Index

| # | Level | Diagram | Type |
|---|---|---|---|
| 1 | L0 | Process lifecycle — launch to exit | flowchart |
| 2 | L0 | Exit-code decision map | flowchart |
| 3 | L1 | The whole run in one picture: two halves, all stages | flowchart |
| 4 | L1 | Data hand-off between phases | flowchart |
| 5 | L2 | `plan_phase` in full | flowchart |
| 6 | L2 | `metadata::fetch` — two HYP waves plus local reads | sequenceDiagram |
| 7 | L2 | `fetch_plan_network` — the manifest fan-out | flowchart |
| 8 | L2 | `build_and_assert_plan` — plan, scope, scan, ceilings | flowchart |
| 9 | L2 | `execute_phase` in full | flowchart |
| 10 | L2 | Files-cleanup: `plan_purge` → `apply_purge` | flowchart |
| 11 | L2 | Resource ceilings: refusal vs hard stop | stateDiagram-v2 |
| 12 | L2 | The `--with-persistent` tier | flowchart |
| 13 | L2 | Post-phase and the final `config.ini` bump | flowchart |
| 14 | L2 | Stdout record stream and the log channel | sequenceDiagram |
| 15 | L3 | Per-file repair: complete decision flow | flowchart |
| 16 | L3 | In-place path internals and the two tiers | flowchart |
| 17 | L3 | Temp path internals and resume-by-length | flowchart |
| 18 | L3 | Streamed chunk fetch, decode and digest gate | sequenceDiagram |
| 19 | L3 | `--check-only` verification detail | flowchart |
| 20 | L4 | Write-mode resolution | flowchart |
| 21 | L4 | Module / crate dependency map | flowchart |
| 22 | L4 | Resume state machine — same install, next run | stateDiagram-v2 |
| 23 | L4 | Fast-resume session state machine | stateDiagram-v2 |

Rows are grouped by zoom level; the number is the section id, so an L3 diagram is never
placed below the L4 block.

---

## Locating a node

Every node names a real function, type, event or constant. Line numbers are not
published: they drift with every edit. Each lookup below is a targeted search from
the repository root for a symbol, so it keeps working after edits and file moves.
Diagrams reuse the same symbols; find one and follow its call sites.

```text
# 1-2  launch, exit table and process status
rg -n 'fn main\b|fn run\b|fn parse_args\b|repair_run|summary_record' src/main.rs
rg -n 'define_exit_table|pub enum RunExit' src/config.rs
rg -n 'macro_rules! define_exit_table' crates/exit/src/lib.rs
rg -n 'fn clap_error_code' crates/cli/src/shims.rs

# 3-5  phase order and the plan half
rg -n 'pub async fn run\b|async fn plan_phase|async fn execute_phase|async fn fetch_and_report|async fn fetch_plan_network|async fn build_and_assert_plan|fn publish_plan|async fn plan_work_and_purge|struct PlanPhase|enum PlanOutcome' src/repair/mod.rs

# 6  metadata
rg -n 'pub async fn fetch\b|struct Meta' src/repair/phases/metadata.rs

# 7  manifest fan-out and decode gate
rg -n 'fn fetch_latest|fn local_reuse_map|ManifestBudget' src/repair/phases/manifest.rs app/fetch/src
rg -n 'pub async fn stream_chunk_to|fn try_stream_chunk' app/fetch/src/sophon/stream.rs

# 8  plan, scope, scan
rg -n 'fn build_plan|struct PurgeKeys|struct PathScope' app/repair-plan/src
rg -n 'fn scan_plan|struct ScanReport' src/repair/scan.rs
rg -n 'fn check_preflight|struct Limits|struct Preflight|enum LimitHit' src/repair/scope/limits.rs

# 9  execute half
rg -n 'fn prepare_install|fn acquire_lock|fn write_explicit_audio|async fn run_stale_sweep|async fn run_purge_before|async fn run_check_only|async fn run_purge_only|fn install_run_limits|async fn run_post|fn apply_run_flags|fn failed_file_outranks_limit|fn finish\b' src/repair/mod.rs
rg -n 'async fn run_units|enum Unit|enum Purpose|async fn dispatch_unit|fn dispatch_check_unit|fn fold\b' src/repair/jobs.rs

# 10  cleanup
rg -n 'pub fn plan_purge|pub fn apply_purge' src/repair/purge.rs

# 11  ceilings and meters
rg -n 'pub struct Meter|fn reserve_|fn settle_' app/report/src/ledger.rs

# 12-13  persistent tier and post phase
rg -n 'fn query|fn build\b' src/repair/persistent.rs
rg -n 'fn fetch_all_manifests|fn parse_manifest' app/fetch/src/persistent.rs
rg -n 'async fn download_one|fn relocate_stranded_av|fn prerequisites' src/repair/persistent_exec.rs
rg -n 'pub async fn run\b|fn move_audio_cache|fn purge_after_pass|fn publish_persistent|write_config_ini' src/repair/phases/post.rs app/util-ini/src

# 14  records
rg -n 'pub fn emit\b|pub fn summary_record' app/report/src/emit.rs
rg -n 'pub struct Record' app/report/src/record.rs
rg -n 'struct ProgressGuard|struct PhaseTimer' app/report/src

# 15-18  per-file, in-place tiers, temp path
rg -n 'async fn repair_one_file|const MAX_ATTEMPTS|const CHUNK_FETCH_WINDOW' src/repair/file/mod.rs
rg -n 'pub async fn repair_all' src/repair/file/mod.rs  # test-only whole-plan driver
rg -n 'fn attempt_inplace_inner|async fn verify_and_retry|fn read_after_redo' src/repair/file/inplace.rs
rg -n 'fn attempt_temp|fn write_downloaded_chunk|fn promote_tmp' src/repair/file/temp.rs

# 19  check-only verification
rg -n 'fn check_one|pub fn verify_persistent|enum DigestSource|fn record_check|fn report_check_failure' src/repair/phases/check.rs

# 20-22  write-mode resolution, module map, resume state machines
rg -n 'pub fn resolve_mode|fn resolve_mode_from_target' app/repair-policy/src/lib.rs
rg -n 'pub use girpr_' src/lib.rs

# 23  fast-resume session state
rg -n 'pub fn prepare|pub fn store|fn note_target_roll|fn stat_validated_rels|fn row_survives_stat|fn fingerprint_of|fn target_identity_of|fn identity_differences|struct Session|enum SessionMode|struct SessionRecorder|COARSE_MTIME_TICK_NS' src/repair/session.rs
rg -n 'STATE_FILE|STATE_VERSION|CONFIG_REVISION|FMT_V2|struct StateDb|struct StateWrite|pub fn state_path' app/fast-resume/src
rg -n 'pub fn filter' app/repair-plan/src/plan.rs
rg -n 'fn finish_with_store|fn apply_run_flags|session::prepare|note_target_roll' src/repair/mod.rs
```

---

## 1. L0 — Process lifecycle: launch to exit

`src/main.rs` (`main`) is the shim: parse → tracing → config → runtime → `run` → `SUMMARY` → flush → exit code.
It owns the report-plane call sites directly (`summary_record` and `emit` in `src/main.rs`), not through the repair coordinator.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START(["OS launches girpr.exe"]) --> PARSE["parse_args() — src/main.rs<br/>girpr_cli::parse_or_report_error → Args::try_parse<br/>one flat struct, no subcommands"]
    PARSE --> PC{"clap result"}
    PC -->|"help or version"| H0["print help or version<br/>girpr_cli::clap_error_code → 0"]
    PC -->|any other parse error| E1A["e.print() + process::exit(1)<br/>NO log file, NO SUMMARY"]
    PC -->|Ok Args| LOG["init_tracing(...) — src/logging.rs<br/>girpr_log::LogPlan → install::subscriber_for<br/>stderr layer + optional file layer, try_init + guard"]
    LOG --> ANN["log_file_announcement → eprintln if caller named a file"]
    ANN --> CTX{"args.into_ctx(process env) — src/cli.rs<br/>girpr_value_ranges checks jobs, audio aliases and none,<br/>glob compile, ceilings, repair mode, backoff, endpoint bases"}
    CTX -->|Err| E1B["ERROR ... + flush_log() → exit 1"]
    CTX -->|Ok RunCtx| RT["worker_threads(max(2,avail)+1)<br/>tokio multi-thread runtime build"]
    RT -->|build Err| E1C["exit 1"]
    RT -->|Ok| MRUN["runtime.block_on(main::run(ctx)) — src/main.rs<br/>main::run → repair_run, the alias of girpr::run"]
    MRUN --> PIPE["girpr::run = repair::run(ctx) — src/repair/mod.rs<br/>PhaseTimer('run') + Summary::default()"]
    PIPE --> PLAN["plan_phase — read-only<br/>see diagram 5"]
    PLAN --> EXEC["execute_phase — write-capable<br/>see diagram 9"]
    PLAN -.->|Limit or print-plan| EARLY["PlanOutcome::Finished(RunExit)"]
    PIPE --> RES{"repair::run result"}
    EARLY --> RES
    EXEC --> RES
    RES -->|"Ok (summary, code)"| SUM["summary_record → emit(record, output) — main.rs<br/>THE ONLY SUMMARY call site — stdout + log, format via --output"]
    RES -->|Err RunFailure| FATAL["tracing::error + eprintln FATAL<br/>NO SUMMARY on fatal error"]
    SUM --> FLUSH["flush_log() — drop WorkerGuard, drain queue"]
    FATAL --> FLUSH
    FLUSH --> EXIT["exit_code(code) → ExitCode::from(process_status())"]
    H0 --> FIN(["OS process exit"])
    E1A --> FIN
    E1B --> FIN
    E1C --> FIN
    EXIT --> FIN

    class PARSE,LOG,CTX,RT plan
    class MRUN,PIPE,PLAN,EXEC exec
    class SUM,FLUSH,EXIT data
    class E1A,E1B,E1C,H0,FATAL,EARLY exit
```

**Where these nodes live** (values are owned elsewhere, not pinned by this atlas)
- Clap errors are remapped by `girpr_cli::clap_error_code` (`crates/cli/src/shims.rs`,
  re-exported at `crates/cli/src/lib.rs`); parse errors happen *before* `init_tracing`,
  so they create no log file. The codes are in README's Machine contracts.
- Logging is infallible, on the shared `girpr_log` subscriber stack (`crates/log/src/lib.rs`);
  `RUST_LOG` *adds* to the console filter in `crates/log/src/filter.rs` and cannot lower
  `girpr`'s own level. The levels and file precedence are in README's Logging section.
- `SUMMARY` is emitted exactly once, by `main`, for every non-fatal return; a fatal
  `Err(RunFailure)` prints `FATAL` instead. The record stream, its keys and its order are
  owned by README's Machine contracts and by `summary_record` in `app/report/src/emit.rs`.

---

## 2. L0 — Exit-code decision map

The table is `girpr_exit::define_exit_table!` in `src/config.rs`; the shared macro and
its compile-time contiguous codes live in `crates/exit/src/lib.rs` (`define_exit_table!`).
README's Machine contracts owns the authoritative exit-code table and the rationale for
each code; this map only shows which outcome reaches which code.

```mermaid
flowchart TD
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START(["any outcome"]) --> Q0{"fatal Err(RunFailure)?"}
    Q0 -->|yes| Q1{"failure.exit_code"}
    Q1 -->|Usage| C1["1 — usage<br/>bad scope selection, bad local config.ini,<br/>non-CHUNK download mode, scope/audio conflict,<br/>unopenable log is NOT one"]
    Q1 -->|Metadata| C2["2 — metadata/network<br/>HYP or Sophon failure, manifest/biz/tag mismatch,<br/>malformed manifest path or chunk range at plan time,<br/>dispatcher query failure"]
    Q1 -->|Write| C3F["3 — write, FATAL form<br/>mkdir failure, live lock held, plan-out write,<br/>purge or post write failure — NO SUMMARY"]
    C1 --> NF["stdout: FATAL only<br/>log: FATAL only"]
    C2 --> NF
    C3F --> NF

    Q0 -->|no — Ok summary,code| Q2{"which RunExit?"}
    Q2 -->|Success| C0["0 — normal completion<br/>--print-plan early return<br/>clean --check-only<br/>post-phase OK"]
    Q2 -->|CheckFailed| C4["4 — --check-only found damage<br/>presence, length or MD5 mismatch; writes nothing"]
    Q2 -->|Write| C3O["3 — per-file failures counted<br/>SUMMARY failed greater than 0<br/>post-phase SKIPPED, config.ini not bumped"]
    Q2 -->|Limit| C5["5 — a manually requested ceiling bound the run<br/>pre-flight refusal: nothing written<br/>or runtime hard stop: SUMMARY stopped=flag"]
    C0 --> YS["stdout: exactly one SUMMARY with exit=code"]
    C4 --> YS
    C3O --> YS
    C5 --> YS

    NF --> FIN(["ExitCode::from(process_status())"])
    YS --> FIN

    class C0 data
    class C1,C2,C3F,C3O,C4,C5,NF,YS exit
```

**Why the map looks like this** (the values and the full rationale are in README's
Machine contracts)
- A failed file **outranks** a limit: `failed_file_outranks_limit` (`src/repair/mod.rs`)
  returns `Write` whenever `files_failed > 0`, even with no limit active; its caller in
  the same module then skips the post phase.
- A pre-flight refusal writes nothing at all; a runtime hard stop leaves the completed
  prefix in place, and README owns the `stopped` flag values that name the bound.

---

## 3. L1 — The whole run in one picture: two halves, all stages

Authoritative order from `src/repair/mod.rs`. The plan half decides everything and
touches nothing; every write and delete lives in the execute half.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c
    classDef net fill:#f3e5f5,stroke:#6a1b9a,color:#4a148c

    A["1. resolve game_dir root — canonicalize only,<br/>NO create_dir_all yet"] --> B["2. metadata::fetch → Meta<br/>local config.ini + ignore + blacklist + audio<br/>and HYP getGameConfigs/getGameBranches/getBuild"]
    B --> B2["emit REPORT — local vs latest + API fields"]
    B2 --> C["3. manifests + local reuse map + stale lists<br/>tokio::try_join! of the manifest futures - see diagram 7"]
    C --> D["4. build work list: build_plan + purge plan<br/>+ optional scan + download estimate"]
    D --> L{"any ceiling exceeded?"}
    L -->|yes| X5["exit 5 — nothing written<br/>SUMMARY limited=1"]
    D --> PP{"--print-plan?"}
    PP -->|yes| X0["emit PLAN + --plan-out JSON<br/>exit 0 — install untouched"]
    PP -->|no| E1["5. create_dir_all + acquire single-writer lock<br/>+ explicit audio scan file"]
    E1 --> E2["stale-file sweep → relocate_stranded_av<br/>→ --purge-before cleanup, frees room for the repair"]
    E2 --> E3{"--check-only?"}
    E3 -->|yes| X4["unit executor (Purpose::Check): base files in plan order,<br/>then one persistent block<br/>exit 0 clean or 4 damaged — no writes, no lock"]
    E3 -->|no| E4{"--purge-only?"}
    E4 -->|yes| X6["no unit window: stale sweep + purge-before<br/>then post-phase, exit 0 — config.ini not bumped"]
    E4 -->|no| U["6. one bounded unit executor — persistent assets + base files<br/>(Purpose Repair/Check), at most jobs units in flight,<br/>one progress ticker, run limits installed once"]
    U --> F{"any failed file?"}
    F -->|yes| X3["exit 3 — SUMMARY failed greater than 0<br/>post-phase skipped so config.ini cannot advance"]
    F -->|no| E7["7. post-phase: audio move → purge-after<br/>→ persistent markers → config.ini bump LAST"]
    E7 --> X0B["SUMMARY → exit 0<br/>or exit 5 if a delete ceiling tripped"]

    subgraph HALF1["PLAN HALF — read-only except --plan-out"]
        A;B;C;D;L;PP
    end
    subgraph HALF2["EXECUTE HALF — every write and delete"]
        E1;E2;E3;E4;U;E7
    end

    class A,B,D plan
    class B2,C net
    class E1,E2,U,E7 exec
    class X5,X0,X4,X6,X3,X0B exit
```

The same stages, as a compact linear spine (for a quick mental model):

```
launch ─ parse ─ trace ─ ctx ─ runtime ─┐
                                       ├─ PLAN:  root → metadata → REPORT → manifest ─┐
                                       │                                             ├─ plan → scan → ceilings → PLAN
                                       ├─ EXEC:  mkdir → lock → audio → stale → relocate AV → purge-before ─┐
                                       │                                                                  ├─ check | purge-only
                                       │                                                                  ├─ one unit executor (persistent + base, one window/ticker) → failed? → 3
                                       └─ finish ─ post → config.ini → SUMMARY ─ flush ─ exit ────────────┘
```

The `config.ini` bump is gated further by dry run, an active path scope and
`--purge-only` — all three gates live in `src/repair/phases/post.rs` (`run`).

---

## 4. L1 — Data hand-off between phases

No `RepairSession` or `RepairContext` type exists. The state holders are `RunCtx`,
`Meta`, `PlanPhase`, `PlanWork`, `Summary` and the `Arc`-shared plan values.

```mermaid
flowchart LR
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100

    CTX["RunCtx<br/>src/config.rs"] --> RUN["repair::run<br/>owns Summary for both halves"]
    RUN --> SUM[("Summary<br/>atomics + two Meters<br/>+ SummaryFlags")]
    RUN --> PP["plan_phase"]
    PP --> META["Meta<br/>hyp, config, branch, latest,<br/>latest_build, local_build, ignore,<br/>blacklist, audio, dispatch"]
    PP --> NET["per_manifest, LocalChunkMap,<br/>stale list, patch deletes,<br/>persistent manifests"]
    PP --> PW["PlanWork<br/>plan, purge_plan, purge_keys,<br/>stale, scan, estimate, disk, persistent"]
    PW --> POP["PlanPhase<br/>src/repair/mod.rs — game_dir, http,<br/>meta, plan_work: immutable hand-off bag"]
    POP --> EX["execute_phase"]
    META --> EX
    SUM --> EX
    EX --> RP[("Arc&lt;RepairPlan&gt;<br/>PlannedFile rel,size,md5,<br/>url_prefix,chunks")]
    EX --> SR[("Arc&lt;ScanReport&gt;<br/>Verdict per file,<br/>plan fingerprint")]
    EX --> PS[("Arc&lt;PersistentState&gt;<br/>dispatch, plan, markers,<br/>suppression, status, base_hash_omitted")]
    EX --> PK[("PurgeKeys + PurgePlan")]
    RP --> U["jobs::run_units — one bounded window over<br/>persistent-asset + base-file units"]
    SR --> U
    PS --> U
    PK --> POST["post::run"]
    U --> SUM
    POST --> SUM
    SUM --> MAIN["main emits exactly one SUMMARY<br/>via girpr_report + girpr_report_core"]

    class CTX,META,NET,PW,POP data
    class PP,RP,SR,PS,PK plan
    class EX,U,POST,MAIN exec
```

**The one shared counter object** (`app/report/src/summary.rs`): `total` (the one
all-in outcome-tick budget behind **both** `PROGRESS total` and `SUMMARY total`:
base plan plus persistent work, plus one tick when prerequisites fail),
`plan_file_count` (the base plan only: the `plan_files=` key and the preflight
ceiling input), `files_skipped`, `files_repaired`, `files_failed`, `download: Meter`,
`deleted_extra_bytes`, `write: Meter`, `flags`, `stopped_by`, fail-fast/abort flags,
RAM reservation, `files_inplace`, `files_temp`, `kept_bytes`, check damage tally.
Every phase writes into the same `Summary`; only `main` renders it.

---

## 5. L2 — `plan_phase` in full

`src/repair/mod.rs` (`plan_phase`). Its step comments run P0, 1+2, 3, 4, 4.7 — find them in
the function itself rather than by line. Timed phases: `metadata`, `manifest`, `plan`,
`scan`, `publish` (the `PhaseTimer` labels in `app/report/src/phase.rs`).

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef net fill:#f3e5f5,stroke:#6a1b9a,color:#4a148c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    P0["P0 — canonicalize game_dir once, build PathRoot<br/>NO create_dir_all (src/repair/mod.rs)"] --> P1["P1 fetch_and_report (src/repair/mod.rs)<br/>PhaseTimer metadata"]
    P1 --> P1A["metadata::fetch — see diagram 6"]
    P1A --> P1B{"Err?"}
    P1B -->|usage or metadata error| X1["RunFailure → FATAL exit 1 or 2"]
    P1B -->|Ok| P1C["if --with-persistent: persistent::query dispatcher"]
    P1C --> P1D["emit REPORT — report_record + emit<br/>mod.rs — the first stdout record"]
    P1D --> P2["P2 fetch_plan_network (src/repair/mod.rs)<br/>PhaseTimer manifest"]
    P2 --> FAN["tokio::try_join! of the manifest futures<br/>see diagram 7"]
    FAN --> FANERR{"fatal future failed?"}
    FANERR -->|yes| X2["RunFailure::metadata → exit 2"]
    FANERR -->|no| STALE["build_stale_list: deprecated union patch-deletes<br/>minus live manifest paths"]
    STALE --> P3["P3 build_and_assert_plan (src/repair/mod.rs)<br/>PhaseTimer plan — see diagram 8"]
    P3 --> LIM{"within_limits → check_preflight hits?"}
    LIM -->|hit| X5["PlanOutcome::Finished(Limit)<br/>exit 5, NOTHING written"]
    LIM -->|none| P4["P4 publish_plan (src/repair/mod.rs)<br/>emit PLAN only if --print-plan;<br/>--plan-out JSON written atomically whenever set"]
    P4 --> PO{"ctx.print_plan?"}
    PO -->|yes| X0["PlanOutcome::Finished(Success)<br/>exit 0, install untouched"]
    PO -->|no| READY["PlanOutcome::Ready(Box&lt;PlanPhase&gt;)<br/>mod.rs → execute_phase"]

    class P0,P1,P1D,P3,P4 plan
    class P1A,P1C,P2,FAN net
    class STALE,READY data
    class X1,X2,X5,X0 exit
```

---

## 6. L2 — `metadata::fetch`: two HYP waves plus local reads

`src/repair/phases/metadata.rs`. Produces `Meta` (same module). Read-only.
The deprecated list is **not** fetched here (it belongs to the plan-phase fan-out).

```mermaid
sequenceDiagram
    autonumber
    participant PP as plan_phase
    participant MD as metadata::fetch
    participant BLK as spawn_blocking_traced (local disk)
    participant H as HypClient (HYP JSON API)

    PP->>MD: fetch(ctx, game_dir)
    MD->>H: hyp_client_for(ctx) — flag > GIRPR_*_BASE > production
    MD->>BLK: util::read_game_version(config.ini)
    Note over BLK: absent = fresh install, unreadable = RunFailure::usage (1)

    rect rgb(243,229,245)
    Note over MD,H: WAVE 1 — settle_primary(config, branch)
    MD->>H: game_config() → get_node launch_configs
    MD->>H: game_branch() → get_node game_branches
    H-->>MD: GameConfig + GameBranchPackage
    MD->>MD: validate biz_mismatch → metadata error (2)
    MD->>MD: validate default_download_mode == DOWNLOAD_MODE_CHUNK → usage (1)
    MD->>MD: clean_config_dir: audio scan/cache/res dirs → '/' form, containment checked
    end

    MD->>BLK: read_ignore_categories + read_blacklist + resolve_effective_audio
    Note over BLK: explicit --audio wins, invalid audio under active scope that hides scan file → usage (1)

    rect rgb(243,229,245)
    Note over MD,H: WAVE 2 — settle_primary(latest build, local build)
    MD->>H: chunk_build(branch, None) → getBuild latest
    MD->>H: chunk_build(branch, Some(local_version)) → getBuild local (best effort)
    H-->>MD: ChunkBuild(latest) + Option of ChunkBuild(local)
    MD->>MD: latest tag_mismatch → metadata error (2)
    MD->>MD: local tag mismatch or failure → None, warn, "full-fetch fallback"
    end

    MD-->>PP: Meta { hyp, config, branch, latest, latest_build,<br/>local_build, local_version, ignore, blacklist, audio, dispatch: None }
    PP->>PP: emit REPORT record (first stdout line)
```

---

## 7. L2 — `fetch_plan_network`: the manifest fan-out

`src/repair/mod.rs` joins the manifest futures in `fetch_plan_network` with one
`reqwest::Client` and one `ManifestBudget` (owned by `girpr-fetch`, re-exported at
`src/repair/phases/manifest.rs`), so joined fan-outs cannot double the peak decoded-manifest
memory. The budget's default pool is defined in `app/fetch/src/budget.rs`; it splits its
peak evenly between required branches (latest, persistent) and best-effort branches
(local reuse, patch build), so a patch burst cannot starve a required manifest.
Re-derive the split there instead of from a number repeated in this atlas.

```mermaid
flowchart TD
    classDef net fill:#f3e5f5,stroke:#6a1b9a,color:#4a148c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    START["fetch_plan_network — PhaseTimer manifest"] --> J["tokio::try_join! — one ManifestBudget, two reserved pools<br/>fatal future failure cancels the rest"]
    J --> A["1. manifest::fetch_latest<br/>sophon::select_manifests → fetch + zstd + MD5 + protobuf<br/>required pool: split owned by ManifestBudget (app/fetch/src/budget.rs)<br/>FuturesOrdered in ManifestFetches restores order"]
    J --> B["2. manifest::local_reuse_map<br/>local build's manifests, best effort<br/>→ sophon::build_local_chunk_map(path → FileReuse)"]
    J --> C["3. load_deprecated → HypClient::deprecated_files<br/>best effort, per-launcher channel/sub_channel"]
    J --> D["4. sophon::fetch_patch_deletes<br/>best effort, POST patch_build → best-effort pool overlap<br/>union ALL delete tags, manifest_download only"]
    J --> E["5. persistent::fetch_manifests<br/>only under --with-persistent<br/>required-pool descriptor overlap, first failure in input order<br/>parse_manifest — fatal on failure"]

    A --> ERR{"first failure in selection order?"}
    ERR -->|yes| X2["RunFailure::metadata → exit 2"]
    ERR -->|no| ST["build_stale_list — deprecated union patch-deletes<br/>minus live manifest paths"]
    B --> LM["LocalChunkMap in Arc — SUMMARY local_manifest key<br/>only when local_version exists (src/repair/mod.rs),<br/>value ok or unavailable from local_build presence"]
    C --> ST
    D --> ST
    E --> PS["Option&lt;PersistentState&gt; plan input"]
    ST --> OUT["plan inputs: per_manifest, local_map,<br/>stale, persistent"]
    LM --> OUT
    PS --> OUT

    class A,B,C,D,E net
    class ST,LM,PS,OUT data
    class X2 exit
```

**Manifest decode gate** (`app/fetch/src/sophon/stream.rs`): resolve `url_prefix`,
validate blob id (reject `:`, `/`, `\`, `..`, `?`, `#`), GET with the attempt budget in
`try_stream_chunk` and jittered backoff, check the decoded-size cap enforced by
`HashingWriter` and MD5 (case-insensitive), then `prost::Message::decode`. The upstream
field is misspelled `chuncks` (tag 1) — byte-critical, never "fix" it
(`crates/proto/src/lib.rs`). Neither the attempt budget nor the size cap is restated
here; read them from their owning symbols.

---

## 8. L2 — `build_and_assert_plan`: plan, scope, scan, ceilings

`src/repair/mod.rs`. Nothing is written here.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    IN["PlanInputs: per_manifest, meta, blacklist, scope,<br/>purge flags, limits, scan, persistent"] --> PS["persistent::build + base_md5_entries + read_base_hash_source<br/>scope_decision → Proceed or Suppressed<br/>collect persistent expected_rels"]
    PS --> PW["plan_work_and_purge (src/repair/mod.rs)<br/>PhaseTimer plan"]
    PW --> BP["girpr_repair_plan::build_plan<br/>drop folders, clean_rel, blacklist, scope filter,<br/>dedup first-manifest-wins, sort chunks by offset,<br/>validate_chunk_ranges (exit 2), drop empty chunks,<br/>warn on gaps/overlaps, sort by rel, fingerprint"]
    BP --> SCOPE1["check_scope_selection for unpurged runs<br/>unless persistent_selected (src/repair/mod.rs)<br/>an --include matching nothing → usage exit 1"]
    SCOPE1 --> WALK["one spawn_blocking:<br/>PurgeKeys::new(plan, keep_set, blacklist)<br/>keys.extend_expected(persistent expected)<br/>purge::plan_purge — see diagram 10"]
    WALK --> SCOPE2["post-walk check_scope_selection for purge-enabled runs"]
    SCOPE2 --> DISK["if --print-plan or --plan-out:<br/>spawn DiskPlan::new (one symlink_metadata per file)<br/>est_extra_bytes = peak × jobs"]
    DISK --> SCAN{"--scan?"}
    SCAN -->|yes| SC["scan::scan_plan — one read per planned file<br/>girpr_async_join::join_iter (src/repair/scan.rs), whole-file MD5 + dest_ok<br/>+ source_ok, damaged_chunks, plan fingerprint<br/>see diagram 15 step 1"]
    SCAN -->|no| EST["estimate_download: conservative all-chunks upper bound"]
    SC --> EST["DownloadEstimate { by_file, bytes }<br/>+ PlanSummaryValues"]
    EST --> LIM["within_limits → Limits::check_preflight<br/>see diagram 11"]
    LIM --> HIT{"LimitHit?"}
    HIT -->|Exceeded or IncompletePurge| X5["exit 5 — nothing written"]
    HIT -->|none| AWAIT["await disk_handle, return PlanWork"]

    class IN,BP,PS,WALK plan
    class DISK,SC,EST,AWAIT data
    class SCOPE1,SCOPE2,X5 exit
```

`--scan` is the only way to make the estimate exact: it resolves the write path
(temp / discard / in-place) and the salvage direction, so chunks that direction
overwrites are not counted as downloads. Without it the figure is an upper bound.

---

## 9. L2 — `execute_phase` in full

`src/repair/mod.rs`. Exact internal numbering 5 → 7. Everything below may write.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START["execute_phase(ctx, PlanPhase, Summary)"] --> PREP["5. prepare_install (src/repair/mod.rs)<br/>create_dir_all unless readonly, re-canonicalize, rebuild PathRoot<br/>failure → RunFailure::write, FATAL exit 3, NO SUMMARY"]
    PREP --> LOCK["acquire_lock (src/repair/mod.rs)<br/>girpr_lock::takes_lock = !readonly and !check_only and !print_plan<br/>OS advisory lock on {game_dir}/girpr.lock<br/>held by another run → FATAL exit 3"]
    LOCK --> AUDIO["5.1 write_explicit_audio — explicit --audio only, non-readonly"]
    AUDIO --> STALE["5.15 run_stale_sweep → post::delete_stale<br/>best effort, skipped by --check-only; over --max-delete-bytes on its own total it deletes nothing and the run refuses exit 5 before any repair"]
    STALE --> REL["5.2a persistent_exec::relocate_stranded_av<br/>stranded .pck/.usm/.cuepoint back to StreamingAssets<br/>BEFORE purge-before"]
    REL --> PURGE["5.2 run_purge_before → purge::apply_purge<br/>PhaseTimer purge-before, skipped by --check-only"]
    PURGE --> CHK{"--check-only?"}
    CHK -->|yes| CHKOUT["5.5 run_check_only → one unit executor (Purpose::Check)<br/>base GameFile checks in plan order, then one PersistentBlock<br/>0 clean / 4 damaged — writes nothing, no lock"]
    CHK -->|no| PO{"--purge-only?"}
    PO -->|yes| POOUT["5.6 run_purge_only → post::run then finish<br/>no unit window, no config.ini bump"]
    PO -->|no| LIM1["6. install_run_limits once, before the window"]
    LIM1 --> UNITS["run_units — ONE bounded jobs window over persistent-asset<br/>and base-file units, one ProgressGuard ticker owned by the executor<br/>persistent_repaired/failed folded from persistent outcomes only"]
    UNITS --> FLAGS["apply_run_flags — record SUMMARY stopped=flag<br/>failed_file_outranks_limit: failed greater than 0 → exit 3"]
    FLAGS --> FAILED{"failed file?"}
    FAILED -->|yes| X3["skip post-phase so config.ini cannot advance"]
    FAILED -->|no| POST["7. run_post → post::run → finish<br/>PostOutcome Ok → 0, DeleteCeiling → 5"]
    POST --> END["_lock dropped here; execute_phase returns (Summary, RunExit)"]

    class PREP,LOCK,AUDIO,STALE,REL,PURGE,LIM1,UNITS,POST exec
    class CHKOUT,POOUT plan
    class X3,CHKOUT exit
    class FLAGS,END data
```

The executor owns the **one** `ProgressGuard` for the window and drops it before the
final snapshot. `persistent_repaired` and `persistent_failed` are folded from the
persistent unit outcomes, not read from a mid-run snapshot of the global counters.

---

## 10. L2 — Files-cleanup: `plan_purge` → `apply_purge`

`src/repair/purge.rs`, values from `app/repair-plan/src/purge_values.rs`. One cleanup
function called twice (before and after repair), planned fully before the first delete.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START["plan_purge(game_dir, PurgeKeys, PathScope)<br/>src/repair/purge.rs"] --> WALK["walk_and_classify — WalkDir follow_links(false)<br/>parallel stat of candidates on rayon workers<br/>collect files, all_dirs, kept_dirs, hidden, errors"]
    WALK --> RULES{"classify_purge_path_visible — ordered rules"}
    RULES -->|"0. out of path scope"| KEEP["KEEP — out-of-scope paths do not exist"]
    RULES -->|"1. in live manifest expected set"| KEEP
    RULES -->|"2. server keep: config.ini, girpr.lock, pkg_version, fast-resume record + sidecar"| KEEP
    RULES -->|"3. launcher blacklist"| KEEP
    RULES -->|"4. audio_lang_&lt;n&gt; or Audio_&lt;lang&gt;_pkg_version (closed locale set)"| KEEP
    RULES -->|"5. verification-state markers<br/>*_versions_persist, *_revision + res_revision_eternal, ChannelName,<br/>ScriptVersion, PatchDone, base_res_version_hash, cache_versions*,<br/>ctable.dat, ctable_streaming.dat"| KEEP
    RULES -->|"everything else"| DEL["PURGE candidate<br/>temps, ScreenShot, logs, exe, versions_remote,<br/>VideoAssets/*.tmp, unused audio"]
    KEEP --> FIN["finish_plan: sort by path, dirs = walked minus kept ancestors,<br/>deepest-first, sum total_bytes"]
    DEL --> FIN
    FIN --> PP[("PurgePlan { files, dirs, total_bytes, hidden, errors }")]
    PP --> CEIL{"--max-delete-bytes active?"}
    CEIL -->|incomplete plan: errors greater than 0| REFUSE["exit 5 — refuse to delete against a lower bound"]
    CEIL -->|"greater than N"| REFUSE
    CEIL -->|ok| APPLY["apply_purge(plan, dry_run)<br/>dry run: log 'would purge extra ...', return 0<br/>real: remove_file on rayon workers,<br/>then remove_emptied_dirs deepest-first"]
    APPLY --> BYTES["summary.add_deleted_bytes — shared with stale sweep"]

    class WALK,RULES,FIN plan
    class PP,BYTES data
    class APPLY exec
    class REFUSE exec
```

The `purge-after` pass re-plans so repair-created `*_tmp` files are counted, and in a dry
run it lists only candidates the before pass did not name.

---

## 11. L2 — Resource ceilings: refusal vs hard stop

`src/repair/scope/{mod,limits}.rs` plus `src/repair/scope/report.rs`;
`src/repair/scope/ledger.rs` is now a re-export of `girpr_report::{Meter, StoppedBy}`.
Two separate tiers:
**path scope** (`app/repair-plan/src/path_scope.rs`) answers *which paths exist*;
**resource ceilings** answer *how much work*.

```mermaid
stateDiagram-v2
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c
    [*] --> Parsed: --max-* flags parsed into Limits
    Parsed --> Filtered: build_plan applies --include / --exclude first
    Filtered --> Preflight: Limits.check_preflight(Preflight)
    Preflight --> Refused: Exceeded or IncompletePurge
    note right of Refused
        exit 5, SUMMARY limited=1
        nothing written: no dir created,
        no _tmp opened, no file deleted
    end note
    Refused --> [*]

    Preflight --> Armed: no hit -> install_run_limits
    Armed --> Live: reserve_* charges meter BEFORE the write
    Live --> Settled: settle_* validates; live and settled figures
    Live --> Stopped: live or settled crosses a ceiling
    Stopped --> Reported: apply_run_flags -> flags.stopped = flag
    note right of Reported
        exit 5, SUMMARY stopped=--max-write-bytes etc.
        work already done stays in place;
        next run re-verifies and continues
    end note
    Reported --> [*]
    Settled --> Done: post-phase delete ceiling re-checked by check_delete
    Done --> [*]
```

**The meters** live in `app/report/src/ledger.rs`. README's Machine contracts owns
which ceiling bounds the live and the settled figures, what each reported pair means
(`download_bytes` / `download_bytes_spent`, `write_bytes` / `write_bytes_spent`) and
why the difference is waste; the diagram shows where the two tiers act.

---

## 12. L2 — The `--with-persistent` tier

`src/repair/persistent.rs` (plan half: query, verify, plan, guard) and
`src/repair/persistent_exec.rs` (execute half: prerequisites and full-file bytes).
Without the flag, no dispatcher or persistent request is made and all outputs stay byte-identical.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef net fill:#f3e5f5,stroke:#6a1b9a,color:#4a148c
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    FLAG{"--with-persistent?"}
    FLAG -->|no| INERT["no dispatcher request, no markers,<br/>PLAN and SUMMARY byte-identical"]
    FLAG -->|yes| Q["persistent::query — dispatcher query with latest,<br/>unwrap key and seed from release metadata,<br/>select host pinned per biz — failure → exit 2"]
    Q --> FM["fetch_all_manifests + parse_manifest<br/>NDJSON res/data/silence, size + MD5 gate<br/>failure → exit 2"]
    FM --> BUILD["persistent::build → girpr_persistent_plan::build_plan<br/>placement rule, force-persistent rule, dedup, sort,<br/>render_markers, scope_decision"]
    BUILD --> SCOPE{"scope decision"}
    SCOPE -->|marker or mirror out of scope| U1["usage error exit 1"]
    SCOPE -->|hotfix out of scope| SUP["suppress whole marker block<br/>SUMMARY persistent=suppressed"]
    SCOPE -->|proceed| STATE[("PersistentState<br/>dispatch, plan, markers,<br/>suppression, status")]
    STATE --> KEYS["extend PurgeKeys with persistent expected_rels"]
    STATE --> EXEC

    EXEC["execute: relocate stranded AV before purge-before"] --> PREREQ["prerequisites: create Persistent and StreamingAssets,<br/>remove stale ctable.dat and DXSETUP,<br/>copy ctable.dat → ctable_streaming.dat if different"]
    PREREQ --> U["one unit executor — persistent assets and base files<br/>in one bounded jobs window, one ticker"]
    U --> DL["unit dispatched by the executor → persistent_exec::download_one per asset:<br/>hotfix_is_intact → skip; else reserve → download (primary URL,<br/>alternate on 404 or spent transport budget, stream to NamedTempFile) → size + XXH64/MD5 gate<br/>→ atomic publish → mandatory re-read"]
    DL --> FAIL{"asset failed?"}
    FAIL -->|yes| X3["files_failed → exit 3, skip post,<br/>publish NO marker block"]
    FAIL -->|no| POST["post::publish_persistent: mirrors FIRST,<br/>markers LAST, atomic writes"]

    class Q,FM,BUILD plan
    class EXEC,PREREQ,U,DL,POST exec
    class STATE,KEYS data
    class U1,X3 exit
```

**Post order under the flag**: audio move → cleanup-after → mirrors → full marker
block → `config.ini` bump last. A failed persistent file, a delete ceiling, or a
suppressed run withholds the whole marker block and therefore the version claim.
`--check-only` under the flag also verifies every persistent file, every mirror body
and every marker value; any mismatch is damage (exit 4).

---

## 13. L2 — Post-phase and the final `config.ini` bump

`src/repair/phases/post.rs`. Load-bearing order: audio move → purge-after →
publish persistent → bump `config.ini` **last**.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    START["post::run — PhaseTimer post<br/>skipped by --check-only and --print-plan"] --> AUDIO["1. move_audio_cache: cache/**/* → res/RELATIVE_PATH<br/>rename, then NamedTempFile copy fallback,<br/>remove source only after success — best effort"]
    AUDIO --> PURGE{"--purge-after or --purge-only?"}
    PURGE -->|no| PUB
    PURGE -->|yes| PLAN["2. purge_after_pass: re-plan with PurgeKeys<br/>walk sees repair-created *_tmp files"]
    PLAN --> DELCEIL{"Limits::check_delete?"}
    DELCEIL -->|tripped| X5["PostOutcome::DeleteCeiling<br/>exit 5, SUMMARY stopped=--max-delete-bytes<br/>that pass deleted nothing"]
    DELCEIL -->|ok| DRY{"dry run?"}
    DRY -->|yes| LIST["dedup against before_purge, log only"]
    DRY -->|no| APPLY["purge::apply_purge → deleted_extra_bytes"]
    LIST --> PUB
    APPLY --> PUB
    PUB["3. publish_persistent — only under flag,<br/>not purge-only, not suppressed<br/>refresh_markers_after_repair re-reads base hash,<br/>scope re-check of the refreshed block,<br/>then mirrors first and markers last"]
    PUB --> PUBERR{"publish error?"}
    PUBERR -->|yes| X3["RunFailure::write → FATAL exit 3<br/>or refreshed-block scope refusal → usage exit 1<br/>version bump never reached"]
    PUBERR -->|no| DRY2{"--dry-run?"}
    DRY2 -->|yes| NOBUMP1["log 'not bumping config.ini'<br/>PostOutcome::DeletedNothing"]
    DRY2 -->|no| SCOPE{"path scope active?"}
    SCOPE -->|yes| NOBUMP2["warn — partial install, config_bumped=0"]
    SCOPE -->|no| PO{"--purge-only?"}
    PO -->|yes| NOBUMP3["warn — no bytes repaired, config_bumped=0"]
    PO -->|no| BUMP["4. util::write_config_ini(game_dir, latest, biz,<br/>channel_tuple) — section-preserving surgical update<br/>THE LAST WRITE of the run"]
    BUMP --> OK["PostOutcome::Ok → exit 0"]
    X5 --> FIN(["finish(outcome) → RunExit"])
    NOBUMP1 --> FIN
    NOBUMP2 --> FIN
    NOBUMP3 --> FIN
    X3 --> FIN
    OK --> FIN

    class AUDIO,PLAN,APPLY,PUB,BUMP exec
    class LIST data
    class X5,X3 exit
```

The `config.ini` update forces `game_version`, `game_biz`, `channel`, `sub_channel`, `cps`;
preserves `sdk_version`; drops comments; sorts keys; creates `[General]` if missing.

---

## 14. L2 — Stdout record stream and the log channel

`app/report/src/{record,emit,summary}.rs`. Stdout is a record stream with a fixed order;
tracing diagnostics go to stderr and the log file, never to stdout.

```mermaid
sequenceDiagram
    autonumber
    participant MAIN as main::run
    participant PP as plan_phase
    participant EX as execute_phase
    participant UNIT as jobs::run_units (repair / check purposes)
    participant EM as report::emit
    participant OUT as stdout
    participant LOG as log file + stderr

    PP->>EM: report_record(local_version, latest_version, biz, exe,<br/>download_mode, branch, package_id, build_id, audio_langs, diff_tags)
    EM->>LOG: tracing::info!(rendered line) FIRST
    EM->>OUT: REPORT ...
    opt --print-plan or --plan-out
        PP->>EM: plan_record(files, est_download_bytes, est_write_bytes,<br/>est_extra_bytes, [scan_bytes], purge_files, purge_bytes,<br/>max_chunk_bytes, scoped, [persistent_*])
        EM->>LOG: tracing::info!(line)
        EM->>OUT: PLAN ...
    end
    EX->>UNIT: one unit window starts ProgressGuard (single periodic ticker; period owned there)
    loop while units complete
        UNIT->>EM: progress_record(done, total, skipped, repaired, failed, download_bytes)
        EM->>OUT: PROGRESS ...
    end
    UNIT->>UNIT: Drop ProgressGuard — abort ticker
    EX-->>MAIN: Ok((Summary, RunExit)) or Err(RunFailure)
    alt non-fatal
        MAIN->>EM: summary_record(summary, code)
        EM->>LOG: tracing::info!(line)
        EM->>OUT: SUMMARY total=... skipped=... repaired=... failed=...<br/>download_bytes=... deleted_extra_bytes=... exit=... [conditional keys]
    else fatal
        MAIN->>LOG: tracing::error!(fatal) + eprintln!("FATAL ...")
        Note over OUT: no SUMMARY line at all
    end
    MAIN->>LOG: flush_log() — drop WorkerGuard, drain queue
```

The conditional tail appears only when its flag is active. README's Machine contracts
owns the keys and what each one means; `conditional_extras` (`app/report/src/summary.rs`)
owns the fixed order.

---

## 15. L3 — Per-file repair: complete decision flow

`src/repair/jobs.rs` (`run_units`) dispatches base-file units to
`src/repair/file/mod.rs` (`repair_one_file`) with a shared `FileCtx`; the one bounded
`girpr_async_join::join_iter` window (at most `jobs` units in flight) also carries the
persistent-asset units. Chunks are sequential in the temp and
ordered-in-place tiers; the disjoint staged tier fetches up to `CHUNK_FETCH_WINDOW` chunks
ahead by default (the constant owns the value; `README.md` owns the flag default),
overridable with `--chunk-window`, through a pool of reusable independently-cursored
handles (`src/repair/file/inplace.rs`). Each whole task runs with `Handle::block_on` on
Tokio's blocking pool.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    START["repair_one_file(idx)"] --> STOP{"stopped_by set?"}
    STOP -->|yes| RSTOP["Repaired::Stopped"]
    STOP -->|no| VALID["validate_chunk_ranges — defensive second gate"]
    VALID --> PATH["root.join_validated or contained_join<br/>create_dir_all(parent), build {path}_tmp as OsString"]
    PATH --> MODE["resolve_mode(requested, path) → Mode Inplace or Temp<br/>see diagram 20"]
    MODE --> TRIES{"retry_state — MAX_ATTEMPTS (src/repair/file/mod.rs)<br/>or 1 under --fail-fast"}
    TRIES --> ATTEMPT{"state.inplace?"}
    ATTEMPT -->|yes| INP["inplace::attempt_inplace<br/>see diagram 16"]
    ATTEMPT -->|no| TMP["temp::attempt_temp<br/>see diagram 17"]
    INP --> OUT{"Inplace outcome"}
    OUT -->|Skipped| RSKIP["count as verified, no download"]
    OUT -->|DryRun| RDRY["Repaired::DryRun"]
    OUT -->|Repaired ChunkStats| ROK["fold counters into Summary"]
    OUT -->|Unavailable reason| FLIP["permanently flip to Mode::Temp<br/>continue WITHOUT spending an attempt"]
    OUT -->|FinalDigestMismatch| FATALTRY["Fatal — no backoff,<br/>deterministic plan inconsistency"]
    OUT -->|other error| RETRY["retry with jittered backoff"]
    TMP --> TOUT{"Temp outcome"}
    TOUT -->|Skipped or DryRun| RSKIP
    TOUT -->|Repaired ChunkStats| ROK
    TOUT -->|digest or other error| RETRY
    FLIP --> ATTEMPT
    RETRY --> TRIES
    RSTOP --> FOLD["file_task folds Repaired into Summary<br/>JoinError or panic also increments files_failed"]
    RSKIP --> FOLD
    RDRY --> FOLD
    ROK --> FOLD
    FATALTRY --> FOLD
    FOLD --> NEXT["next file — join_iter window (src/repair/file/mod.rs)"]

    class VALID,PATH,MODE plan
    class INP,TMP,RETRY,FLIP exec
    class RSKIP,ROK,RDRY,RSTOP,FOLD,NEXT data
    class FATALTRY exit
```

**The invariant**: every byte written lands in a region that was **already wrong at the
moment of the write**, and the whole-file MD5 decides whether the file is good. A
downloaded chunk cannot be hash-gated before it lands, so the gate is structural, not hopeful.

---

## 16. L3 — In-place path internals and the two tiers

`src/repair/file/inplace.rs`. No `_tmp` is created; peak extra disk is the file's
**growth**. Two tiers produce the same file with different reuse/direction.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START["attempt_inplace_inner"] --> SRC["reuse::sources_for → Source offsets in the SAME file<br/>scan_ranges → dest_ranges, source_ranges, source_owner"]
    SRC --> OPEN["mode::open_inplace — open_rw(read+write, no truncate),<br/>clear_readonly on failure; still failing → Unavailable"]
    OPEN --> SCAN["open_and_scan — ONE read via util::scan_reader<br/>unless a length/mtime-guarded --scan verdict is reused (src/repair/file/inplace.rs)<br/>whole-file MD5 + dest_ok + source_ok"]
    SCAN --> SKIP{"md5 == planned md5?"}
    SKIP -->|yes| DONE["Inplace::Skipped — count as verified"]
    SKIP -->|no| DISCARD{"--repair-mode discard?"}
    DISCARD -->|yes| DIS["discard_target: delete and recreate the target,<br/>use Scan::absent — AFTER the skip check"]
    DISCARD -->|no| BAD["plan_bad_chunks: chunks where !dest_ok[i]"]
    DIS --> BAD
    BAD --> TRIM["trim_dead_tail — eager set_len only when no plan source<br/>reaches past target size; else deferred to the end"]
    TRIM --> TIER{"choose_tier: moving payload vs --max-ram-bytes"}
    TIER -->|"fits (or size 0: corruption repair)"| STAGED["Tier::Staged<br/>stage_sources re-hashes each captured slice (TOCTOU guard)<br/>RAM payload, extra disk 0, write ASCENDING"]
    TIER -->|"does not fit, or budget 0"| ORDERED["Tier::Ordered<br/>salvage_order_refs: source survives iff inside file, directional<br/>test passes (ascending r >= o, descending r <= o) and no earlier<br/>write in the order meets it; ties go ascending; extra disk 0, RAM 0"]
    STAGED --> PATCH["patch_chunks<br/>staged → write_at<br/>disjoint downloads → window_download_chunks (--chunk-window, default owned by README.md,<br/>pooled handles)<br/>otherwise write_downloaded_chunk<br/>copy_within for ordered salvage<br/>zero_fill gaps, then set_len(file.size)"]
    ORDERED --> PATCH
    PATCH --> VERIFY["verify_and_retry → girpr_chunk_verify::verify_in_place<br/>fresh full read"]
    VERIFY --> VM{"md5 matches?"}
    VM -->|yes| REPAIRED["repaired_inplace — log chunks_total, kept, reused,<br/>downloaded, download_bytes, final_md5"]
    VM -->|no| REDO["inline in verify_and_retry (src/repair/file/inplace.rs):<br/>re-read to name culprit, redo ONLY those chunks,<br/>then read_after_redo (src/repair/file/inplace.rs)"]
    REDO --> RM{"still mismatched?"}
    RM -->|yes| FAIL["FinalDigestMismatch — counted as failed, continue run"]
    RM -->|no| REPAIRED

    class OPEN,SCAN,TRIM plan
    class DIS,BAD,STAGED,ORDERED,PATCH,VERIFY,REDO exec
    class DONE,REPAIRED data
    class FAIL exit
```

**Resume**: in-place resumes by **verification**. There is no artefact — the scan finds
the chunks already correct where they belong, so the next run rewrites only the rest and
cannot inherit a corrupt prefix. No rollback is needed.

---

## 17. L3 — Temp path internals and resume-by-length

`src/repair/file/temp.rs` (`attempt_temp`). The target is **never modified** until the
final atomic rename. Peak extra disk is the whole file.

```mermaid
flowchart TD
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    START["attempt_temp"] --> SKIP{"reusable_verdict from plan scan (length, mtime,<br/>age guard) or fresh md5_file_digest matches?"}
    SKIP -->|yes| DONE["Skipped"]
    SKIP -->|no| OPEN["open {path}_tmp with create(true), truncate(FALSE)<br/>have = current length; clamp to file.size if longer"]
    OPEN --> LOOP{"for each chunk in offset order"}
    LOOP --> CASE{"tmp_len >= chunk end?"}
    CASE -->|yes| RESUMED["ChunkOutcome::Resumed — keep the completed prefix"]
    CASE -->|no| REUSE{"local same-file reuse slice intact?<br/>capture_slice → md5_digest matches uncompressed_md5"}
    REUSE -->|yes| REUSED["ChunkOutcome::Reused — copy_reuse_pieces<br/>charging reserve_write per piece"]
    REUSE -->|no| DOWN["ChunkOutcome::Download — write_downloaded_chunk<br/>→ sophon::stream_chunk_to, see diagram 18"]
    DOWN --> FAIL{"chunk failed its digest?"}
    FAIL -->|yes| ROLL["rollback_failed_chunk: set_len(chunk.offset)<br/>reset tmp_len — keep the resume point honest"]
    FAIL -->|no| NEXTCH["advance tmp_len by written bytes"]
    RESUMED --> LOOP
    REUSED --> LOOP
    NEXTCH --> LOOP
    ROLL --> ABORT["abandon this attempt, retry whole file"]
    LOOP -->|all chunks done| FILL["zero_fill the layout gaps (hole + uncovered tail),<br/>then set_len(file.size)"]
    FILL --> PROMOTE["promote_tmp: stat len == file.size,<br/>md5_file_digest must match;<br/>length or digest mismatch deletes _tmp"]
    PROMOTE --> RENAME["std::fs::rename(tmp → final) — ATOMIC overwrite"]
    RENAME --> OK["Repaired — whole-file MD5 gate passed"]

    class OPEN plan
    class DOWN,ROLL,ABORT,PROMOTE,RENAME exec
    class RESUMED,REUSED,NEXTCH,OK data
    class FAIL exit
```

**Resume**: temp resumes by **length**. A chunk that fails its digest is rolled back to
its offset, so every retained byte was digest-checked when written and the resume point
is honest. A target that cannot be opened in place is written this way, loudly
(`Inplace::Unavailable` → permanent `Mode::Temp`, no attempt spent).

---

## 18. L3 — Streamed chunk fetch, decode and digest gate

`app/fetch/src/sophon/stream.rs` (`stream_chunk_to`). Only the network receive is
async; zstd decode and sink writes are synchronous, so the caller polls from a blocking
context. The chunk is never resident as a whole. The size/MD5 gate lives in the writer
(`write_downloaded_chunk`, `src/repair/file/temp.rs`), not in the stream.

```mermaid
sequenceDiagram
    autonumber
    participant W as writer (inplace or temp)
    participant SF as stream_chunk_to
    participant T as try_stream_chunk (attempt budget at the symbol)
    participant H as HashingWriter
    participant Z as zstd Decoder (streaming)
    participant N as CDN URL prefix / chunk id

    W->>SF: ChunkFetch { client, url_prefix, id, expected size, consumed, max_compressed, backoff, sink }
    SF->>SF: validate id, url_base(prefix) + join_blob(id), reserve compressed_size
    loop retry on 408 / 429 / 5xx only, 404 is final
        T->>N: GET {chunk_prefix}/{id}
        N-->>T: response body (zstd-compressed chunk)
        T->>H: wrap sink
        loop each received piece
            H->>H: enforce decoded-size ceiling BEFORE forwarding
            H->>Z: write compressed piece
            Z-->>H: decoded pieces
            H->>W: sink.write(decoded piece) — writes at chunk offset immediately
            W->>W: reserve_write per piece
            H->>H: hash only accepted bytes
        end
        T->>Z: dec.finish() — require a complete zstd frame
        T->>T: consumed += compressed bytes across ALL attempts
        alt decode or ceiling failure
            T-->>SF: Retry::Fatal (StreamError::Content)
        else frame complete
            T-->>SF: Retry::Done(digest)
        end
    end
    SF-->>W: ChunkDigest — size and MD5 gate in write_downloaded_chunk (src/repair/file/temp.rs)
    W->>W: settle_reservation(real consumed), then note_write — both in the writer (src/repair/file/temp.rs)
    Note over W: digest known only after the LAST byte landed,<br/>the whole-file MD5 is the real gate
```

**Retry policy** (`app/fetch/src/retry.rs` owns the schedule; `try_stream_chunk` owns the
attempt budget): jittered exponential backoff. Neither the delay nor the attempt count is
restated here — read them from those symbols. Only `408`/`429`/`5xx` are retried; a 404 on a
chunk is asked once because blob ids come from `getBuild` and are published atomically.

---

## 19. L3 — `--check-only` verification detail

`src/repair/jobs.rs` (`run_units` in `Purpose::Check`, dispatching `check::check_one`
and one `check::verify_persistent` block). Check-only is another purpose of the same
unit executor, not an early-return pass with its own ticker; it runs in the execute
half before any download or write.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef exit fill:#ffebee,stroke:#c62828,color:#b71c1c

    START["run_check_only (src/repair/mod.rs)"] --> TIMER["run_units (Purpose::Check) — PhaseTimer check,<br/>one ProgressGuard ticker owned by the executor"]
    TIMER --> LOOP["base GameFile units, at most jobs in flight,<br/>join_iter over spawn_blocking — resolve root.join_validated"]
    LOOP --> SRC{"--scan verdict available, fingerprint<br/>matches, and fresh stat still<br/>describes the scanned file?"}
    SRC -->|yes| USEV["DigestSource::Scanned — reuse only while stat matches<br/>scan length + exact mtime, aged past coarse tick"]
    SRC -->|no| USER["DigestSource::Read — no verdict, or guard rejects it:<br/>hash current bytes after presence + length"]
    USEV --> GATE{"check_one: presence → length → MD5"}
    USER --> GATE
    BAD["CheckFailure: PathEscaped, Unreadable,<br/>Absent, Size, Md5 or Read"]
    GATE -->|"absent or unreadable"| BAD
    GATE -->|"size differs"| BAD
    GATE -->|"MD5 differs"| BAD
    GATE -->|all match| GOOD["CheckOutcome::clean"]
    BAD --> FOLD["record_check: files_failed += 1"]
    GOOD --> FOLD2["record_check: files_skipped += 1"]
    FOLD --> WARN["one single warn site emits every failure shape"]
    FOLD2 --> TALLY["publish_check_damaged_chunks — measured zero differs from never ran"]
    WARN --> TALLY
    TALLY --> INFO["info line: check-only: total=… bad=… damaged_chunks=…<br/>emitted after the base-file fold"]
    INFO --> PERS{"--with-persistent?"}
    PERS -->|yes| PV["one PersistentBlock unit, synchronous after the base window:<br/>verify_persistent checks each asset via hotfix_is_intact,<br/>each mirror via verify_manifest_bytes,<br/>each marker byte-for-byte against refresh_markers_after_repair"]
    PERS -->|no| Q
    PV --> Q{"any bad item?"}
    LOOP -.->|"JoinOutcome::Failed / Lost"| PANIC["check task panicked or never reported<br/>→ RunFailure::write, exit 3 — never a damage verdict"]
    Q -->|no| X0["RunExit::Success — exit 0, no writes, no lock"]
    Q -->|yes| X4["RunExit::CheckFailed — exit 4, no writes, no lock"]

    class TIMER,LOOP,SRC,USEV,USER,GATE plan
    class FOLD,FOLD2,WARN,PERS,PV,TALLY,INFO data
    class X0,X4,PANIC exit
```

In check mode the persistent block is **one synchronous unit after** the bounded
base-file window: the `check-only: total=… bad=… damaged_chunks=…` info line is emitted
before the block's warnings — that is the real output order. No lock is taken and no
byte is written on this path; a broken verifier (a task that panics or is lost) is a
run failure (exit `3`), never a damage verdict.

**Note**: with `--scan`, a verdict is reused only while a fresh stat proves the file
unchanged since the plan scan — the scan's length and exact mtime, with the mtime
predating the scan start by more than the 2 s coarse tick (the repair writers' guard).
A same-length change after the scan and a since-fixed file are therefore hashed fresh
and judged on current bytes. The residual is the writers': a store that does not
advance the mtime, a tick coarser than 2 s, a backdating writer, or a backwards clock
jump can still hide a same-length change. Omit `--scan` to hash every file with no
such residual.

---

## 20. L4 — Write-mode resolution

`app/repair-policy/src/lib.rs` (`resolve_mode`, pure) and
`resolve_mode_from_target` (injected into the disk estimate). The writer, disk estimate
and download estimate share this policy so they cannot disagree; the unopenable-target
flip is a writer decision (`src/repair/file/mod.rs`), not a policy rule.

```mermaid
flowchart TD
    classDef plan fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef exec fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef data fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20

    START["--repair-mode = auto | inplace | temp | discard<br/>default auto"] --> Q{"requested == Temp?"}
    Q -->|yes| T["Mode::Temp — assemble in {path}_tmp,<br/>atomic rename, target never modified"]
    Q -->|no| META{"symlink_metadata(path)"}
    META -->|Ok and is_file| I["Mode::Inplace — write only wrong bytes,<br/>no _tmp, peak extra disk = file growth"]
    META -->|"Err (missing)"| I
    META -->|Ok but dir or symlink| T
    I --> UNAVAIL["writer tries open_inplace — may flip<br/>Inplace::Unavailable → Mode::Temp (src/repair/file/mod.rs)"]
    UNAVAIL -->|open failed| T2["permanent Mode::Temp, loudly, no attempt spent"]
    T2 --> T
    UNAVAIL -->|open ok| D{"requested == Discard?"}
    D -->|yes| DISC["discard_if_requested deletes and recreates the target first<br/>src/repair/file/inplace.rs:<br/>0 extra disk when already full size, full download"]
    D -->|no| I2["normal in-place: corruption repair writes 0 bytes moved;<br/>version upgrade uses Staged or Ordered tier"]

    class START,Q,META,D plan
    class T,DISC,I2,T2 exec
    class I,UNAVAIL data
```

`src/repair/file/mode.rs` holds only the **open helpers** (`open_inplace`, `open_rw`,
`clear_readonly`); the *policy* lives in `app/repair-policy`. The flag's default and the
conditional `SUMMARY` group it enables are owned by README's flag table and Machine
contracts; this diagram shows the resolution steps, not their values.

---

## 21. L4 — Module / crate dependency map

The binary depends on acyclic leaves; no report key or exit code is shared between
programs. `Cargo.toml` owns the full membership (`members`) and names `girpr` as the sole
`default-members` entry; re-derive the current set there rather than from a count. Product
and test leaves live under `app/` and `crates/`; the development tools live under
`tools/sync/*` (`girsync`, `girsync-cache`, `girsync-cache-json`, `girsync-cache-names`,
`girsync-leaves`, `girsync-test-support`) and `tools/capture/*` (`gircap`, `gircap-hash`,
`gircap-http`, `gircap-test-support`). The map shows production edges only.

```mermaid
flowchart TB
    classDef bin fill:#fff3e0,stroke:#ef6c00,color:#e65100
    classDef facade fill:#e3f2fd,stroke:#1565c0,color:#0d47a1
    classDef leaf fill:#e8f5e9,stroke:#2e7d32,color:#1b5e20
    classDef shared fill:#f3e5f5,stroke:#6a1b9a,color:#4a148c

    MAIN["src/main.rs — thin shim"] --> LIB["src/lib.rs — facade<br/>aliases girpr_report, girpr_fetch, girpr_util_*"]
    LIB --> CLI["src/cli.rs + config.rs + logging.rs + biz.rs"]
    LIB --> REPAIR["src/repair/mod.rs — coordinator only"]
    REPAIR --> PH["phases: metadata, manifest, post"]
    REPAIR --> CHECK["phases/check.rs — check_one, verify_persistent"]
    REPAIR --> JOBS["src/repair/jobs.rs — one bounded unit executor<br/>repair units + check units, one --jobs window, one ticker"]
    JOBS --> FILE
    JOBS --> CHECK
    JOBS --> PERS
    REPAIR --> SCAN["scan.rs + reuse.rs"]
    REPAIR --> PURGE["purge.rs"]
    REPAIR --> PERS["persistent.rs + persistent_exec.rs<br/>prerequisites, relocate_stranded_av, download_one"]
    REPAIR --> SCOPE["scope: limits, ledger, report"]

    CLI --> POL["app/repair-policy"]
    CLI --> CCLI["crates/cli + log + exit + value-ranges + time"]
    CLI --> RCORE["crates/report-core (OutputFormat)"]
    FILE --> POL
    SCAN --> POL
    PH --> PLAN["app/repair-plan"]
    SCAN --> PLAN
    PURGE --> PLAN
    PERS --> PPLAN["app/persistent-plan"]
    FILE --> VERIFY["app/chunk-verify"]
    SCAN --> VERIFY
    PH --> FETCH["app/fetch (hyp + sophon)"]
    PERS --> FETCH
    PLAN --> FETCH
    PH --> AUDIO["app/audio"]
    REPAIR --> AUDIO
    FILE --> UPATH["app/util-path"]
    PERS --> UPATH
    PH --> INI["app/util-ini"]
    REPAIR --> LOCK["app/lock"]
    SCOPE --> REPORT["app/report"]

    PLAN --> ID["crates/chunk-cost + chunk-layout + filter<br/>+ path-shape"]
    PLAN --> UPATH
    FETCH --> PROTO["crates/proto"]
    FETCH --> DIGEST["crates/digest + retry + retry-driver"]
    FETCH --> WIRE["crates/hyp-wire + request-url + model<br/>+ crates/chunk-identity"]
    FETCH --> DISPATCH["app/dispatch"]
    FETCH --> PPLAN
    FETCH --> VERIFY
    FETCH --> UHASH["app/util-hash"]
    FETCH --> UPATH
    LOCK --> LT["crates/time + fs-identity"]
    AUDIO --> LR["app/line-reader"]
    INI --> LR
    REPORT --> RCORE
    REPORT --> COUNTER["app/util-counter"]
    FILE --> ASJOIN["crates/async-join (join_iter)"]
    PH --> ASJOIN
    VERIFY --> UHASH
    UPATH --> FS["crates/fs-names + path-shape"]

    class MAIN,LIB bin
    class REPAIR,PH,CHECK,JOBS,FILE,SCAN,PURGE,PERS,SCOPE facade
    class CLI,POL,PLAN,PPLAN,VERIFY,FETCH,AUDIO,UPATH,INI,LOCK,REPORT,DISPATCH,UHASH,COUNTER,LR leaf
    class ID,PROTO,DIGEST,WIRE,LT,RCORE,CCLI,FS,ASJOIN shared
```

---

## 22. L4 — Resume state machine — same install, next run

The two write modes resume differently, each in the way that suits its write direction.
Every resume is safe because the whole-file MD5 gates the version claim.

```mermaid
stateDiagram-v2
    [*] --> Interrupted: a run stops mid-flight (ceiling, failure, kill)

    Interrupted --> ReScanI: mode auto or inplace — no artefact
    ReScanI --> IntactI: next run re-reads each planned file once
    IntactI --> RewriteI: chunks correct where they belong stay
    RewriteI --> GateI: rewrite only the wrong chunks
    GateI --> ConfigBump: final whole-file MD5 passes

    Interrupted --> KeepPrefixT: mode temp — open {path}_tmp without truncation
    KeepPrefixT --> ResumeT: tmp_len >= chunk end means already done
    ResumeT --> DigestFailT: a chunk fails its decoded MD5
    DigestFailT --> RollbackT: set_len(chunk.offset), reset tmp_len
    RollbackT --> ResumeT
    ResumeT --> PromoteT: len == size and md5(tmp) == planned md5
    PromoteT --> AtomicRenameT: std fs rename tmp to final (atomic overwrite)
    AtomicRenameT --> ConfigBump

    ConfigBump --> [*]: config.ini advanced only if EVERY planned file verified

    note right of ReScanI
        in-place: no rollback, a corrupt prefix
        cannot be inherited; next scan finds it
    end note
    note right of RollbackT
        temp: every retained byte was digest-checked
        when written; the resume point stays honest
    end note
```

**Rerun is safe** overall: intact files are skipped, and the rest are re-verified.
`--check-only` performs only step 1 for every file (presence, length, MD5) and writes
nothing; a malformed manifest chunk range is refused at plan time (exit 2) so it cannot
report such a file intact.

---

## 23. L4 — Fast-resume session state machine

Diagram 22 is the **byte-level** story: after an interruption a write mode resumes
a partially written file — in place by re-verification, in temp mode by the
retained `*_tmp` prefix. This diagram is a **separate, opt-in layer**: an
`app/fast-resume/` record of whole-file verdicts that lets a later run skip a
file without reading it at all. It never resumes a partial file and does not
replace either byte-level path; both end at the whole-file MD5 gate that guards
the `config.ini` bump. `README.md` is the authority for its flags, `SUMMARY`
keys and exit classes.

```mermaid
stateDiagram-v2
    [*] --> prepare: repair::run calls session::prepare before plan_phase

    state "plain run — neither opt-in" as Plain
    state "SessionMode::Plain" as PlainMode
    state "discard_state_record under the sidecar lock + tracing::warn! (stderr only)" as Discard
    state "StateDb::open_existing → read_meta / snapshot_files" as Load
    state "fingerprint_of + Fingerprint::differences" as Fp
    state "SessionMode::Fresh" as Fresh
    state "SessionMode::Reuse" as Reuse
    state "identity_differences / Session::note_target_roll (whole record)" as Roll
    state "SessionMode::Discarded" as Discarded
    state "manifest_roll_of → Session::note_manifest_roll (one subsystem)" as ManifestRoll
    state "partial roll: changed / disappeared required identity; record and config kept" as Partial
    state "stat_validated_rels → row_survives_stat / mtime_predates_session_end" as Guard
    state "RepairPlan::filter → scan::scan_plan → jobs::run_units (base units)" as Filtered
    state "note_outcome → SessionRecorder::note (Skipped or Repaired, with gate snapshot)" as Record
    state "session::store via finish_with_store (pinned StateWrite, Durability::Immediate)" as Store
    state "StoreOutcome — written, reused, updated or discarded (updated also covers a scoped roll)" as Outcome
    state "resume_state=discarded resume_skipped=0 (whole roll only)" as Reported
    state "session::fresh_after_roll → fresh record for the new target" as FreshRecord
    state "RunFailure::write → exit 3 (record commit)" as WriteFail
    state "exit 1 usage — mismatch or unusable record" as Usage1
    state "exit 0, per-file 3 or runtime 5 with the record kept" as Finish

    prepare --> Plain: ctx.fast_resume and ctx.resume both false
    Plain --> PlainMode: no record
    Plain --> Discard: state_path or lock sidecar exists (pending_discard)
    Discard --> PlainMode: unflagged SUMMARY byte-identical; delete on Ok only

    prepare --> Load: --fast-resume or --resume
    Load --> Fresh: no record, or STATE_VERSION / CONFIG_REVISION rolled (warn)
    Load --> Fp: meta rows and verified rows read, handle dropped
    Fp --> Reuse: compatible fingerprint
    Fp --> Usage1: --fast-resume config mismatch, or --resume record no longer matches

    Reuse --> Roll: identity_differences after fetch_plan_network
    Roll --> Discarded: whole-record roll: warn + discard under the sidecar lock (a failed delete warns and stays Discarded — no fresh record)
    Roll --> ManifestRoll: no whole-record roll
    ManifestRoll --> Partial: changed digest or disappeared required key → note_manifest_roll warns with the subsystem
    ManifestRoll --> Guard: no manifest identity change (a new key only adds an identity row)
    Partial --> Guard: only that subsystem's rows dropped; queued on writable runs, never in read-only modes
    Guard --> Filtered: survivors only; dropped rows queued on writable runs
    Filtered --> Record: Repaired::Skipped or Repaired::Repaired
    Fresh --> Record
    Record --> Store: finish_with_store while the install lock is held
    Store --> Outcome: resume_state and resume_skipped appended to SUMMARY
    Store --> WriteFail: open or commit failure
    Discarded --> Reported: resume_state=discarded resume_skipped=0 on the SUMMARY
    Reported --> FreshRecord: --fast-resume re-records the NEW target under the lock (only when the discard removed the record)
    Reported --> Finish: --resume wrote no record; CLI flags required again
    FreshRecord --> Finish
    Outcome --> Finish
    PlainMode --> Finish
    Usage1 --> [*]: record kept for inspection

    note right of Guard
        regular followed file, exact size plus exact
        known-nonzero mtime_ns; a recorded mtime within
        COARSE_MTIME_TICK_NS of session_end is re-read
    end note
    note right of Store
        success, per-file 3 and runtime 5 all persist;
        a fatal Err(RunFailure) leaves the record untouched.
        Rows land only when the file still matches the
        snapshot taken at its gate. Meta, identities,
        removals and rows commit in one pinned
        transaction or none
    end note
```

`README.md`'s **Fast resume — session record** owns the flags, the fingerprint
fields, both identity gates, the `SUMMARY` keys and the exit classes. The state
machine above is the visual index of that flow: `session::prepare` →
`identity_differences` / `manifest_roll_of` → `stat_validated_rels` →
`RepairPlan::filter` → `note_outcome` → `session::store` via `finish_with_store`.

---

## One-line summary of the whole atlas

```
main shim → run() → [PLAN: metadata → REPORT → manifest fan-out → build_plan
→ scan → ceilings → PLAN] → [EXECUTE: mkdir → lock → audio → stale sweep → relocate AV
→ purge-before → purge-only early return; check-only returns from the one unit executor
in verify-only mode, else repair: persistent-asset + base-file units in one bounded
--jobs window, one ticker and one ceiling install
→ post: audio → purge-after → mirrors → markers → config.ini LAST] → SUMMARY → flush → exit code
```

Sources: `README.md` (the authority for the action graph and the machine contracts),
`docs/02-repair-chunk-spec.md`, `docs/03-repair-rust-implementation-plan.md`, and the
Rust sources under `src/`, `app/` and `crates/` at the paths and symbol names named in
each diagram. Find any of them with the lookups under **Locating a node**.

Shared leaves behind the facade aliases (`src/lib.rs`) that several diagrams rely on:
`crates/report-core` (ordered record/emit sink, `OutputFormat`),
`crates/async-join` (`spawn_blocking_with`, `join_iter`, `join_indices`),
`crates/chunk-identity`, `crates/chunk-layout`, `crates/chunk-cost`, `crates/hyp-wire`,
`crates/request-url`, `crates/value-ranges`, `crates/log`, `crates/cli`, `crates/exit`,
`app/chunk-verify` (`Verdict`, `verify_whole_file`), `app/audio`
(`resolve_effective_audio`, `write_scan_file`), `app/dispatch`, `app/util-ini`,
`app/util-counter`, and `app/repair-plan/src/path_scope.rs`.
