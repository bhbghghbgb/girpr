//! Argument surface: the raw clap `Args` plus the input normalization that runs
//! before anything else (audio codes, `1 <= jobs <= MAX_JOBS`).
//!
//! [`Args`] is deliberately dumb: it describes the flags and nothing more. The
//! checked form is [`crate::config::RunCtx`], built in [`Args::into_ctx`] so the
//! validation order is one readable function and the error text reaches stderr
//! unchanged.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args as ClapArgs, Parser, ValueEnum};
use girpr_audio_language::{AudioCode, CaseFold, normalize_audio_token};

use crate::Biz;
use crate::config::{EndpointOverrides, RunCtx, StageTarget, endpoint_pair};
use crate::repair::file::CHUNK_FETCH_WINDOW;
use crate::repair::scope::Limits;
use crate::retry::BackoffPolicy;
use girpr_cli::{RangeBound, RangeFact, check_in_range};
use girpr_repair_plan::PathScope;
use girpr_repair_policy::RepairMode;

/// Concurrent file window used when `--jobs` is omitted.
pub const DEFAULT_JOBS: usize = 4;

/// Largest accepted `--jobs` value.
///
/// This caps the in-flight window of file tasks on the blocking pool, not the
/// async runtime's worker threads, so a large value does not ask for one OS
/// thread per file. It is a typo guard: it rejects a mistyped window at the
/// flag rather than deep into a run, where the failure would be harder to name.
pub const MAX_JOBS: usize = 1024;

/// The one-paragraph `--jobs` help.
///
/// Both numbers in it are the constants the check itself uses, so the help
/// cannot describe a default or ceiling the run does not apply.
fn jobs_help() -> String {
    format!(
        "Max concurrent FILES. Inside one file, a staged disjoint layout overlaps up to \
         --chunk-window chunk writes, so peak in-flight writes can reach --jobs × \
         --chunk-window (defaults {DEFAULT_JOBS} × {CHUNK_FETCH_WINDOW}); ordered and \
         temp layouts stay sequential inside a file. On HDD size that product, not each \
         flag alone (e.g. --jobs 1-2 with the default window, or --chunk-window 1). \
         SSD: 4-8. This bounds in-flight file tasks, not tokio worker threads; \
         `--io-threads` is a deprecated alias. Defaults to {DEFAULT_JOBS} when omitted; \
         values above {MAX_JOBS} are a usage error."
    )
}

/// The `--jobs` long help: the paragraph plus the default annotation.
///
/// clap annotates `default_value` flags itself, but `jobs` is an `Option` whose
/// default is applied by [`Args::into_ctx`] — it must stay `None` when the flag
/// is absent so the run does not mistake the default for a deliberate value.
fn jobs_long_help() -> String {
    format!("{}\n\n[default: {DEFAULT_JOBS}]", jobs_help())
}

/// Largest accepted `--chunk-window` value.
///
/// The window is the number of chunk writes one file may overlap. The ceiling
/// is a typo guard and a bounded-concurrency contract: it keeps a single flag
/// from multiplying `--jobs` into an unbounded number of in-flight writes.
pub const MAX_CHUNK_WINDOW: usize = 16;

/// The one-paragraph `--chunk-window` help, generated from the applied
/// constants so the published text cannot drift from the validation.
fn chunk_window_help() -> String {
    format!(
        "Max concurrent chunk WRITES inside one file (default {CHUNK_FETCH_WINDOW}, \
         max {MAX_CHUNK_WINDOW}). On HDD size the --jobs × --chunk-window product, \
         not this flag alone: overlapping writes contend for the same disk, and \
         writes across files multiply this one — peak in-flight writes can reach \
         --jobs × --chunk-window. Wider windows overlap more decode and network work \
         on SSD. Values above {MAX_CHUNK_WINDOW} are a usage error."
    )
}

fn chunk_window_long_help() -> String {
    format!("{}\n\n[default: {CHUNK_FETCH_WINDOW}]", chunk_window_help())
}

// The five global flags are declared once in `girpr-cli`. They are flattened
// into `Args` at their original position, so the published help order and the
// other flags are unchanged. This binary's flags are not clap-global and its
// possible-value descriptions are its own.
girpr_cli::global_args! {
    #[derive(ClapArgs, Debug)]
    pub struct GlobalArgs {
        order = output_first;
        global = false;
        output_value_name = "OUTPUT";
        docs = {
            log_level = "Console verbosity: `error`/`warn`/`info`/`debug`/`trace`.\n\nThe console is for the person watching the run, so it is `info` by\ndefault. `RUST_LOG` *adds* to it: it can turn up other crates\n(`RUST_LOG=reqwest=debug`), but it cannot change this program's own\n`girpr=<level>` directive, because the flag's directive is appended\nlast and wins a tie on that target. A more specific directive still\napplies, though: `RUST_LOG=girpr::repair=trace` turns up that module.",
            log_file_level = "Log file verbosity: `error`/`warn`/`info`/`debug`/`trace`.\n\nThe file is for the person reading it afterwards, so in a debug build\nit defaults one step louder than the console (`debug`); a release\nbuild defaults to `info`, like the console. `GIRPR_LOG_FILE_LEVEL`\nsays otherwise when this flag is absent. The two levels are separate\nbecause they answer separate questions, and a run that wants a quiet\nconsole and a detailed file should not have to choose.",
            log_file = "Where the log file goes.\n\nIn a **release** build the default is `logs/girpr_<timestamp>.log` in a\n`logs/` directory beside the executable; in a **debug** build there is\nno default and the file is written only because this flag named it.\n`GIRPR_LOG_FILE` names one when this flag does not. Missing parent\ndirectories are created. A file that cannot be opened is a stderr\nwarning, never a failure.",
            no_log_file = "Write no log file at all.\n\nThe console is unaffected: this turns off the *file*, which is where a\nrun is read afterwards, and not the console, which is where a run is\nwatched while it happens.\n\nA release build writes a log file by default and this turns that off;\na debug build writes none by default and this says so explicitly.\nIt cannot be combined with `--log-file`: the two say opposite things\nabout the same file, and a usage error says so rather than one of them\nsilently winning.",
            output = "How stdout is written: one human `key=value` line per record, or one JSON\nobject per line (NDJSON) carrying the same records in the same order. Only\nstdout is affected — diagnostics stay on stderr as `tracing` events either\nway. `--log-file`, if given, carries each rendered line as the message of\na `tracing` record under the text formatter's timestamp/level/target\nprefix, so its lines are not byte-identical to the stdout lines.",
        };
        possible_values = {
            text = "One human-readable `key=value` line per record: `SUMMARY total=0 …`. The default, and the format every doc example and golden line is written against",
            json = "One JSON object per line (NDJSON), same records, same order: `{\"event\":\"summary\",\"total\":0,…}`. No enclosing array, so a caller can stream it and recover the exact ordering",
        };
    }
}

#[derive(Parser, Debug)]
#[command(name = "girpr", about = "GI low-disk repair patcher")]
pub struct Args {
    /// Game install directory (contains config.ini, *_Data, ...)
    #[arg(long)]
    pub game_path: PathBuf,

    /// Game biz / channel. Required on every run except `--resume`, where it
    /// comes from the recorded fingerprint instead.
    #[arg(long, value_enum, required_unless_present = "resume")]
    pub biz: Option<Biz>,

    /// Record this run's output-affecting configuration and verified files in
    /// `<game-dir>/girpr_fast_resume.redb`, reusing compatible rows from an
    /// earlier run. Composes with every other flag; an unflagged run discards
    /// the record with a warning.
    #[arg(long, conflicts_with = "resume")]
    pub fast_resume: bool,

    /// Resume from the session recorded in `<game-dir>/girpr_fast_resume.redb`:
    /// the configuration comes from the record, so no output-affecting flag
    /// may be passed. Environmental flags (path, concurrency, endpoints,
    /// output and logging) remain settable. A missing or incompatible record
    /// is a usage error.
    #[arg(
        long,
        conflicts_with = "fast_resume",
        conflicts_with_all = [
            "biz",
            "audio",
            "include",
            "exclude",
            "max_files",
            "max_delete_bytes",
            "max_download_bytes",
            "max_write_bytes",
            "max_verified_download_bytes",
            "max_verified_write_bytes",
            "repair_mode",
            "with_persistent",
            "check_only",
            "purge_only",
            "dry_run",
            "print_plan",
            "scan",
            "purge_before",
            "purge_after",
            "fail_fast",
            "plan_out",
            "update",
        ]
    )]
    pub resume: bool,

    /// Audio languages to keep (repeatable). If omitted, keeps current selection
    /// (falls back to `en-us` if the scan file is missing). Use `--audio none`
    /// for game-only (no audio); in a writable run it overwrites the scan file
    /// with an empty list. `--dry-run`, `--check-only` and `--print-plan` write
    /// nothing, so the scan file is left untouched there; `--purge-only`
    /// without `--dry-run` overwrites it before purging. `none` cannot be
    /// mixed with language codes. Surrounding whitespace on a value is ignored.
    #[arg(long = "audio")]
    pub audio: Vec<String>,

    #[arg(
        long = "jobs",
        visible_alias = "io-threads",
        help = jobs_help(),
        long_help = jobs_long_help()
    )]
    pub jobs: Option<usize>,

    #[arg(
        long = "chunk-window",
        help = chunk_window_help(),
        long_help = chunk_window_long_help()
    )]
    pub chunk_window: Option<usize>,

    /// Delete files not in the live manifest after patching.
    /// Same cleanup as `--purge-before`, only the timing differs.
    #[arg(long)]
    pub purge_after: bool,

    /// Same files-cleanup as `--purge-after`, but run before patching
    /// (frees space for the repair itself).
    #[arg(long)]
    pub purge_before: bool,

    /// Only act on paths matching this glob (repeatable). Matched against the
    /// `/`-separated path relative to `--game-path`, case-insensitively.
    /// NOTE: `*` also crosses `/`, so `*.blk` matches at any depth. Paths that
    /// do not match are treated as nonexistent: not repaired, not deleted, and
    /// `config.ini` is not bumped. With no `--include`, every path is admitted.
    /// A leading `./` or `/` and doubled separators are read as the canonical
    /// relative path; an empty glob or one ending in `/` is a usage error —
    /// write `dir` or `dir/**`. A `..` component (including inside a
    /// `{...}` alternate) is a usage error too, as is a `{...}` alternate
    /// with an empty or `.` component.
    #[arg(long = "include", value_name = "GLOB")]
    pub include: Vec<String>,

    /// Treat paths matching this glob as nonexistent (repeatable). Beats
    /// `--include`. e.g. `--exclude "*.tmp"` protects in-flight temp files.
    /// The same spelling rules as `--include`: redundant separators are read
    /// as the canonical relative path, an empty glob or one ending in
    /// `/` is a usage error rather than an exclude that silently hides
    /// nothing, and a `..` component is a usage error too (including
    /// inside a `{...}` alternate).
    #[arg(long = "exclude", value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Refuse the run (exit 5) if the plan touches more than N files. `0` is a
    /// valid ceiling, not a usage error. Checked *after* `--include`, so it
    /// means "the files the scope selected". Under `--with-persistent`,
    /// persistent files join this count, so a base plan that fits on its own
    /// can still refuse.
    #[arg(long, value_name = "N")]
    pub max_files: Option<u64>,

    /// Refuse the run (exit 5) if the files-cleanup would delete more than N
    /// bytes. Counted once over both purge passes; out-of-scope paths are not
    /// candidates and so never count.
    #[arg(long, value_name = "N")]
    pub max_delete_bytes: Option<u64>,

    /// Refuse the run (exit 5) if the plan's estimated chunk downloads exceed N
    /// bytes, and hard-stop mid-flight if reuse falls back to more than the
    /// estimate predicted. The estimate counts only what the local chunk map
    /// cannot supply, so a ceiling set to the estimate still stops a run whose
    /// reuse path breaks. Under `--with-persistent`, each persistent file's
    /// full size joins that figure, so a base plan that fits on its own can
    /// still refuse. Does not bound metadata or manifest traffic.
    #[arg(long, value_name = "N")]
    pub max_download_bytes: Option<u64>,

    /// Hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-write-bytes`)
    /// once this many bytes have been written into the install — the target
    /// itself on the in-place path, `{path}.tmp` on the temp path. Unlike
    /// `download_bytes`, this is the disk cost: every reuse-copy and every
    /// chunk write is counted, so a zero-reuse run is bounded too. Cannot be a
    /// pre-flight refusal — reuse success is decided per chunk at runtime.
    #[arg(long, value_name = "N")]
    pub max_write_bytes: Option<u64>,

    /// Hard-stop mid-flight (exit `5`,
    /// `SUMMARY stopped=--max-verified-download-bytes`) once this many
    /// **verified** download bytes have been made — the bytes of the files
    /// that were actually repaired, not the traffic the run caused. A budget
    /// on the *repair* rather than on the network: a retry that fetched the
    /// same chunk twice, and a chunk that failed its digest, cost nothing
    /// here. Cannot be a pre-flight refusal — the split between the two
    /// figures is only known at runtime.
    #[arg(long, value_name = "N")]
    pub max_verified_download_bytes: Option<u64>,

    /// Hard-stop mid-flight (exit `5`,
    /// `SUMMARY stopped=--max-verified-write-bytes`) once this many bytes
    /// have been written into the install **from sources that passed their
    /// gate**. The same split as `--max-write-bytes`, on the other half: the
    /// bytes that landed without passing a gate are spent and are what
    /// `--max-write-bytes` bounds; this bounds the bytes the repair was
    /// allowed to spend. Cannot be a pre-flight refusal — the split between
    /// the two figures is only known at runtime.
    #[arg(long, value_name = "N")]
    pub max_verified_write_bytes: Option<u64>,

    /// Cap the RAM all in-flight jobs may hold at once. A job that cannot
    /// charge its buffer waits until enough of it is released by jobs that
    /// finish or by running jobs giving back bytes they no longer hold; it
    /// is never demoted by this wait. `0` admits nothing, so every job takes
    /// its zero-RAM path.
    #[arg(
        long = "max-global-mem-budget-bytes",
        visible_alias = "max-mem-budget-bytes",
        value_name = "N"
    )]
    pub max_global_mem_budget_bytes: Option<u64>,

    /// Cap the RAM one job may hold while repairing one file. A file whose
    /// preferred path needs more is repaired in bands within the cap; `0`
    /// repairs with no staging (live-copy/download only). Defaults to
    /// --max-global-mem-budget-bytes when that is given — with only that
    /// global cap set, a banded file can charge up to ~the whole pool and
    /// banded files serialize, so set this to about the global cap / jobs
    /// for banded parallelism (running jobs releasing dead bytes mid-attempt
    /// mitigates that serialisation; it does not remove it).
    #[arg(long = "max-job-mem-budget-bytes", value_name = "N")]
    pub max_job_mem_budget_bytes: Option<u64>,

    /// How each file is repaired.
    /// `auto` (the default) repairs in place when the target can be opened
    /// for writing, and writes it the `temp` way when it cannot; `inplace`
    /// forces the in-place path; `temp` assembles the repair in `{path}.tmp`
    /// and renames it over the target — **the target file is never modified**
    /// and the swap is atomic, at the cost of the whole file existing twice;
    /// `discard` deletes the target and writes it from scratch.
    #[arg(long, value_enum)]
    pub repair_mode: Option<RepairMode>,

    /// Read the whole install once, in the plan phase, and report the
    /// **exact** figures: the bytes the repair will really download, the
    /// chunks that are damaged, and the bytes the scan read. Costs a full
    /// read of every planned file, and makes a ceiling refusal slower (the
    /// estimate a ceiling is checked against is only exact after the scan).
    #[arg(long)]
    pub scan: bool,

    /// Query the dispatcher and include the `Persistent/` update in the plan.
    /// Opt-in: without it no dispatcher or persistent request is made and the
    /// `PLAN`, `SUMMARY` and exit codes stay byte-identical. Read-only modes
    /// list the persistent work without writing markers or mirrors;
    /// `--purge-only` does no persistent work at all.
    #[arg(long)]
    pub with_persistent: bool,

    /// Only verify (size+md5) and report; writes nothing.
    /// One run mode only: cannot be combined with `--purge-only` or
    /// `--print-plan` (`--dry-run` still composes).
    #[arg(long, conflicts_with_all = ["purge_only", "print_plan"])]
    pub check_only: bool,

    /// Make the install match the live manifest without repairing anything:
    /// runs the files-cleanup and the post-phase, skips the unit window. The
    /// inverse of `--check-only` ("is it intact?" → "make it match").
    /// `config.ini` is **not** bumped — a cleanup does not put the bytes in
    /// place, so claiming the newer version would desync the launcher.
    /// One run mode only: cannot be combined with `--check-only` or
    /// `--print-plan` (`--dry-run` still composes).
    #[arg(long, conflicts_with_all = ["check_only", "print_plan"])]
    pub purge_only: bool,

    /// Stop the run as soon as one file exhausts its retries: no further files
    /// are started, and a file gets one attempt instead of five. Without it a
    /// failing file spends a bounded retry-sleep budget (5 s shared by its file
    /// and chunk retries), so a plan of a few thousand failing files can still
    /// hang for hours before reaching its SUMMARY. Counters stay honest: the
    /// file that failed still counts as failed, exit `3`.
    #[arg(long)]
    pub fail_fast: bool,

    /// Print actions without writing anything
    #[arg(long)]
    pub dry_run: bool,

    /// Print the whole plan (`PLAN files=… est_download_bytes=… purge_files=…`)
    /// to stdout and exit 0 without repairing, purging or bumping anything —
    /// unless a ceiling trips first: ceilings are checked before the plan is
    /// published, and a tripped one refuses (exit 5) instead.
    /// NOT an offline mode: the plan *is* the manifest, so this still fetches
    /// the API and the manifests, exactly as any other run does.
    /// One run mode only: cannot be combined with `--check-only` or
    /// `--purge-only` (`--dry-run` still composes).
    #[arg(long, conflicts_with_all = ["check_only", "purge_only"])]
    pub print_plan: bool,

    /// Update operation: trust a file whose whole-file `(md5, size)` is unchanged
    /// between the old and live manifests and skip it **unread**. Changed files
    /// are repaired exactly as in a normal repair. The risk is explicit: a
    /// corrupt-but-version-correct unchanged file passes silently and
    /// `config.ini` still bumps — `--check-only` is the detector for that.
    /// Conflicts with `--check-only` and `--purge-only`; composes with
    /// `--dry-run`, `--print-plan`, `--scan` and the staging flags.
    #[arg(long, conflicts_with_all = ["check_only", "purge_only"])]
    pub update: bool,

    /// Opt in to patch-diff repair: instead of downloading chunks, apply the
    /// patch bundles the manifests declare. Patching runs only when **all**
    /// of these hold — `--patch` is passed, `--repair-mode temp` is requested
    /// explicitly (`auto` and `inplace` never patch), and `--staging-dir`
    /// names the store the patch bundles live in. When any conjunct fails,
    /// patching is skipped and the run proceeds exactly as an unpatched
    /// run (one warning names the missing conjunct when a patch build is
    /// on offer for your version); it is never a usage error.
    /// Off by default: an unflagged run derives no patch candidates and
    /// fetches no bundles. Composes with every other flag, including
    /// `--resume` (the flag is supplied per resumed run, like `--staging-dir`).
    #[arg(long)]
    pub patch: bool,

    /// Also write the per-file plan detail to this file as JSON
    /// `{repair:[{rel,size,chunks_total,est_download_bytes,mode,extra_bytes}],purge:[{rel,size}]}`.
    /// `mode` is `inplace` or `temp`; `extra_bytes` is the extra disk the file
    /// needs beyond the install. `persistent` is present only under
    /// `--with-persistent`, as
    /// `{files,bytes,scan_excludes_persistent,scope,assets,markers,mirrors}`.
    /// Implies nothing: use it with `--print-plan`, or on its own to dump the
    /// plan of a run that does the work.
    #[arg(long, value_name = "FILE")]
    pub plan_out: Option<PathBuf>,

    /// Where the content-addressed chunk-staging blob store lives. It must be
    /// outside `--game-path` (overlap in either direction is refused) and is
    /// never inside the install. Only writable runs create it; read-only runs
    /// create nothing. It is consumed during repair/update and populated by
    /// `--stage-only` and by a repair run's pre-stage pass. The path is
    /// environmental: it is never fingerprinted and never restored under
    /// `--resume`.
    #[arg(long, value_name = "DIR")]
    pub staging_dir: Option<PathBuf>,

    /// Stage missing chunks into `--staging-dir` without touching any game
    /// file: downloads the distinct missing-blob set into the store only.
    /// Requires `--staging-dir`. Conflicts with `--check-only`, `--purge-only`,
    /// `--purge-before`, `--purge-after`, `--resume`, `--fast-resume` and
    /// `--with-persistent`; composes with `--dry-run`, `--print-plan`,
    /// `--scan`, `--include`/`--exclude`, ceilings and `--update`.
    #[arg(
        long,
        conflicts_with_all = [
            "check_only",
            "purge_only",
            "purge_before",
            "purge_after",
            "resume",
            "fast_resume",
            "with_persistent",
        ]
    )]
    pub stage_only: bool,

    /// With `--stage-only`, stage the branch's `pre_download` package instead
    /// of live `main`: the target build is fetched from that package (any
    /// version), so a behind-live local version stages `pre_download`
    /// directly with a warning. Requires `--stage-only` (and, through it,
    /// `--staging-dir`); refused on every other run rather than ignored.
    #[arg(long, requires = "stage_only")]
    pub predownload: bool,

    #[command(flatten)]
    pub globals: GlobalArgs,

    /// Point the HYP API at this base URL instead of the production CDN.
    /// Overrides the `GIRPR_HYP_BASE` env var. Must be an absolute
    /// `http://`/`https://` URL with a host; an empty or invalid value — flag
    /// or env var — is a usage error. NOTE: this redirects
    /// `getGameConfigs`/`getGameBranches`/`getBuild`/`getGameDeprecatedFileConfigs`
    /// only — the manifest and chunk URLs come from `url_prefix` inside the
    /// *response bodies*, so a mock server must return bodies pointing at itself.
    #[arg(long, value_name = "URL")]
    pub hyp_base: Option<String>,

    /// Point the Sophon `getBuild` API at this base URL. Overrides
    /// `GIRPR_SOPHON_BASE`. Must be an absolute `http://`/`https://` URL with
    /// a host; an empty or invalid value — flag or env var — is a usage
    /// error. Same caveat as `--hyp-base`: only `getBuild` is redirected;
    /// manifests and chunks follow `url_prefix` in the bodies.
    #[arg(long, value_name = "URL")]
    pub sophon_base: Option<String>,
}

/// Build the error for a `--resume` record that could not be opened or read.
///
/// A missing record is the documented usage error (exit 1). Every other
/// failure goes through the shared record classification: a corrupt or
/// wrongly-versioned record is usage, while an I/O failure (permission,
/// disk, a sidecar held by another run) is typed as the write class inside
/// the error so the caller can recover it — the same split the repair
/// phases apply when they open the record again.
fn resume_record_error(context: &str, error: girpr_fast_resume::StateError) -> anyhow::Error {
    use girpr_fast_resume::StateError;
    if matches!(&error, StateError::Io(e) if e.kind() == std::io::ErrorKind::NotFound) {
        anyhow::anyhow!("{context}: {error}")
    } else {
        anyhow::Error::new(crate::repair::session::record_failure(
            format!("{context}: {error}"),
            &error,
        ))
    }
}

/// Refuse a numeric flag value outside its inclusive `[min, max]` range.
///
/// The range leaf supplies only the crossed-bound fact; this binary maps it
/// to its own `bail!` wording (`{name} must be >= {min}` / `<= {max}`),
/// which `into_ctx`'s callers classify as a usage error. Both bounds are
/// inclusive, so `min` and `max` themselves pass.
fn bounded(name: &str, value: usize, min: usize, max: usize) -> Result<()> {
    match check_in_range(value, min, Some(max)) {
        RangeFact::OutOfRange {
            bound: RangeBound::Minimum,
            ..
        } => bail!("{name} must be >= {min}"),
        RangeFact::OutOfRange {
            bound: RangeBound::Maximum,
            ..
        } => bail!("{name} must be <= {max}"),
        RangeFact::InRange => Ok(()),
    }
}

/// The output-affecting values `Args::into_ctx` assembles into a `RunCtx`,
/// resolved from the flags or the recorded fingerprint.
struct OutputAffecting {
    biz: Biz,
    audio: HashSet<AudioCode>,
    audio_explicit: bool,
    path_scope: PathScope,
    limits: Limits,
    repair_mode: RepairMode,
    repair_mode_explicit: bool,
    with_persistent: bool,
    check_only: bool,
    scan: bool,
    purge_only: bool,
    fail_fast: bool,
    dry_run: bool,
    print_plan: bool,
    plan_out: Option<PathBuf>,
    plan_out_requested: bool,
    purge_after: bool,
    purge_before: bool,
    update_trusted: bool,
}

impl Args {
    /// Validate the raw flags into a [`RunCtx`]. Nearly every failure here is
    /// a usage error (exit 1); the one exception is a `--resume` record that
    /// cannot be opened or read for I/O reasons, which arrives typed (see
    /// `resume_record_error`) for the caller to recover.
    ///
    /// `env_source` supplies the `GIRPR_*_BASE` environment values as data:
    /// it is asked for a variable by name and returns its value, if set.
    /// The production entry point passes the process environment
    /// (`std::env::var_os`); in-process callers pass an empty or controlled
    /// source, so an ambient shell export cannot change (or fail) a
    /// construction it was never part of. A variable is only ever asked
    /// about when the matching flag is absent — a present flag is the
    /// value, and the source is not consulted for that endpoint at all.
    pub fn into_ctx(
        self,
        env_source: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<RunCtx> {
        // An empty `--game-path` is not "the current directory": joining onto
        // an empty base yields the relative path itself, so an unset script
        // variable would aim reads, purge and repair at the process's working
        // directory. Clap already refuses a truly empty argv value; this also
        // refuses a whitespace-only value (a path of spaces is not an install)
        // and a hand-built `Args`. Naming the current directory stays
        // available, spelled explicitly as `.`. Checked before anything that
        // opens a file under the game path (the `--resume` record included).
        if self.game_path.to_string_lossy().trim().is_empty() {
            bail!("--game-path must not be empty (pass '.' explicitly for the current directory)");
        }
        // The staging flags are checked here, before any record is opened,
        // for the same reason as `--game-path`: a whitespace-only store path
        // must never silently become a working-directory-relative store.
        // Filesystem-shaped staging validation (overlap with `--game-path`,
        // foreign-dir/marker refusal) is the plan phase's job, not this
        // constructor's. The hand-built defences below mirror the clap
        // conflicts/requires for an `Args` built without the parser.
        if let Some(dir) = &self.staging_dir
            && dir.to_string_lossy().trim().is_empty()
        {
            bail!("--staging-dir must not be empty");
        }
        if self.stage_only && self.staging_dir.is_none() {
            bail!("--stage-only requires --staging-dir");
        }
        if self.predownload && !self.stage_only {
            bail!("--predownload requires --stage-only");
        }
        if self.update && (self.check_only || self.purge_only) {
            bail!("--update cannot be combined with --check-only or --purge-only");
        }
        if self.stage_only {
            let conflicting: Vec<&str> = [
                (self.check_only, "--check-only"),
                (self.purge_only, "--purge-only"),
                (self.purge_before, "--purge-before"),
                (self.purge_after, "--purge-after"),
                (self.resume, "--resume"),
                (self.fast_resume, "--fast-resume"),
                (self.with_persistent, "--with-persistent"),
            ]
            .iter()
            .filter(|(set, _)| *set)
            .map(|(_, name)| *name)
            .collect();
            if !conflicting.is_empty() {
                bail!(
                    "--stage-only cannot be combined with {}",
                    conflicting.join(", ")
                );
            }
        }
        let requested_jobs = self.jobs;
        let jobs = requested_jobs.unwrap_or(DEFAULT_JOBS);
        bounded("--jobs", jobs, 1, MAX_JOBS)?;
        let available = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        if let Some(warning) = excessive_jobs_warning(requested_jobs, available) {
            tracing::warn!("{warning}");
        }
        // P3: an explicit per-job budget above the pool is clamped by the
        // `min` in `Limits::effective_mem_budget_bytes`, because a job must
        // never ask for more than the pool can hold (its wait must terminate).
        // Warn once here, not per file, so the clamp is not silent.
        if let Some(warning) = mem_budget_clamp_warning(
            self.max_job_mem_budget_bytes,
            self.max_global_mem_budget_bytes,
        ) {
            tracing::warn!("{warning}");
        }
        let chunk_window = self.chunk_window.unwrap_or(CHUNK_FETCH_WINDOW);
        // Bounded independently of `--jobs`: the window multiplies the number
        // of in-flight chunk writes *inside* a file, so an unbounded flag would
        // defeat the per-file doctor that keeps HDD writes sequential-ish.
        bounded("--chunk-window", chunk_window, 1, MAX_CHUNK_WINDOW)?;
        // Endpoint overrides (flag, or the `GIRPR_*_BASE` value the supplied
        // env source returns for a flag's absence) must be absolute http(s)
        // bases with a host. Resolved and checked here, before the
        // `--resume` record is opened, so a mistyped base — including an
        // empty one from an unset script variable — is a usage error naming
        // its source instead of a client failure deep in a run. The flag
        // spelling and the env-resolved spelling are stored separately, and
        // the env source is consulted only where the flag is absent, so the
        // values are read exactly once, here, and `RunCtx::api_bases`
        // resolves the same precedence from the stored values at fetch time.
        let (hyp_base_override, hyp_base_env_override) = endpoint_pair(
            self.hyp_base.as_ref(),
            "--hyp-base",
            "GIRPR_HYP_BASE",
            env_source,
        )?;
        let (sophon_base_override, sophon_base_env_override) = endpoint_pair(
            self.sophon_base.as_ref(),
            "--sophon-base",
            "GIRPR_SOPHON_BASE",
            env_source,
        )?;
        let OutputAffecting {
            biz,
            audio,
            audio_explicit,
            path_scope,
            limits,
            repair_mode,
            repair_mode_explicit,
            with_persistent,
            check_only,
            scan,
            purge_only,
            fail_fast,
            dry_run,
            print_plan,
            plan_out,
            plan_out_requested,
            purge_after,
            purge_before,
            update_trusted,
        } = self.resolve_output_affecting()?;
        Ok(RunCtx {
            game_dir: self.game_path,
            biz,
            audio,
            audio_explicit,
            path_scope,
            limits,
            repair_mode,
            repair_mode_explicit,
            jobs,
            chunk_window,
            with_persistent,
            persistent_dispatch_override: None,
            check_only,
            scan,
            purge_only,
            fail_fast,
            dry_run,
            print_plan,
            plan_out,
            plan_out_requested,
            purge_after,
            purge_before,
            // Environmental staging inputs come from this run's own flags,
            // never from a record (there is no staging path to restore, and
            // a stage-only run cannot be resumed). The target is derived
            // from `--predownload` here, the one place the flag is read.
            staging_dir: self.staging_dir,
            patch_enabled: self.patch,
            stage_only: self.stage_only,
            stage_target: if self.predownload {
                StageTarget::Predownload
            } else {
                StageTarget::Main
            },
            update_trusted,
            output: self.globals.output,
            // Endpoint overrides: explicit flag > supplied `GIRPR_*_BASE`
            // env value > production, resolved by `RunCtx::api_bases` from
            // the spellings validated (and trimmed) above, before the
            // `--resume` record was opened.
            endpoints: EndpointOverrides {
                hyp_base_override,
                sophon_base_override,
                hyp_base_env_override,
                sophon_base_env_override,
            },
            backoff: BackoffPolicy::real(),
            fast_resume: self.fast_resume,
            resume: self.resume,
            // The test-only durability relaxation is never a CLI input:
            // a shipped run always commits durably.
            fast_resume_durability_relaxed: false,
        })
    }

    /// Resolve every output-affecting value from the flags, or from the
    /// recorded fingerprint under `--resume`.
    fn resolve_output_affecting(&self) -> Result<OutputAffecting> {
        // `--resume` takes every output-affecting value from the record. The
        // handle is read-only and dropped here: a rejected record is kept for
        // inspection, and the later repair phases open it again under their
        // own lock. Plain and `--fast-resume` runs never touch the file here.
        let recorded = if self.resume {
            let (_db, validated) = girpr_fast_resume::StateDb::open_existing_validated(
                &self.game_path,
            )
            .map_err(|e| resume_record_error("--resume cannot open the recorded session", e))?;
            Some(validated.meta.fingerprint)
        } else {
            None
        };
        let fp = recorded.as_ref();

        let biz = match fp {
            Some(fp) => <Biz as ValueEnum>::from_str(&fp.biz, false).map_err(|e| {
                anyhow::anyhow!("--resume cannot use recorded biz '{}': {e}", fp.biz)
            })?,
            None => self
                .biz
                .ok_or_else(|| anyhow::anyhow!("--biz is required unless --resume is set"))?,
        };
        // The recorded values are already canonical, but they still go through
        // the same checks as typed input: a corrupt record must not bypass the
        // "nothing downstream re-parses user input" rule.
        let audio_input: &[String] = match fp {
            Some(fp) => &fp.audio,
            None => &self.audio,
        };
        let audio = parse_audio_selection(audio_input)?;
        // No `--audio` at all -> autodetect (keep scan file, else en-us).
        // `--audio none` alone -> explicit game-only (empty set, overwrites
        // scan file).
        let audio_explicit = match fp {
            Some(fp) => fp.audio_explicit,
            None => !self.audio.is_empty(),
        };
        let (include, exclude): (&[String], &[String]) = match fp {
            Some(fp) => (&fp.include, &fp.exclude),
            None => (&self.include, &self.exclude),
        };
        // A bad glob is a usage error (exit 1) and says which one it was.
        let path_scope = PathScope::new(include, exclude)?;
        // The RAM budgets are environmental (they change how a file is
        // repaired, never what the install becomes), so they come from this
        // run's flags in both branches, exactly like `--jobs`: a record keeps
        // no RAM field to restore.
        let limits = match fp {
            Some(fp) => Limits {
                files: fp.max_files,
                delete_bytes: fp.max_delete_bytes,
                download_bytes: fp.max_download_bytes,
                write_bytes: fp.max_write_bytes,
                verified_download_bytes: fp.max_verified_download_bytes,
                verified_write_bytes: fp.max_verified_write_bytes,
                global_mem_budget_bytes: self.max_global_mem_budget_bytes,
                job_mem_budget_bytes: self.max_job_mem_budget_bytes,
            },
            None => Limits {
                files: self.max_files,
                delete_bytes: self.max_delete_bytes,
                download_bytes: self.max_download_bytes,
                write_bytes: self.max_write_bytes,
                verified_download_bytes: self.max_verified_download_bytes,
                verified_write_bytes: self.max_verified_write_bytes,
                global_mem_budget_bytes: self.max_global_mem_budget_bytes,
                job_mem_budget_bytes: self.max_job_mem_budget_bytes,
            },
        };
        let repair_mode = match fp {
            Some(fp) => {
                <RepairMode as ValueEnum>::from_str(&fp.repair_mode, false).map_err(|e| {
                    anyhow::anyhow!(
                        "--resume cannot use recorded repair mode '{}': {e}",
                        fp.repair_mode
                    )
                })?
            }
            None => self.repair_mode.unwrap_or_default(),
        };
        // The flag's *presence* is what the `SUMMARY repair_mode=` key
        // reports, so it is tracked next to the value: an unflagged run
        // must not grow a key.
        let repair_mode_explicit = match fp {
            Some(fp) => fp.repair_mode_explicit,
            None => self.repair_mode.is_some(),
        };
        // Per-field parsing above trusts each recorded field on its own, so
        // the combinations a checked command line can never produce are
        // refused here, before any of them takes effect: a recorded field
        // must not be able to smuggle in a meaning its explicitness bit
        // denies. See `validate_recorded_consistency`.
        if let Some(fp) = fp {
            validate_recorded_consistency(fp, repair_mode)?;
        }
        // The remaining output-affecting fields have the same names and
        // semantics in `Fingerprint` and in `Args`; one rule covers them all.
        macro_rules! resumed {
            ($field:ident) => {
                match fp {
                    Some(fp) => fp.$field,
                    None => self.$field,
                }
            };
        }
        // Only the *presence* of `--plan-out` is recorded; its path is
        // environmental and was never part of the fingerprint. Under `--resume`
        // the path is deliberately NOT restored — running the record from a
        // different install must not publish an artifact at a stale path — so
        // `plan_out` stays `None` and no artifact is published, while the bit
        // below is restored so the fingerprint still round-trips byte-for-byte.
        let plan_out_requested = match fp {
            Some(fp) => fp.plan_out_requested,
            None => self.plan_out.is_some(),
        };
        let plan_out = if fp.is_some() {
            None
        } else {
            self.plan_out.clone()
        };
        // The three run modes are mutually exclusive (clap refuses them
        // together on the command line), but the checked form must not let
        // a recorded fingerprint smuggle the combination back in: a record
        // written before the conflict existed, or built by hand, must be a
        // usage error here rather than precedence-resolving in the pipeline.
        // `--dry-run` is not a run mode and still composes with each one.
        let check_only = resumed!(check_only);
        let purge_only = resumed!(purge_only);
        let print_plan = resumed!(print_plan);
        let modes: Vec<&str> = [
            (check_only, "--check-only"),
            (purge_only, "--purge-only"),
            (print_plan, "--print-plan"),
        ]
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, name)| *name)
        .collect();
        if modes.len() > 1 {
            bail!(
                "{} cannot be combined: --check-only, --purge-only and --print-plan are \
                 mutually exclusive run modes",
                modes.join(", ")
            );
        }
        let with_persistent = resumed!(with_persistent);
        let scan = resumed!(scan);
        let fail_fast = resumed!(fail_fast);
        let dry_run = resumed!(dry_run);
        let purge_after = resumed!(purge_after);
        let purge_before = resumed!(purge_before);
        // The `resumed!` rule, spelled out because the flag is named
        // `--update` while the fingerprint field is `update_trusted`:
        // restored from the record under `--resume`, taken from the flag
        // otherwise. `--update` beside `--resume` itself is a clap conflict.
        let update_trusted = match fp {
            Some(fp) => fp.update_trusted,
            None => self.update,
        };
        Ok(OutputAffecting {
            biz,
            audio,
            audio_explicit,
            path_scope,
            limits,
            repair_mode,
            repair_mode_explicit,
            with_persistent,
            check_only,
            scan,
            purge_only,
            fail_fast,
            dry_run,
            print_plan,
            plan_out,
            plan_out_requested,
            purge_after,
            purge_before,
            update_trusted,
        })
    }
}

/// The warning for a file window wider than the host's parallelism.
///
/// `--jobs` bounds in-flight file tasks, not worker threads: each file task
/// does synchronous disk I/O, so admitting more tasks than logical CPUs can
/// contend for the disk without adding throughput. The runtime itself is sized
/// from the host alone (`available.max(2).saturating_add(1)` in the binary),
/// never from `--jobs`: file tasks run on the blocking pool, so a wide file
/// window neither grows nor starves the worker set, and this warning is about
/// oversubscription, not starvation. It is a warning rather than a refusal
/// because an oversized window can still be a deliberate choice.
///
/// `requested` is the flag's value, not the default: `None` means the user did
/// not ask for a window at all, and the default is never warned about. A small
/// host must not make every unflagged run noisy.
fn excessive_jobs_warning(requested: Option<usize>, available: usize) -> Option<String> {
    let jobs = requested?;
    (jobs > available).then(|| {
        format!(
            "--jobs {jobs} exceeds the host's {available} logical CPUs; file tasks do blocking \
             disk I/O, so a wider window than the CPU count can contend for the disk without \
             adding throughput. --jobs bounds concurrent files, not worker threads"
        )
    })
}

/// The warning for an explicit per-job memory budget above the global pool.
///
/// [`Limits::effective_mem_budget_bytes`] clamps with `min`, because a job
/// must never ask for more than the pool can ever hold (its admission wait has
/// to terminate). The clamp is otherwise silent, so the run would hold less
/// than the flag asked for with no clue why; one startup warning names both
/// flags. `None` when either flag is absent or the budget already fits.
fn mem_budget_clamp_warning(job: Option<u64>, pool: Option<u64>) -> Option<String> {
    let (job, pool) = (job?, pool?);
    (job > pool).then(|| {
        format!(
            "--max-job-mem-budget-bytes {job} exceeds --max-global-mem-budget-bytes {pool}; \
             the per-job memory budget is clamped to the pool"
        )
    })
}

/// Cross-field consistency of a recorded fingerprint — the combinations no
/// product-written record can contain, because of how the checked command
/// line derives each pair:
///
/// - `audio` with `audio_explicit=false` is never written: omitting
///   `--audio` records an empty list with the bit clear (autodetect), and
///   any typed selection — `--audio none` included — records the bit set.
///   Resuming the smuggled shape would parse the codes, then ignore them
///   and autodetect instead, silently doing neither thing the record says.
/// - A non-default `repair_mode` with `repair_mode_explicit=false` is never
///   written: the default `auto` is what an unflagged run records (bit
///   clear, no `SUMMARY repair_mode=` key), and any typed mode — `auto`
///   included — records the bit set. Resuming the smuggled shape would
///   apply the mode while suppressing the key that reports it.
/// - `audio` itself is stored as sorted canonical codes. Parseable but
///   non-canonical spellings (`"none"`, an alias, upper case, a padded
///   token, duplicates, wrong order) are not a product-written record —
///   nothing a later `fingerprint_of` reproduces — so they are refused
///   here by name instead of being silently rewritten into a different
///   record than the one that was resumed.
///
/// `plan_out_requested` needs no rule of its own: the bit records only that
/// `--plan-out` was present, which composes with every other recorded
/// field, so both values are producible beside any of them.
///
/// - `update_trusted` beside `check_only` or `purge_only` is never written:
///   `--update` conflicts with both run modes on the command line. Resuming
///   the smuggled shape would both trust files unread and report them as
///   checked (or clean them up purge-only), so it is refused naming the
///   fields rather than precedence-resolving between the two meanings.
fn validate_recorded_consistency(
    fp: &girpr_fast_resume::Fingerprint,
    repair_mode: RepairMode,
) -> Result<()> {
    if !fp.audio_explicit && !fp.audio.is_empty() {
        bail!(
            "--resume cannot use recorded audio {:?} with audio_explicit=false: a \
             recorded selection is explicit; false beside a non-empty list would \
             silently run as autodetect and ignore the recorded codes",
            fp.audio
        );
    }
    if fp.update_trusted && fp.check_only {
        bail!(
            "--resume cannot use recorded update_trusted=true with check_only=true: \
             --update conflicts with --check-only (update_trusted beside purge_only is \
             refused the same way)"
        );
    }
    if fp.update_trusted && fp.purge_only {
        bail!(
            "--resume cannot use recorded update_trusted=true with purge_only=true: \
             --update conflicts with --purge-only (update_trusted beside check_only is \
             refused the same way)"
        );
    }
    if !fp.repair_mode_explicit && repair_mode != RepairMode::Auto {
        bail!(
            "--resume cannot use recorded repair mode '{}' with \
             repair_mode_explicit=false: only the default 'auto' is recorded \
             without the explicit bit; a non-default mode recorded that way \
             would apply while suppressing its SUMMARY key",
            fp.repair_mode
        );
    }
    // Recorded spellings are untrusted stored data, so they still cross
    // through the canonical-code lookup here; the type cannot spare this
    // check, because the record itself stores plain strings.
    let canonical = fp
        .audio
        .iter()
        .all(|a| AudioCode::from_canonical_str(a).is_some());
    let sorted_unique = fp.audio.windows(2).all(|pair| pair[0] < pair[1]);
    if !canonical || !sorted_unique {
        bail!(
            "--resume cannot use recorded audio {:?}: recorded audio must be \
             sorted canonical codes, as a product-written record stores them",
            fp.audio
        );
    }
    Ok(())
}

/// Split the repeatable `--audio` values into a canonical language set.
///
/// Surrounding whitespace on a value is trimmed before it is matched (the
/// token primitive in `girpr-audio-language` deliberately leaves trimming to
/// the caller, and this is that caller), so a padded value means what it
/// looks like it means; a value that is still unknown after trimming is
/// refused by the name it was typed under. `none` is the game-only sentinel
/// and is handled separately from [`normalize_audio_lang`] so it is never
/// confused with an unknown language code: it yields the empty set, and
/// mixing it with language codes is refused.
pub fn parse_audio_selection(values: &[String]) -> Result<HashSet<AudioCode>> {
    let mut audio = HashSet::new();
    let mut saw_none = false;
    for a in values {
        if is_audio_none(a) {
            saw_none = true;
            continue;
        }
        match normalize_audio_lang(a) {
            Some(n) => {
                audio.insert(n);
            }
            None => bail!("unknown audio lang '{a}' (want zh-cn|en-us|ja-jp|ko-kr|none)"),
        }
    }
    if saw_none && !audio.is_empty() {
        bail!("--audio none cannot be mixed with language codes");
    }
    Ok(audio)
}

/// `true` for the game-only sentinel (`--audio none`, case-insensitive and
/// ignoring surrounding whitespace).
pub fn is_audio_none(s: &str) -> bool {
    s.trim().eq_ignore_ascii_case("none")
}

/// Normalize user audio input ("English(US)", "en_us", ...) to sophon matching_field.
///
/// Surrounding whitespace is trimmed first (the shared token primitive
/// leaves that to the caller). The lower + `_`→`-` step is shared with the
/// capture tool; the alias map, the `none` sentinel and the unknown-code
/// error stay local, so this tool's selection decisions do not change.
pub fn normalize_audio_lang(s: &str) -> Option<AudioCode> {
    let token = normalize_audio_token(s.trim(), CaseFold::Unicode);
    match token.as_str() {
        "zh-cn" | "chinese" => Some(AudioCode::ZH_CN),
        "en-us" | "english" | "english(us)" => Some(AudioCode::EN_US),
        "ja-jp" | "japanese" => Some(AudioCode::JA_JP),
        "ko-kr" | "korean" => Some(AudioCode::KO_KR),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    fn sel(values: &[&str]) -> Result<HashSet<AudioCode>> {
        let owned: Vec<String> = values.iter().map(|s| s.to_string()).collect();
        parse_audio_selection(&owned)
    }

    /// The argument prefix every pure CLI case shares; `extra` holds only the
    /// flags the case is about.
    fn parse(extra: &[&str]) -> Args {
        let mut argv = vec!["girpr", "--game-path", ".", "--biz", "hk4e_global"];
        argv.extend_from_slice(extra);
        Args::parse_from(argv)
    }

    #[test]
    fn audio_lang_normalizes_aliases_and_rejects_unknown() {
        assert_eq!(normalize_audio_lang("zh-cn"), Some(AudioCode::ZH_CN));
        assert_eq!(normalize_audio_lang("Chinese"), Some(AudioCode::ZH_CN));
        assert_eq!(normalize_audio_lang("chinese"), Some(AudioCode::ZH_CN));
        assert_eq!(normalize_audio_lang("en-us"), Some(AudioCode::EN_US));
        assert_eq!(normalize_audio_lang("en_us"), Some(AudioCode::EN_US));
        assert_eq!(normalize_audio_lang("English"), Some(AudioCode::EN_US));
        assert_eq!(normalize_audio_lang("English(US)"), Some(AudioCode::EN_US));
        assert_eq!(normalize_audio_lang("ja-jp"), Some(AudioCode::JA_JP));
        assert_eq!(normalize_audio_lang("Japanese"), Some(AudioCode::JA_JP));
        assert_eq!(normalize_audio_lang("ko-kr"), Some(AudioCode::KO_KR));
        assert_eq!(normalize_audio_lang("Korean"), Some(AudioCode::KO_KR));
        assert_eq!(normalize_audio_lang("fr-fr"), None);
        assert_eq!(normalize_audio_lang(""), None);
    }

    #[test]
    fn audio_none_sentinel_is_case_insensitive_and_not_a_lang() {
        assert!(is_audio_none("none"));
        assert!(is_audio_none("NONE"));
        assert!(!is_audio_none("en-us"));
        assert_eq!(normalize_audio_lang("none"), None);
    }

    #[test]
    fn selection_is_deduped_and_none_is_game_only() {
        let set = sel(&["zh-cn", "chinese", "ja-jp"]).unwrap();
        assert_eq!(set.len(), 2);
        assert!(set.contains(&AudioCode::ZH_CN) && set.contains(&AudioCode::JA_JP));

        let set = sel(&["none"]).unwrap();
        assert!(
            set.is_empty(),
            "the none sentinel selects no audio language"
        );
    }

    #[test]
    fn none_cannot_be_mixed_and_unknown_is_rejected() {
        assert!(sel(&["en-us", "none"]).is_err());
        assert!(sel(&["fr-fr"]).is_err());
    }

    /// Surrounding whitespace is trimmed before matching, so a padded
    /// value means what it looks like it means — the sentinel included.
    /// Trimming changes nothing else: a padded unknown code is still
    /// refused, a whitespace-only value is not a language, and `none`
    /// still cannot be mixed with codes once its padding is gone.
    #[test]
    fn audio_tokens_are_trimmed_before_matching() {
        for (padded, want) in [
            (" en-us", AudioCode::EN_US),
            ("en-us ", AudioCode::EN_US),
            ("\ten_us\t", AudioCode::EN_US),
            (" English(US) ", AudioCode::EN_US),
            ("  ja-jp  ", AudioCode::JA_JP),
        ] {
            assert_eq!(normalize_audio_lang(padded), Some(want), "{padded:?}");
            let set = sel(&[padded]).unwrap();
            assert_eq!(set.len(), 1, "{padded:?}");
            assert!(set.contains(&want), "{padded:?}");
        }

        for padded in [" none", "NONE ", "\tnone\n", " NoNe "] {
            assert!(is_audio_none(padded), "{padded:?}");
            let set = sel(&[padded]).unwrap();
            assert!(set.is_empty(), "{padded:?}");
        }

        assert!(sel(&[" fr-fr "]).is_err(), "a padded unknown stays unknown");
        assert!(sel(&["   "]).is_err(), "whitespace alone is not a language");
        assert_eq!(normalize_audio_lang("  "), None);
        assert!(
            sel(&[" en-us", "none "]).is_err(),
            "trimmed `none` still mixes"
        );
        let err = sel(&[" fr-fr "]).unwrap_err().to_string();
        assert!(err.contains("unknown audio lang ' fr-fr '"), "{err}");
    }

    #[test]
    fn zero_jobs_is_a_usage_error() {
        let err = parse(&["--jobs", "0"])
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--jobs must be >= 1"), "{err}");
    }

    /// Both bounds are inclusive; crossing either one names the flag and
    /// the bound it crossed, in the wording the flags have always carried.
    #[test]
    fn bounded_accepts_its_bounds_and_names_the_crossed_one() {
        assert!(bounded("--jobs", 1, 1, MAX_JOBS).is_ok());
        assert!(bounded("--jobs", MAX_JOBS, 1, MAX_JOBS).is_ok());
        assert_eq!(
            bounded("--jobs", 0, 1, MAX_JOBS).unwrap_err().to_string(),
            "--jobs must be >= 1"
        );
        assert_eq!(
            bounded("--chunk-window", MAX_CHUNK_WINDOW + 1, 1, MAX_CHUNK_WINDOW)
                .unwrap_err()
                .to_string(),
            format!("--chunk-window must be <= {MAX_CHUNK_WINDOW}")
        );
    }

    /// `--jobs` and `--io-threads` share one file window and one ceiling: the
    /// explicit value is carried unchanged, the largest accepted value reaches
    /// the window, and out-of-range values fail with the same flag-named error.
    #[test]
    fn jobs_flags_share_the_file_window_and_the_ceiling() {
        for flag in ["--jobs", "--io-threads"] {
            // Both spellings carry the same explicit file window.
            let args = parse(&[flag, "8"]);
            assert_eq!(args.jobs, Some(8), "{flag}");
            assert_eq!(args.into_ctx(&|_| None).unwrap().jobs, 8, "{flag}");

            // The largest accepted value still reaches the file window unchanged.
            let ctx = parse(&[flag, &MAX_JOBS.to_string()])
                .into_ctx(&|_| None)
                .unwrap();
            assert_eq!(ctx.jobs, MAX_JOBS, "{flag}");

            for jobs in [MAX_JOBS + 1, usize::MAX] {
                let err = parse(&[flag, &jobs.to_string()])
                    .into_ctx(&|_| None)
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains(&format!("--jobs must be <= {MAX_JOBS}")),
                    "{flag} {jobs}: {err}"
                );
            }
        }
    }

    #[test]
    fn an_oversized_file_window_warns_but_still_runs() {
        assert_eq!(excessive_jobs_warning(Some(4), 4), None);
        let warning = excessive_jobs_warning(Some(8), 4).expect("8 files on 4 CPUs warns");
        assert!(warning.contains("--jobs 8"), "{warning}");
        assert!(warning.contains("4 logical CPUs"), "{warning}");
        assert!(warning.contains("not worker threads"), "{warning}");
        // The runtime is sized from the host alone and file tasks run on the
        // blocking pool, so the file window is never bounded by the worker
        // count; the warning is about CPU oversubscription, not starvation.
        assert!(
            !warning.contains("more file tasks than workers"),
            "the warning must not claim the runtime sizes its workers to the file window: \
             {warning}"
        );

        assert_eq!(
            parse(&["--jobs", "1000"]).into_ctx(&|_| None).unwrap().jobs,
            1000
        );
    }

    #[test]
    fn the_default_file_window_does_not_warn_on_a_small_host() {
        // `available_parallelism` cannot be controlled from a unit test, so the
        // decision is pinned here: omitting `--jobs` never warns, while an
        // explicit value above the host still does.
        assert_eq!(excessive_jobs_warning(None, 1), None);
        assert_eq!(excessive_jobs_warning(None, 2), None);
        assert_eq!(
            excessive_jobs_warning(Some(DEFAULT_JOBS), DEFAULT_JOBS),
            None,
            "an explicit value equal to the host still fits"
        );
        assert!(
            excessive_jobs_warning(Some(DEFAULT_JOBS), 1).is_some(),
            "explicitly asking for 4 on a 1-CPU host still warns"
        );
    }

    #[test]
    fn the_jobs_help_is_generated_from_the_compiled_in_default_and_ceiling() {
        // Read the help clap actually registered for the flag, not the string a
        // local constructor returned: the numbers must be the ones this run
        // applies, whether they come from a literal or from an annotation.
        let command = Args::command();
        let jobs = command
            .get_arguments()
            .find(|arg| arg.get_long() == Some("jobs"))
            .expect("--jobs is a registered argument");
        let long = jobs
            .get_long_help()
            .expect("--jobs has long help")
            .to_string();
        assert!(
            long.contains(&format!("Defaults to {DEFAULT_JOBS} when omitted")),
            "{long}"
        );
        assert!(
            long.contains(&format!("values above {MAX_JOBS} are a usage error")),
            "{long}"
        );
        assert!(
            long.contains(&format!("[default: {DEFAULT_JOBS}]")),
            "the default annotation names the applied default:\n{long}"
        );
        // The help states the jobs × chunk-window product honestly: chunks
        // inside one file are not simply sequential, so the peak in-flight
        // write count is the two windows multiplied, not either one alone.
        assert!(
            long.contains("--jobs × --chunk-window"),
            "the help names the multiplied peak:\n{long}"
        );
        assert!(
            long.contains(&format!("defaults {DEFAULT_JOBS} × {CHUNK_FETCH_WINDOW}")),
            "the help names the default product:\n{long}"
        );
        assert!(
            !long.contains("chunks inside a file are sequential"),
            "the help must not claim chunks inside a file are simply sequential:\n{long}"
        );
    }

    #[test]
    fn omitted_audio_is_not_explicit_and_defaults_jobs_to_4() {
        assert_eq!(DEFAULT_JOBS, 4, "the documented default stays 4");
        let args = parse(&[]);
        assert_eq!(args.jobs, None, "the default is not an explicit value");
        let ctx = args.into_ctx(&|_| None).unwrap();
        assert!(!ctx.audio_explicit);
        assert!(ctx.audio.is_empty());
        assert_eq!(ctx.jobs, DEFAULT_JOBS);
    }

    #[test]
    fn the_repair_mode_defaults_to_auto_and_is_not_reported_as_asked_for() {
        // The default is `auto`, and the *absence* of the flag is tracked
        // separately: the `SUMMARY repair_mode=` key is emitted only when
        // the flag was passed.
        let ctx = parse(&[]).into_ctx(&|_| None).unwrap();
        assert_eq!(ctx.repair_mode, RepairMode::Auto);
        assert!(!ctx.repair_mode_explicit);
    }

    #[test]
    fn every_repair_mode_is_carried_and_marked_explicit() {
        for (flag, want) in [
            ("auto", RepairMode::Auto),
            ("inplace", RepairMode::Inplace),
            ("temp", RepairMode::Temp),
            ("discard", RepairMode::Discard),
        ] {
            let ctx = parse(&["--repair-mode", flag]).into_ctx(&|_| None).unwrap();
            assert_eq!(ctx.repair_mode, want, "{flag}");
            assert!(ctx.repair_mode_explicit, "{flag}");
            assert_eq!(ctx.repair_mode.as_str(), flag);
        }
    }

    #[test]
    fn an_unknown_repair_mode_is_rejected_by_the_parser() {
        assert!(
            Args::try_parse_from([
                "girpr",
                "--game-path",
                ".",
                "--biz",
                "hk4e_global",
                "--repair-mode",
                "sideways",
            ])
            .is_err(),
            "an unknown mode is an argument-level failure"
        );
    }

    #[test]
    fn the_mem_budget_is_none_unless_it_was_asked_for() {
        let ctx = parse(&[]).into_ctx(&|_| None).unwrap();
        assert_eq!(ctx.global_mem_budget(), None);
        assert_eq!(ctx.job_mem_budget(), None);
        assert!(!ctx.limits.is_active());

        // The pool alone is also the per-job cap (R6), so it keeps the
        // per-job cap while it gains the waiting admission.
        let ctx = parse(&["--max-global-mem-budget-bytes", "1048576"])
            .into_ctx(&|_| None)
            .unwrap();
        assert_eq!(ctx.global_mem_budget(), Some(1_048_576));
        assert_eq!(ctx.job_mem_budget(), Some(1_048_576));
        assert!(ctx.limits.is_active());

        // The visible alias names the same pool option.
        let ctx = parse(&["--max-mem-budget-bytes", "1048576"])
            .into_ctx(&|_| None)
            .unwrap();
        assert_eq!(ctx.global_mem_budget(), Some(1_048_576));
        assert_eq!(ctx.job_mem_budget(), Some(1_048_576));

        // The per-job flag alone leaves the pool unlimited.
        let ctx = parse(&["--max-job-mem-budget-bytes", "64"])
            .into_ctx(&|_| None)
            .unwrap();
        assert_eq!(ctx.global_mem_budget(), None);
        assert_eq!(ctx.job_mem_budget(), Some(64));
        assert!(ctx.limits.is_active());

        // Both: the effective cap is the smaller one.
        let ctx = parse(&[
            "--max-job-mem-budget-bytes",
            "64",
            "--max-global-mem-budget-bytes",
            "32",
        ])
        .into_ctx(&|_| None)
        .unwrap();
        assert_eq!(ctx.global_mem_budget(), Some(32));
        assert_eq!(ctx.job_mem_budget(), Some(32));
    }

    /// P3: an explicit per-job budget above the pool is clamped, and the one
    /// startup warning says so. Either flag alone never warns (nothing is
    /// clamped), and a budget that fits stays quiet.
    #[test]
    fn an_explicit_mem_budget_above_the_pool_warns() {
        assert_eq!(mem_budget_clamp_warning(None, Some(1)), None);
        assert_eq!(mem_budget_clamp_warning(Some(2), None), None);
        assert_eq!(mem_budget_clamp_warning(Some(2), Some(2)), None);
        assert_eq!(mem_budget_clamp_warning(Some(1), Some(2)), None);
        let warning = mem_budget_clamp_warning(Some(8), Some(4)).expect("8 MiB over a 4 MiB pool");
        assert!(
            warning.contains("--max-job-mem-budget-bytes 8"),
            "{warning}"
        );
        assert!(
            warning.contains("--max-global-mem-budget-bytes 4"),
            "{warning}"
        );
        assert!(warning.contains("clamped"), "{warning}");
    }

    /// The old `--max-ram-bytes` is gone, not hidden: parsing it is an
    /// unknown-argument usage error, so a script that still passes it fails
    /// loudly instead of silently losing its meaning.
    #[test]
    fn the_removed_max_ram_bytes_flag_is_an_unknown_argument() {
        let err = Args::try_parse_from([
            "girpr",
            "--game-path",
            ".",
            "--biz",
            "hk4e_global",
            "--max-ram-bytes",
            "1",
        ])
        .expect_err("--max-ram-bytes was removed");
        assert_eq!(err.kind(), ErrorKind::UnknownArgument);
    }

    /// Every flag that can change the plan, the bytes, the version claim or
    /// the exit code. `--resume` refuses all of them; `--fast-resume` accepts
    /// all of them. The values are only there to satisfy each flag's parser.
    const OUTPUT_AFFECTING_FLAGS: &[&[&str]] = &[
        &["--biz", "hk4e_cn"],
        &["--audio", "en-us"],
        &["--include", "*.blk"],
        &["--exclude", "*.tmp"],
        &["--max-files", "1"],
        &["--max-delete-bytes", "1"],
        &["--max-download-bytes", "1"],
        &["--max-write-bytes", "1"],
        &["--max-verified-download-bytes", "1"],
        &["--max-verified-write-bytes", "1"],
        &["--repair-mode", "temp"],
        &["--with-persistent"],
        &["--check-only"],
        &["--purge-only"],
        &["--dry-run"],
        &["--print-plan"],
        &["--scan"],
        &["--purge-before"],
        &["--purge-after"],
        &["--fail-fast"],
        &["--plan-out", "plan.json"],
        &["--update"],
    ];

    /// Operational inputs: none of these is a fingerprint field, so all of
    /// them remain settable alongside `--resume`.
    const ENVIRONMENTAL_FLAGS: &[&[&str]] = &[
        &["--jobs", "2"],
        &["--io-threads", "2"],
        &["--chunk-window", "2"],
        // Both RAM budgets change how a file is repaired, never what the
        // install becomes, so they are environmental like `--jobs` (P6).
        &["--max-global-mem-budget-bytes", "1"],
        &["--max-job-mem-budget-bytes", "1"],
        &["--hyp-base", "http://127.0.0.1:1"],
        &["--sophon-base", "http://127.0.0.1:1"],
        &["--output", "json"],
        &["--log-level", "debug"],
        &["--log-file-level", "trace"],
        &["--log-file", "girpr.log"],
        &["--no-log-file"],
        // The staging store path is environmental like `--plan-out`'s path:
        // never fingerprinted, never restored, settable beside `--resume`.
        &["--staging-dir", "somewhere-store"],
    ];

    fn try_resume(extra: &[&str]) -> clap::error::Result<Args> {
        let mut argv = vec!["girpr", "--game-path", ".", "--resume"];
        argv.extend_from_slice(extra);
        Args::try_parse_from(argv)
    }

    fn recorded_fingerprint() -> girpr_fast_resume::Fingerprint {
        girpr_fast_resume::Fingerprint {
            biz: "hk4e_global".to_string(),
            audio: vec!["en-us".to_string()],
            audio_explicit: true,
            include: vec!["*.blk".to_string()],
            exclude: Vec::new(),
            max_files: Some(3),
            max_delete_bytes: None,
            max_download_bytes: Some(100),
            max_write_bytes: None,
            max_verified_download_bytes: None,
            max_verified_write_bytes: None,
            repair_mode: "temp".to_string(),
            repair_mode_explicit: true,
            with_persistent: true,
            check_only: false,
            purge_only: false,
            dry_run: false,
            print_plan: false,
            scan: true,
            purge_before: false,
            purge_after: false,
            fail_fast: true,
            plan_out_requested: false,
            update_trusted: false,
            persistent_dispatch_override: false,
        }
    }

    fn seed_state(
        dir: &std::path::Path,
        fp: &girpr_fast_resume::Fingerprint,
        schema: u32,
        revision: u32,
    ) {
        use girpr_fast_resume::{StateDb, TargetIdentity};
        let target = TargetIdentity {
            biz: fp.biz.clone(),
            branch: String::new(),
            package_id: String::new(),
            latest_tag: String::new(),
            latest_build_tag: String::new(),
            diff_tags: Vec::new(),
            exe_file_name: String::new(),
            default_download_mode: String::new(),
            audio_scan_dir: String::new(),
            audio_res_dir: String::new(),
            audio_cache_dir: String::new(),
            audio: fp.audio.clone(),
            ignore: Vec::new(),
            blacklist: Vec::new(),
            deprecated_list_hash: String::new(),
            dispatch: None,
        };
        let mut db = StateDb::open_create(dir).expect("fixture state opens");
        let mut write = db.begin_write_fixture().expect("fixture write starts");
        write.put_meta_schema(schema).expect("schema row");
        write
            .put_meta_config_revision(revision)
            .expect("revision row");
        write.put_meta_fingerprint(fp).expect("fingerprint row");
        write.put_meta_target(&target).expect("target row");
        write.put_meta_session_end_ns(0).expect("session end row");
        write.commit().expect("fixture state commits");
    }

    #[test]
    fn resume_flags_default_off_and_biz_stays_required_unless_resuming() {
        let args = parse(&[]);
        assert!(!args.fast_resume);
        assert!(!args.resume);
        assert_eq!(args.biz, Some(Biz::Hk4eGlobal));
        let ctx = args.into_ctx(&|_| None).unwrap();
        assert!(!ctx.fast_resume);
        assert!(!ctx.resume);

        // Omitting `--biz` without `--resume` is a missing required argument;
        // adding `--fast-resume` does not change that.
        for extra in [&[][..], &["--fast-resume"][..]] {
            let mut argv = vec!["girpr", "--game-path", "."];
            argv.extend_from_slice(extra);
            let err = Args::try_parse_from(argv).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
        }
        // `--resume` alone supplies `--biz` from the record, so the parser
        // accepts the omission (the record itself is opened in `into_ctx`).
        assert!(try_resume(&[]).is_ok());
    }

    #[test]
    fn fast_resume_composes_with_every_output_affecting_flag() {
        // Build argv here (rather than with `parse`) because the flag list
        // includes `--biz` itself. Each flag composes with `--fast-resume`
        // on its own; the three run modes (`--check-only`, `--purge-only`,
        // `--print-plan`) exclude each other, so they are exercised one at a
        // time rather than all in a single argv.
        for flag in OUTPUT_AFFECTING_FLAGS {
            let mut argv = vec!["girpr", "--game-path", ".", "--fast-resume"];
            if flag[0] != "--biz" {
                argv.extend_from_slice(&["--biz", "hk4e_cn"]);
            }
            argv.extend_from_slice(flag);
            let args = Args::try_parse_from(&argv)
                .unwrap_or_else(|e| panic!("{flag:?} must compose with --fast-resume: {e}"));
            assert!(args.fast_resume, "{flag:?}");
            assert!(!args.resume, "{flag:?}");
            let ctx = args.into_ctx(&|_| None).unwrap();
            assert!(ctx.fast_resume, "{flag:?}");
            assert!(!ctx.resume, "{flag:?}");
        }
        // Everything except the mutually exclusive run modes still composes
        // in a single argv (`--dry-run` included, as it composes with each
        // single mode).
        let mut argv = vec!["girpr", "--game-path", ".", "--fast-resume"];
        for flag in OUTPUT_AFFECTING_FLAGS {
            if !["--check-only", "--purge-only", "--print-plan"].contains(&flag[0]) {
                argv.extend_from_slice(flag);
            }
        }
        let args = Args::try_parse_from(argv).expect("the non-mode flags compose together");
        assert!(args.fast_resume);
        assert!(!args.resume);
        let ctx = args.into_ctx(&|_| None).unwrap();
        assert!(ctx.fast_resume);
        assert!(!ctx.resume);
        assert_eq!(ctx.biz, Biz::Hk4eCn);
    }

    #[test]
    fn resume_rejects_every_output_affecting_flag() {
        assert!(
            try_resume(&[]).is_ok(),
            "omitted output flags must not be conflicts"
        );
        for flag in OUTPUT_AFFECTING_FLAGS {
            let err = try_resume(flag).expect_err(&format!("{} must conflict", flag.join(" ")));
            assert_eq!(
                err.kind(),
                ErrorKind::ArgumentConflict,
                "{}: {err}",
                flag.join(" ")
            );
        }
        // The two opt-ins conflict with each other, in both orders.
        let err = try_resume(&["--fast-resume"]).expect_err("the two modes are exclusive");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
        let err = Args::try_parse_from([
            "girpr",
            "--game-path",
            ".",
            "--biz",
            "hk4e_global",
            "--fast-resume",
            "--resume",
        ])
        .expect_err("the two modes are exclusive");
        assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn resume_accepts_every_environmental_flag() {
        for flag in ENVIRONMENTAL_FLAGS {
            assert!(
                try_resume(flag).is_ok(),
                "{} is not an output-affecting flag",
                flag.join(" ")
            );
        }
        // The install path is environmental too; it locates the record but
        // never appears in the fingerprint. A second occurrence would be a
        // clap conflict, so this case uses a bare argv instead of `try_resume`.
        assert!(Args::try_parse_from(["girpr", "--resume", "--game-path", "other"]).is_ok());
    }

    /// `--check-only`, `--purge-only` and `--print-plan` are three different
    /// operations, not three switches on one operation: combining any two
    /// must be a parse-time usage error, never a silent precedence win for
    /// whichever phase happens to run first.
    #[test]
    fn contradictory_run_modes_are_a_parse_conflict() {
        let pairs: &[&[&str]] = &[
            &["--check-only", "--purge-only"],
            &["--purge-only", "--check-only"],
            &["--check-only", "--print-plan"],
            &["--print-plan", "--check-only"],
            &["--purge-only", "--print-plan"],
            &["--print-plan", "--purge-only"],
            &["--check-only", "--purge-only", "--print-plan"],
            &["--print-plan", "--purge-only", "--check-only"],
            // `--dry-run` composing does not rescue a contradictory pair.
            &["--dry-run", "--check-only", "--purge-only"],
            &["--dry-run", "--purge-only", "--print-plan"],
            &["--dry-run", "--check-only", "--print-plan"],
        ];
        for combo in pairs {
            let mut argv = vec!["girpr", "--game-path", ".", "--biz", "hk4e_global"];
            argv.extend_from_slice(combo);
            let err = Args::try_parse_from(argv)
                .expect_err(&format!("{combo:?} are contradictory run modes"));
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{combo:?}: {err}");
            let message = err.to_string();
            assert!(
                combo.iter().any(|flag| message.contains(flag)),
                "{combo:?} must be named in the refusal: {message}"
            );
        }
    }

    #[test]
    fn each_run_mode_alone_and_dry_run_with_each_single_mode_still_parse() {
        // The mode bit each flag sets; the other two must stay clear.
        fn mode_bit(ctx: &RunCtx, mode: &str) -> bool {
            match mode {
                "--check-only" => ctx.check_only,
                "--purge-only" => ctx.purge_only,
                "--print-plan" => ctx.print_plan,
                other => panic!("not a run mode: {other}"),
            }
        }
        for mode in ["--check-only", "--purge-only", "--print-plan"] {
            let ctx = parse(&[mode]).into_ctx(&|_| None).unwrap();
            assert!(mode_bit(&ctx, mode), "{mode} alone sets its own bit");
            assert_eq!(
                [ctx.check_only, ctx.purge_only, ctx.print_plan]
                    .iter()
                    .filter(|bit| **bit)
                    .count(),
                1,
                "{mode} alone sets no other run mode"
            );
            assert!(!ctx.dry_run, "{mode} alone is not a dry run");

            // `--dry-run` genuinely composes with each single mode.
            let ctx = parse(&["--dry-run", mode]).into_ctx(&|_| None).unwrap();
            assert!(mode_bit(&ctx, mode), "--dry-run {mode} keeps the mode bit");
            assert!(ctx.dry_run, "--dry-run {mode} keeps the dry-run bit");
        }
        // No mode at all is the ordinary repair run, dry or not.
        let ctx = parse(&["--dry-run"]).into_ctx(&|_| None).unwrap();
        assert!(!ctx.check_only && !ctx.purge_only && !ctx.print_plan);
        assert!(ctx.dry_run);
    }

    #[test]
    fn help_is_a_successful_display_not_a_usage_error() {
        let err = Args::try_parse_from(["girpr", "--help"]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        assert!(
            !err.use_stderr(),
            "help is printed on stdout and exits 0, unlike a clap error"
        );
    }

    #[test]
    fn resume_builds_the_ctx_from_the_record_and_keeps_the_file() {
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "ctx");
        let fp = recorded_fingerprint();
        seed_state(
            &scratch,
            &fp,
            girpr_fast_resume::STATE_VERSION,
            girpr_fast_resume::CONFIG_REVISION,
        );
        let dir = scratch.to_string_lossy().into_owned();
        let args = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .expect("no output-affecting flags are needed");
        let ctx = args
            .into_ctx(&|_| None)
            .expect("the seeded record is compatible");
        assert!(ctx.resume);
        assert!(!ctx.fast_resume);
        assert_eq!(ctx.biz, Biz::Hk4eGlobal);
        assert!(ctx.audio.contains(&AudioCode::EN_US));
        assert!(ctx.audio_explicit);
        assert!(ctx.path_scope.is_active());
        assert_eq!(ctx.limits.files, Some(3));
        assert_eq!(ctx.limits.download_bytes, Some(100));
        assert_eq!(
            ctx.limits.global_mem_budget_bytes, None,
            "a RAM budget is environmental: the record restores none"
        );
        assert_eq!(ctx.limits.job_mem_budget_bytes, None);
        assert_eq!(ctx.repair_mode, RepairMode::Temp);
        assert!(ctx.repair_mode_explicit);
        assert!(ctx.with_persistent && ctx.scan && ctx.fail_fast);
        assert!(ctx.plan_out.is_none(), "a plan path is environmental");
        assert!(
            scratch.join(girpr_fast_resume::STATE_FILE).is_file(),
            "a successful resume never deletes the record here"
        );

        // Both RAM flags are accepted beside `--resume` and come from this
        // run's flags, exactly like `--jobs`; nothing is taken from the record.
        let args = Args::try_parse_from([
            "girpr",
            "--game-path",
            dir.as_str(),
            "--resume",
            "--max-global-mem-budget-bytes",
            "2048",
            "--max-job-mem-budget-bytes",
            "1024",
        ])
        .expect("the RAM budgets are environmental");
        let ctx = args
            .into_ctx(&|_| None)
            .expect("the seeded record is still compatible");
        assert_eq!(ctx.limits.global_mem_budget_bytes, Some(2048));
        assert_eq!(ctx.limits.job_mem_budget_bytes, Some(1024));
        assert_eq!(ctx.job_mem_budget(), Some(1024));
    }

    #[test]
    fn plan_out_requested_is_recorded_and_restored_without_the_path() {
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "plan_out");
        let mut fp = recorded_fingerprint();
        fp.plan_out_requested = true;
        seed_state(
            &scratch,
            &fp,
            girpr_fast_resume::STATE_VERSION,
            girpr_fast_resume::CONFIG_REVISION,
        );
        let dir = scratch.to_string_lossy().into_owned();
        let resumed = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .expect("resume needs no output flags")
            .into_ctx(&|_| None)
            .expect("the seeded record is compatible");
        assert!(
            resumed.plan_out_requested,
            "the presence bit comes from the record"
        );
        assert!(
            resumed.plan_out.is_none(),
            "the path is environmental and is deliberately not restored"
        );

        // The CLI path derives the same bit from the flag's presence.
        let flagged = parse(&["--plan-out", "plan.json"])
            .into_ctx(&|_| None)
            .unwrap();
        assert!(flagged.plan_out_requested);
        assert_eq!(
            flagged.plan_out,
            Some(std::path::PathBuf::from("plan.json"))
        );
    }

    #[test]
    fn a_record_with_contradictory_run_modes_is_a_usage_error_and_is_kept() {
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};

        // A record carrying two run modes at once can never come from a
        // checked command line, but a hand-built or pre-existing record
        // must not smuggle the combination past the parser: resuming it is
        // a usage error naming the modes, and the record stays on disk.
        for (first, second) in [
            ("check_only", "purge_only"),
            ("check_only", "print_plan"),
            ("purge_only", "print_plan"),
        ] {
            let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "modes");
            let mut fp = recorded_fingerprint();
            match first {
                "check_only" => fp.check_only = true,
                "purge_only" => fp.purge_only = true,
                _ => fp.print_plan = true,
            }
            match second {
                "check_only" => fp.check_only = true,
                "purge_only" => fp.purge_only = true,
                _ => fp.print_plan = true,
            }
            seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
            let dir = scratch.to_string_lossy().into_owned();
            let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
                .expect("the record itself parses")
                .into_ctx(&|_| None)
                .expect_err("contradictory recorded modes must be refused")
                .to_string();
            assert!(
                err.contains("mutually exclusive"),
                "{first}/{second}: {err}"
            );
            assert!(
                scratch.join(girpr_fast_resume::STATE_FILE).is_file(),
                "{first}/{second}: a refused record is kept for inspection"
            );
        }

        // One recorded mode, with or without `--dry-run`, still resumes.
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "modes_ok");
        let mut fp = recorded_fingerprint();
        fp.check_only = true;
        fp.dry_run = true;
        seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();
        let ctx = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .expect("the record itself parses")
            .into_ctx(&|_| None)
            .expect("a single recorded mode with --dry-run resumes");
        assert!(ctx.check_only && ctx.dry_run);
        assert!(!ctx.purge_only && !ctx.print_plan);
    }

    #[test]
    fn missing_and_incompatible_records_are_usage_errors_naming_the_reason() {
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};

        let missing = girpr_tempdir::TempDir::new("girpr_cli_resume", "missing");
        let dir = missing.to_string_lossy().into_owned();
        let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .unwrap()
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--resume cannot open"), "{err}");
        assert!(err.contains("not found"), "{err}");

        // A non-database file at the record's path is refused, not silently
        // treated as an empty session.
        let corrupt = girpr_tempdir::TempDir::new("girpr_cli_resume", "corrupt");
        std::fs::write(
            corrupt.join(girpr_fast_resume::STATE_FILE),
            b"not a database",
        )
        .expect("corrupt fixture");
        let dir = corrupt.to_string_lossy().into_owned();
        let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .unwrap()
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--resume cannot open"), "{err}");
        assert!(err.contains("magic number mismatch"), "{err}");

        let mut fp = recorded_fingerprint();
        for (schema, revision, reason) in [
            (
                STATE_VERSION + 1,
                CONFIG_REVISION,
                "unsupported resume state version",
            ),
            (
                STATE_VERSION,
                CONFIG_REVISION + 1,
                "resume state config revision",
            ),
        ] {
            let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", reason);
            seed_state(&scratch, &fp, schema, revision);
            let dir = scratch.to_string_lossy().into_owned();
            let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
                .unwrap()
                .into_ctx(&|_| None)
                .unwrap_err()
                .to_string();
            assert!(err.contains(reason), "{err}");
            assert!(scratch.join(girpr_fast_resume::STATE_FILE).is_file());
        }

        // Unsupported recorded values are refused too, and say which one.
        fp.biz = "unknown_channel".to_string();
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "biz");
        seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();
        let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .unwrap()
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("recorded biz 'unknown_channel'"), "{err}");
    }

    /// A resume record that cannot be opened for I/O reasons — a sidecar
    /// held by another open, or one that cannot be created — is an
    /// environment failure carrying the write class, while a missing
    /// record stays the documented usage error. The message naming the
    /// operation survives either way, and the record is kept.
    #[test]
    fn resume_record_io_failures_are_write_class_and_missing_stays_usage() {
        use crate::config::{RunExit, RunFailure};
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION, StateDb};

        let recovered = |dir: &std::path::Path| {
            let dir = dir.to_string_lossy().into_owned();
            Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
                .unwrap()
                .into_ctx(&|_| None)
                .expect_err("the record cannot be loaded")
        };

        // Missing: documented usage, recovered as such.
        let missing = girpr_tempdir::TempDir::new("girpr_cli_resume", "io_missing");
        let failure = RunFailure::from_context_error(recovered(missing.as_ref()));
        assert_eq!(failure.exit_code, RunExit::Usage);
        assert!(
            format!("{failure:#}").contains("--resume cannot open"),
            "{failure:#}"
        );

        let fp = recorded_fingerprint();

        // Busy: another open holds the sidecar exclusively.
        let busy = girpr_tempdir::TempDir::new("girpr_cli_resume", "io_busy");
        seed_state(busy.as_ref(), &fp, STATE_VERSION, CONFIG_REVISION);
        let held = StateDb::open_create(busy.as_ref()).unwrap();
        let failure = RunFailure::from_context_error(recovered(busy.as_ref()));
        assert_eq!(failure.exit_code, RunExit::Write);
        assert!(
            format!("{failure:#}").contains("--resume cannot open"),
            "{failure:#}"
        );
        drop(held);
        assert!(busy.join(girpr_fast_resume::STATE_FILE).is_file());

        // I/O: a directory stands where the sidecar lock file belongs, so
        // opening it fails before the database is even read.
        let io = girpr_tempdir::TempDir::new("girpr_cli_resume", "io_sidecar");
        seed_state(io.as_ref(), &fp, STATE_VERSION, CONFIG_REVISION);
        let sidecar =
            girpr_fast_resume::lock_sidecar_path(&girpr_fast_resume::state_path(io.as_ref()));
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        let failure = RunFailure::from_context_error(recovered(io.as_ref()));
        assert_eq!(failure.exit_code, RunExit::Write);
        assert!(
            format!("{failure:#}").contains("--resume cannot open"),
            "{failure:#}"
        );
        assert!(io.join(girpr_fast_resume::STATE_FILE).is_file());
    }

    #[test]
    fn resume_still_runs_the_normal_validation() {
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};

        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "validation");
        let fp = recorded_fingerprint();
        seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();

        // Environmental validation is unchanged even though the config came
        // from the record.
        let err = Args::try_parse_from([
            "girpr",
            "--game-path",
            dir.as_str(),
            "--resume",
            "--jobs",
            "0",
        ])
        .unwrap()
        .into_ctx(&|_| None)
        .unwrap_err()
        .to_string();
        assert!(err.contains("--jobs must be >= 1"), "{err}");

        // Recorded audio and globs go through the same parsers as typed input.
        let mut bad_audio = recorded_fingerprint();
        bad_audio.audio = vec!["fr-fr".to_string()];
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "audio");
        seed_state(&scratch, &bad_audio, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();
        let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .unwrap()
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown audio lang"), "{err}");

        let mut bad_scope = recorded_fingerprint();
        bad_scope.include = vec!["[".to_string()];
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "scope");
        seed_state(&scratch, &bad_scope, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();
        let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .unwrap()
            .into_ctx(&|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("bad glob '['"), "{err}");
        assert!(scratch.join(girpr_fast_resume::STATE_FILE).is_file());
    }

    /// Resume a record seeded from `fp` in a fresh scratch install.
    fn resume_from(fp: &girpr_fast_resume::Fingerprint) -> Result<RunCtx> {
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};
        let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "consistency");
        seed_state(&scratch, fp, STATE_VERSION, CONFIG_REVISION);
        let dir = scratch.to_string_lossy().into_owned();
        Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
            .expect("the record itself parses")
            .into_ctx(&|_| None)
    }

    /// A hand-built record can pair a value with the explicitness bit that
    /// denies it in ways no checked command line produces: a selection
    /// recorded as not explicit would be parsed and then ignored in favour
    /// of autodetect, and a non-default repair mode recorded as not
    /// explicit would apply while suppressing the `SUMMARY` key that
    /// reports it. Both are usage errors naming the pair, and the refused
    /// record stays on disk for inspection — the same discipline as
    /// contradictory recorded run modes.
    #[test]
    fn inconsistent_recorded_explicit_bits_are_usage_errors() {
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};

        let mut cases: Vec<(&str, girpr_fast_resume::Fingerprint, Vec<&str>)> = Vec::new();

        let mut fp = recorded_fingerprint();
        fp.audio = vec!["en-us".to_string()];
        fp.audio_explicit = false;
        cases.push((
            "selection recorded as not explicit",
            fp,
            vec!["recorded audio", "audio_explicit=false", "autodetect"],
        ));

        for mode in ["temp", "inplace", "discard"] {
            let mut fp = recorded_fingerprint();
            fp.repair_mode = mode.to_string();
            fp.repair_mode_explicit = false;
            cases.push((
                "non-default mode recorded as not explicit",
                fp,
                vec!["recorded repair mode", mode, "repair_mode_explicit=false"],
            ));
        }

        // Parseable, but not the sorted canonical form a product-written
        // record stores: each would be silently rewritten into a different
        // fingerprint than the one that was resumed.
        for audio in [
            vec!["none".to_string()],
            vec!["english".to_string()],
            vec!["EN-US".to_string()],
            vec![" en-us".to_string()],
            vec!["en-us".to_string(), "en-us".to_string()],
            vec!["ja-jp".to_string(), "en-us".to_string()],
        ] {
            let mut fp = recorded_fingerprint();
            fp.audio_explicit = true;
            fp.audio = audio;
            cases.push((
                "non-canonical recorded audio",
                fp,
                vec!["recorded audio", "canonical"],
            ));
        }

        for (label, fp, wants) in cases {
            let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "inconsistent");
            seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
            let dir = scratch.to_string_lossy().into_owned();
            let err = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
                .expect("the record itself parses")
                .into_ctx(&|_| None)
                .expect_err(&format!("{label} must be refused"))
                .to_string();
            for want in wants {
                assert!(err.contains(want), "{label}: expected {want:?} in {err}");
            }
            assert!(
                scratch.join(girpr_fast_resume::STATE_FILE).is_file(),
                "{label}: a refused record is kept for inspection"
            );
        }
    }

    /// A recorded repair mode is a known value or the record is refused by
    /// name — exact lowercase spellings only, the same case rule the typed
    /// flag applies through its value enum.
    #[test]
    fn an_unknown_recorded_repair_mode_is_a_usage_error() {
        for mode in ["sideways", "TEMP", "", "temp "] {
            let mut fp = recorded_fingerprint();
            fp.repair_mode = mode.to_string();
            fp.repair_mode_explicit = true;
            let err = resume_from(&fp)
                .expect_err(&format!("recorded mode {mode:?} must be refused"))
                .to_string();
            assert!(
                err.contains(&format!("recorded repair mode '{mode}'")),
                "{mode:?}: {err}"
            );
        }
    }

    /// Every explicitness pairing a checked command line can produce is
    /// accepted with the meaning it was written with: no `--audio`
    /// (empty, bit clear) is autodetect, `--audio none` (empty, bit set)
    /// is explicit game-only, a selection is explicit, an unflagged
    /// `--repair-mode` is the default with the bit clear, and a typed
    /// `--repair-mode auto` is the default with the bit set.
    #[test]
    fn every_producible_explicitness_pairing_resumes() {
        let mut fp = recorded_fingerprint();
        fp.audio = Vec::new();
        fp.audio_explicit = false;
        let ctx = resume_from(&fp).expect("autodetect resumes");
        assert!(!ctx.audio_explicit && ctx.audio.is_empty());

        let mut fp = recorded_fingerprint();
        fp.audio = Vec::new();
        fp.audio_explicit = true;
        let ctx = resume_from(&fp).expect("explicit game-only resumes");
        assert!(ctx.audio_explicit && ctx.audio.is_empty());

        let mut fp = recorded_fingerprint();
        fp.audio = vec!["en-us".to_string(), "ja-jp".to_string()];
        fp.audio_explicit = true;
        let ctx = resume_from(&fp).expect("an explicit selection resumes");
        assert!(ctx.audio_explicit);
        assert_eq!(ctx.audio.len(), 2);
        assert!(ctx.audio.contains(&AudioCode::EN_US) && ctx.audio.contains(&AudioCode::JA_JP));

        for (mode, explicit, want) in [
            ("auto", false, RepairMode::Auto),
            ("auto", true, RepairMode::Auto),
            ("inplace", true, RepairMode::Inplace),
            ("temp", true, RepairMode::Temp),
            ("discard", true, RepairMode::Discard),
        ] {
            let mut fp = recorded_fingerprint();
            fp.repair_mode = mode.to_string();
            fp.repair_mode_explicit = explicit;
            let ctx = resume_from(&fp).unwrap_or_else(|e| panic!("{mode}/{explicit}: {e}"));
            assert_eq!(ctx.repair_mode, want, "{mode}/{explicit}");
            assert_eq!(ctx.repair_mode_explicit, explicit, "{mode}/{explicit}");
        }
    }

    /// A record written from a checked command line resumes unchanged:
    /// `fingerprint_of` of the resumed config is the record that was
    /// seeded, field for field — `plan_out_requested` included, whose
    /// path is the one thing deliberately not restored. This is the
    /// round-trip `prepare` re-validates, so every pairing above is
    /// exercised here in the form the product actually writes.
    #[test]
    fn product_written_records_round_trip_through_resume_unchanged() {
        use crate::repair::session::fingerprint_of;
        use girpr_fast_resume::{CONFIG_REVISION, STATE_VERSION};

        let cases: &[&[&str]] = &[
            &[],
            &["--update"],
            &["--audio", "none"],
            &["--audio", "ja-jp", "--audio", "en-us"],
            &["--repair-mode", "auto"],
            &["--repair-mode", "temp"],
            &["--plan-out", "plan.json"],
            &[
                "--audio",
                "en-us",
                "--repair-mode",
                "discard",
                "--include",
                "./game/*.dat",
                "--exclude",
                "game//skip.dat",
                "--plan-out",
                "plan.json",
            ],
        ];
        for extra in cases {
            let typed = parse(extra).into_ctx(&|_| None).unwrap();
            let fp = fingerprint_of(&typed);
            let scratch = girpr_tempdir::TempDir::new("girpr_cli_resume", "roundtrip");
            seed_state(&scratch, &fp, STATE_VERSION, CONFIG_REVISION);
            let dir = scratch.to_string_lossy().into_owned();
            let resumed = Args::try_parse_from(["girpr", "--game-path", dir.as_str(), "--resume"])
                .expect("resume needs no output flags")
                .into_ctx(&|_| None)
                .unwrap_or_else(|e| panic!("{extra:?} must resume: {e}"));
            assert_eq!(fingerprint_of(&resumed), fp, "{extra:?}");
            assert!(
                scratch.join(girpr_fast_resume::STATE_FILE).is_file(),
                "{extra:?}: a successful resume keeps the record"
            );
        }
    }

    /// An empty `--game-path` joins every relative read onto the current
    /// directory (`Path::new("").join(x) == x`), so an unset script variable
    /// would aim a repair at wherever the process happens to run. It is a
    /// usage error — at the clap layer for a truly empty argv value, and in
    /// `into_ctx` for a whitespace-only value (which clap accepts as a path
    /// of spaces) and for a hand-built `Args`. Spelling `.` explicitly stays
    /// the way to name the current directory.
    #[test]
    fn empty_and_whitespace_game_paths_are_usage_errors() {
        for value in ["", "   ", "\t "] {
            match Args::try_parse_from(["girpr", "--game-path", value, "--biz", "hk4e_global"]) {
                Err(_) => {} // clap refuses the truly empty value itself
                Ok(args) => {
                    let err = args
                        .into_ctx(&|_| None)
                        .expect_err("whitespace-only path is refused");
                    assert!(
                        err.to_string().contains("--game-path must not be empty"),
                        "{value:?}: {err}"
                    );
                }
            }
        }
        for value in ["", "   "] {
            let mut args = parse(&[]);
            args.game_path = PathBuf::from(value);
            let err = args
                .into_ctx(&|_| None)
                .expect_err("a hand-built empty path is refused");
            assert!(
                err.to_string().contains("--game-path must not be empty"),
                "{value:?}: {err}"
            );
        }
        let ctx = parse(&[]).into_ctx(&|_| None).expect("'.' stays valid");
        assert_eq!(ctx.game_dir, PathBuf::from("."));
    }

    /// A mistyped endpoint base must be refused here, naming the flag that
    /// carried it — including an empty value from an unset script variable,
    /// which must not silently win over the env var or fall through to
    /// production. A valid loopback base (the shape every offline test uses)
    /// is carried trimmed.
    #[test]
    fn invalid_endpoint_base_flags_are_usage_errors_naming_the_flag() {
        for flag in ["--hyp-base", "--sophon-base"] {
            for value in [
                "",
                "   ",
                "not-a-url",
                "127.0.0.1:9",
                "ftp://host/x",
                "http://",
            ] {
                let err = parse(&[flag, value])
                    .into_ctx(&|_| None)
                    .expect_err(&format!("{flag} {value:?} must be refused"))
                    .to_string();
                assert!(err.contains(flag), "{flag} {value:?}: {err}");
            }
            let ctx = parse(&[flag, " http://127.0.0.1:9/hyp "])
                .into_ctx(&|_| None)
                .expect("a valid loopback base");
            let stored = if flag == "--hyp-base" {
                ctx.endpoints.hyp_base_override.as_deref()
            } else {
                ctx.endpoints.sophon_base_override.as_deref()
            };
            assert_eq!(stored, Some("http://127.0.0.1:9/hyp"), "{flag}");
        }
    }

    /// The supplied env values are the env half of the endpoint resolution:
    /// with no flags they are validated, trimmed and carried on the context
    /// for `api_bases` to resolve below any flag; a present flag means the
    /// source is not asked about that endpoint at all.
    #[test]
    fn supplied_env_values_resolve_below_flags_and_are_asked_once_each() {
        use std::cell::Cell;
        use std::ffi::OsString;

        let asked = Cell::new(0usize);
        let source = |name: &str| {
            asked.set(asked.get() + 1);
            match name {
                "GIRPR_HYP_BASE" => Some(OsString::from(" http://127.0.0.1:9/hyp ")),
                "GIRPR_SOPHON_BASE" => Some(OsString::from("https://example.com/sophon")),
                _ => None,
            }
        };

        let ctx = parse(&[])
            .into_ctx(&source)
            .expect("valid supplied env values");
        assert_eq!(asked.get(), 2, "one lookup per endpoint, at construction");
        assert_eq!(ctx.endpoints.hyp_base_override, None);
        assert_eq!(ctx.endpoints.sophon_base_override, None);
        assert_eq!(
            ctx.endpoints.hyp_base_env_override.as_deref(),
            Some("http://127.0.0.1:9/hyp"),
            "the supplied env value is carried trimmed"
        );
        assert_eq!(
            ctx.endpoints.sophon_base_env_override.as_deref(),
            Some("https://example.com/sophon")
        );
        let bases = ctx.api_bases().expect("the supplied env values resolve");
        assert_eq!(bases.hyp.as_deref(), Some("http://127.0.0.1:9/hyp"));
        assert_eq!(bases.sophon.as_deref(), Some("https://example.com/sophon"));

        asked.set(0);
        let flagged = parse(&[
            "--hyp-base",
            "http://127.0.0.1:9/flagged-hyp",
            "--sophon-base",
            "http://127.0.0.1:9/flagged-sophon",
        ])
        .into_ctx(&source)
        .expect("valid flags");
        assert_eq!(asked.get(), 0, "present flags are not asked about the env");
        assert_eq!(flagged.endpoints.hyp_base_env_override, None);
        assert_eq!(flagged.endpoints.sophon_base_env_override, None);
        let bases = flagged.api_bases().expect("the flags resolve");
        assert_eq!(bases.hyp.as_deref(), Some("http://127.0.0.1:9/flagged-hyp"));
        assert_eq!(
            bases.sophon.as_deref(),
            Some("http://127.0.0.1:9/flagged-sophon")
        );
    }

    /// A present-but-invalid supplied env value is a usage error naming the
    /// variable — never production, and never a fall-through — while the
    /// same value beside a valid flag for that endpoint is not consulted.
    #[test]
    fn supplied_invalid_env_values_are_usage_errors_naming_the_variable() {
        use std::ffi::OsString;

        for (var, value) in [
            ("GIRPR_HYP_BASE", "garbage"),
            ("GIRPR_HYP_BASE", ""),
            ("GIRPR_SOPHON_BASE", "   "),
            ("GIRPR_SOPHON_BASE", "ftp://host/x"),
        ] {
            let source = |name: &str| (name == var).then(|| OsString::from(value));
            let err = parse(&[])
                .into_ctx(&source)
                .expect_err(&format!("{var}={value:?} must be refused"))
                .to_string();
            assert!(err.contains(var), "{var}={value:?}: {err}");

            let flag = if var == "GIRPR_HYP_BASE" {
                "--hyp-base"
            } else {
                "--sophon-base"
            };
            let ctx = parse(&[flag, "http://127.0.0.1:9/hyp"])
                .into_ctx(&source)
                .expect("a valid flag beside an invalid env value is not refused for it");
            let bases = ctx.api_bases().expect("the flagged endpoint resolves");
            let resolved = if var == "GIRPR_HYP_BASE" {
                bases.hyp
            } else {
                bases.sophon
            };
            assert_eq!(resolved.as_deref(), Some("http://127.0.0.1:9/hyp"), "{var}");
        }
    }

    /// A present-but-non-UTF-8 supplied env value is a usage error naming
    /// the variable; it must not silently become production.
    #[cfg(any(windows, unix))]
    #[test]
    fn a_non_utf8_supplied_env_value_is_a_usage_error_naming_the_variable() {
        #[cfg(windows)]
        let bad: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xD800]);
        #[cfg(unix)]
        let bad: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xFF]);

        let source = |name: &str| (name == "GIRPR_HYP_BASE").then(|| bad.clone());
        let err = parse(&[])
            .into_ctx(&source)
            .expect_err("a non-UTF-8 supplied env value must be refused")
            .to_string();
        assert!(err.contains("GIRPR_HYP_BASE"), "{err}");
        assert!(err.contains("not valid UTF-8"), "{err}");
    }

    /// The staging surface resolves into the context: the store path is
    /// carried as spelled, `stage_only` is its own bit, the target defaults
    /// to `main` and `--predownload` selects `Predownload`, and `--update`
    /// sets `update_trusted`. None of these is set by an unflagged run.
    #[test]
    fn staging_and_update_flags_resolve_into_the_ctx() {
        let plain = parse(&[]).into_ctx(&|_| None).unwrap();
        assert_eq!(plain.staging_dir, None);
        assert!(!plain.stage_only);
        assert_eq!(plain.stage_target, StageTarget::Main);
        assert!(!plain.update_trusted);

        let staged = parse(&["--staging-dir", "store", "--stage-only"])
            .into_ctx(&|_| None)
            .unwrap();
        assert_eq!(staged.staging_dir, Some(PathBuf::from("store")));
        assert!(staged.stage_only);
        assert_eq!(staged.stage_target, StageTarget::Main);

        let pre = parse(&[
            "--staging-dir",
            "store",
            "--stage-only",
            "--predownload",
            "--update",
        ])
        .into_ctx(&|_| None)
        .unwrap();
        assert_eq!(pre.stage_target, StageTarget::Predownload);
        assert!(pre.update_trusted);
    }

    /// The parse-level half of the staging/update conflicts: every refused
    /// combination is a clap conflict (or a missing requirement), never a
    /// silently precedence-resolved run.
    #[test]
    fn staging_and_update_conflicts_are_parse_errors() {
        let cases: &[&[&str]] = &[
            // `--predownload` selects a stage-only target; without
            // `--stage-only` there is no target to select.
            &["--predownload"],
            &["--predownload", "--staging-dir", "store"],
            // `--stage-only` is a run mode of its own.
            &["--stage-only", "--staging-dir", "store", "--check-only"],
            &["--check-only", "--stage-only", "--staging-dir", "store"],
            &["--stage-only", "--staging-dir", "store", "--purge-only"],
            &["--stage-only", "--staging-dir", "store", "--purge-before"],
            &["--stage-only", "--staging-dir", "store", "--purge-after"],
            &[
                "--stage-only",
                "--staging-dir",
                "store",
                "--with-persistent",
            ],
            &["--stage-only", "--staging-dir", "store", "--fast-resume"],
            // `--update` trusts what `--check-only` must read and
            // `--purge-only` must not repair.
            &["--update", "--check-only"],
            &["--update", "--purge-only"],
            &["--purge-only", "--update"],
        ];
        for combo in cases {
            let mut argv = vec!["girpr", "--game-path", ".", "--biz", "hk4e_global"];
            argv.extend_from_slice(combo);
            let err = Args::try_parse_from(argv)
                .expect_err(&format!("{combo:?} must be refused at parse time"));
            assert!(
                matches!(
                    err.kind(),
                    ErrorKind::ArgumentConflict | ErrorKind::MissingRequiredArgument
                ),
                "{combo:?}: {err}"
            );
        }
        // `--stage-only` with `--resume`, both orders: resume is refused
        // through the stage-only conflict list.
        for combo in [
            &["--resume", "--stage-only", "--staging-dir", "store"][..],
            &["--stage-only", "--staging-dir", "store", "--resume"][..],
        ] {
            let mut argv = vec!["girpr", "--game-path", "."];
            argv.extend_from_slice(combo);
            let err = Args::try_parse_from(argv)
                .expect_err(&format!("{combo:?} must conflict with --resume"));
            assert_eq!(err.kind(), ErrorKind::ArgumentConflict, "{combo:?}: {err}");
        }
    }

    /// The config-level half: spelled requirements and hand-built `Args`
    /// (which never crossed clap) are refused in `into_ctx` naming the flag.
    #[test]
    fn staging_and_update_requirements_are_usage_errors_in_into_ctx() {
        // `--stage-only` without a store is the mode's whole point missing.
        let err = parse(&["--stage-only"])
            .into_ctx(&|_| None)
            .expect_err("stage-only without a staging dir is refused")
            .to_string();
        assert!(err.contains("--stage-only requires --staging-dir"), "{err}");

        // A whitespace-only store path is refused like `--game-path`'s.
        for value in ["", "   ", "\t "] {
            match Args::try_parse_from([
                "girpr",
                "--game-path",
                ".",
                "--biz",
                "hk4e_global",
                "--staging-dir",
                value,
            ]) {
                Err(_) => {} // clap refuses the truly empty value itself
                Ok(args) => {
                    let err = args
                        .into_ctx(&|_| None)
                        .expect_err("--staging-dir whitespace is refused")
                        .to_string();
                    assert!(err.contains("--staging-dir"), "{value:?}: {err}");
                }
            }
            let mut args = parse(&[]);
            args.staging_dir = Some(PathBuf::from(value));
            let err = args
                .into_ctx(&|_| None)
                .expect_err("a hand-built empty staging dir is refused")
                .to_string();
            assert!(err.contains("--staging-dir"), "{value:?}: {err}");
        }

        // Hand-built `--predownload` without `--stage-only`.
        let mut args = parse(&[]);
        args.predownload = true;
        let err = args
            .into_ctx(&|_| None)
            .expect_err("predownload without stage-only is refused")
            .to_string();
        assert!(err.contains("--predownload requires --stage-only"), "{err}");

        // Hand-built `--update` beside a conflicting run mode.
        for mode in ["check_only", "purge_only"] {
            let mut args = parse(&["--update"]);
            match mode {
                "check_only" => args.check_only = true,
                _ => args.purge_only = true,
            }
            let err = args
                .into_ctx(&|_| None)
                .expect_err(&format!("--update with {mode} is refused"))
                .to_string();
            assert!(err.contains("--update"), "{mode}: {err}");
            assert!(
                err.contains("--check-only") || err.contains("--purge-only"),
                "{mode}: {err}"
            );
        }

        // Hand-built `--stage-only` beside a conflicting flag names it.
        let mut args = parse(&["--stage-only", "--staging-dir", "store"]);
        args.with_persistent = true;
        let err = args
            .into_ctx(&|_| None)
            .expect_err("stage-only with persistent is refused")
            .to_string();
        assert!(err.contains("--stage-only"), "{err}");
        assert!(err.contains("--with-persistent"), "{err}");
    }

    /// A hand-built recorded fingerprint carrying `update_trusted` beside a
    /// conflicting run mode can never come from a checked command line, so
    /// resuming it is a usage error naming the fields — the recorded half
    /// of the `--update` conflicts, checked where the other recorded
    /// consistencies are. The refused record stays on disk.
    #[test]
    fn a_recorded_update_trusted_beside_a_run_mode_is_a_usage_error() {
        for mode in ["check_only", "purge_only"] {
            let mut fp = recorded_fingerprint();
            fp.update_trusted = true;
            match mode {
                "check_only" => fp.check_only = true,
                _ => fp.purge_only = true,
            }
            let err = resume_from(&fp)
                .expect_err(&format!("recorded update_trusted with {mode} is refused"))
                .to_string();
            assert!(err.contains("update_trusted"), "{mode}: {err}");
            assert!(err.contains(mode), "{mode}: {err}");
        }

        // `update_trusted` alone resumes, and the bit is restored.
        let mut fp = recorded_fingerprint();
        fp.update_trusted = true;
        let ctx = resume_from(&fp).expect("a recorded update resumes");
        assert!(ctx.update_trusted);
    }
}
