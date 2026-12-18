//! Validated per-run configuration, and the typed failure that carries the
//! process exit code.
//!
//! The CLI hands over raw strings ([`crate::cli::Args`]); [`RunCtx`] is the
//! checked form every layer below works with — audio already normalized to
//! canonical codes, `jobs >= 1` already enforced. Nothing downstream re-parses
//! user input.
//!
//! [`RunFailure`] is the single error type [`crate::repair::run`] returns, so
//! the exit-code contract in `docs/girpr/machine-contracts.md` / `docs/girpr/repair-chunk-spec.md`, Inputs / outputs, is enforced at the raise
//! site instead of a blanket `2`.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::Biz;
use crate::repair::persistent::DispatchOverride;
use crate::repair::scope::Limits;
use crate::report::OutputFormat;
use crate::retry::BackoffPolicy;
use girpr_audio_language::AudioCode;
use girpr_cli::define_exit_table;
use girpr_repair_plan::PathScope;
use girpr_repair_policy::RepairMode;

// The table is generated from one list by the shared exit-table mechanism:
// it owns the enum/`ALL`/code/pin pattern, while the codes, meanings and
// helper methods here are this binary's own contract (gircap has its own).
define_exit_table! {
    /// The documented process exit codes.
    ///
    /// The numbers are the automation contract: a run's final `SUMMARY` carries
    /// one, and a fatal failure carries one through [`RunFailure`]. Named
    /// variants keep the choice at each return site explicit. Converting a
    /// variant to the process status happens at the boundary in `main`; the
    /// `SUMMARY` and the fatal log line call [`RunExit::code`] only to describe
    /// the run.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RunExit {
        /// The run did everything it was asked to do.
        Success = 0,
        /// The request or the configuration is wrong.
        Usage = 1,
        /// Metadata, manifest, or network failure.
        Metadata = 2,
        /// A write or verification failure, or an environment failure that
        /// is neither a bad request nor a metadata/network failure (the
        /// async runtime could not start, or the resume record could not
        /// be opened, read or written for I/O reasons).
        Write = 3,
        /// `--check-only` found damage.
        CheckFailed = 4,
        /// A requested ceiling bound the run.
        Limit = 5,
    }
    ALL
    /// Every documented exit status, in numeric order.
    ///
    /// Generated from the same list as the variants, so the list and
    /// the enum cannot drift apart. Crate-internal: only the
    /// compile-time check and the unit tests read it. The binary
    /// target is a separate crate, so its test cannot see this and
    /// names the statuses itself; that duplication is deliberate,
    /// since removing it would mean publishing the list for one test.
    /// A new variant still fails the binary's wildcard-free match.
    pub(crate),
    CODE
    /// The numeric status the process returns.
    ///
    /// `SUMMARY` and the fatal log line take this as an `i32`; the process
    /// boundary takes [`RunExit::process_status`] instead.
    ;
}

impl RunExit {
    /// The byte a process exit status carries.
    ///
    /// Infallible: `#[repr(u8)]` makes every discriminant fit, so no runtime
    /// range check is needed at the boundary.
    pub const fn process_status(self) -> u8 {
        self as u8
    }
}

impl From<RunFailure> for RunExit {
    fn from(failure: RunFailure) -> Self {
        failure.exit_code
    }
}

/// Typed failure carrying the process exit code.
#[derive(Debug)]
pub struct RunFailure {
    pub exit_code: RunExit,
    pub source: anyhow::Error,
}

impl RunFailure {
    pub fn usage(e: impl Into<anyhow::Error>) -> Self {
        Self {
            exit_code: RunExit::Usage,
            source: e.into(),
        }
    }
    pub fn metadata(e: impl Into<anyhow::Error>) -> Self {
        Self {
            exit_code: RunExit::Metadata,
            source: e.into(),
        }
    }
    pub fn write(e: impl Into<anyhow::Error>) -> Self {
        Self {
            exit_code: RunExit::Write,
            source: e.into(),
        }
    }

    /// Recover the typed failure a context-building error carries, if any.
    ///
    /// `Args::into_ctx` reports through `anyhow` because nearly every
    /// failure there is a usage error, but the `--resume` record load can
    /// fail for I/O reasons that are not the caller's fault; that one arm
    /// is raised as a typed `RunFailure` inside the `anyhow` error so its
    /// class survives to the process boundary. An error carrying no typed
    /// failure is a usage error, which is what every other arm is.
    pub fn from_context_error(e: anyhow::Error) -> Self {
        match e.downcast::<Self>() {
            Ok(failure) => failure,
            Err(e) => Self::usage(e),
        }
    }
}

impl std::fmt::Display for RunFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.source)
    }
}
impl std::error::Error for RunFailure {}

/// The four endpoint override spellings one run carries: for each API
/// (HYP, Sophon), the explicit flag slot and the supplied-environment slot.
///
/// A `Some` flag slot wins over its env slot, which wins over production;
/// [`RunCtx::api_bases`] re-validates whichever slot wins on every call,
/// because the fields are `pub` and tests mutate them after construction.
/// Grouped so a caller setting a mock server's bases names the concern,
/// not four loose strings.
#[derive(Debug, Default)]
pub struct EndpointOverrides {
    /// `--hyp-base` when passed, already validated and trimmed by
    /// `Args::into_ctx`; a hand-built context may put any spelling here,
    /// and `api_bases` refuses an invalid one.
    pub hyp_base_override: Option<String>,
    /// `--sophon-base` when passed; same discipline as `hyp_base_override`.
    pub sophon_base_override: Option<String>,
    /// The `GIRPR_HYP_BASE` value supplied to `Args::into_ctx`, already
    /// validated and trimmed there. `None` = the variable was unset in the
    /// supplied source, or a flag override is present (the source is not
    /// consulted then). Storing the resolved value here is what lets
    /// [`RunCtx::api_bases`] resolve flag > env > production without
    /// reading the process environment again: a hand-built context
    /// carries exactly the env values its caller supplied, and none from
    /// the ambient shell.
    pub hyp_base_env_override: Option<String>,
    /// The `GIRPR_SOPHON_BASE` value supplied to `Args::into_ctx`; same
    /// discipline as `hyp_base_env_override`.
    pub sophon_base_env_override: Option<String>,
}

/// Which package a `--stage-only` run stages chunks from.
///
/// `Main` (the default) stages the live `main` package. `Predownload` stages
/// the branch's `pre_download` package instead; it is stage-only-scoped
/// (selected by `--predownload`, which requires `--stage-only`) and is never
/// fingerprinted or restored under `--resume`, because every run that can
/// select it conflicts with both resume modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageTarget {
    #[default]
    Main,
    Predownload,
}

/// Everything one `girpr` run needs, already validated.
#[derive(Debug)]
pub struct RunCtx {
    pub game_dir: PathBuf,
    pub biz: Biz,
    /// Effective audio selection, already normalized to canonical codes
    /// (`zh-cn` / `en-us` / `ja-jp` / `ko-kr`); empty means game-only.
    pub audio: HashSet<AudioCode>,
    /// `true` when `--audio` was passed (including `--audio none` = explicit
    /// game-only empty set). `false` (flag omitted) means autodetect: keep the
    /// scan file, else default `en-us` for automation.
    pub audio_explicit: bool,
    /// Compiled `--include` / `--exclude` globs. The patterns are
    /// compiled once, in [`crate::cli::Args::into_ctx`], so a `RunCtx` that
    /// exists at all has a valid scope — a bad glob was already exit `1`. An
    /// *open* scope admits every path, which makes every `is_active()` gate
    /// downstream a no-op, so an unflagged run is unaffected.
    pub path_scope: PathScope,
    /// Manually requested resource ceilings. All `None` in an
    /// unflagged run, which is what makes every refusal a no-op and keeps
    /// `SUMMARY limited=1` absent.
    pub limits: Limits,
    /// `--repair-mode`: how each file is repaired. `Auto` when the flag was
    /// not passed.
    pub repair_mode: RepairMode,
    /// `true` when `--repair-mode` was passed. The `SUMMARY repair_mode=`
    /// key is emitted only when it was — the same discipline every other
    /// conditional key follows, so an unflagged run's line stays
    /// byte-identical.
    pub repair_mode_explicit: bool,
    /// Concurrent **files**; guaranteed `>= 1`. A staged disjoint layout
    /// overlaps up to `chunk_window` chunk writes inside one file, so peak
    /// in-flight writes can reach `jobs × chunk_window`; ordered and temp
    /// layouts stay sequential inside a file. This is a file-task window, not
    /// the runtime's worker-thread count; `--jobs` is the primary spelling and
    /// `--io-threads` is a deprecated alias.
    pub jobs: usize,
    /// `--chunk-window`: concurrent chunk writes inside one file, bounded to
    /// `1..=16` and defaulting to `4`. Independent of `--jobs` as a setting —
    /// changing the file window never widens the per-file chunk window — but
    /// the two multiply into the peak above, so HDD hosts size the product
    /// (`jobs × chunk_window`), not either flag alone.
    pub chunk_window: usize,
    /// `--with-persistent`: the one master switch for the dispatcher →
    /// manifests → `Persistent/` tier. Off (the default) every persistent call
    /// site is a no-op and the run's published bytes and exit codes stay as
    /// before.
    pub with_persistent: bool,
    /// Test-only seam: a canned dispatcher result. Production never sets it;
    /// see [`DispatchOverride`]. Hidden from the CLI on purpose — this is not
    /// a user-facing way to bypass the real key/seed provider.
    #[doc(hidden)]
    pub persistent_dispatch_override: Option<DispatchOverride>,
    pub check_only: bool,
    /// `--scan`: read the whole install once, in the plan phase, so the
    /// plan's numbers are exact rather than upper bounds.
    pub scan: bool,
    /// `--purge-only`: `check_only` inverted. Runs the files-cleanup and the
    /// post-phase, skips the unit window.
    pub purge_only: bool,
    /// `--fail-fast`: stop the run once one file exhausts its retries.
    pub fail_fast: bool,
    pub dry_run: bool,
    /// `--print-plan`: report the plan and stop. Read-only by construction —
    /// the pipeline returns before `create_dir_all` — and **not** the same thing
    /// as `check_only`, which answers "what is wrong" rather than "what would
    /// you do".
    pub print_plan: bool,
    /// `--plan-out <FILE>`: where to write the per-file plan JSON.
    ///
    /// The path is environmental: it is never recorded and is deliberately not
    /// restored under `--resume`, so a resumed run publishes no artifact. The
    /// *presence* of the request is output-affecting and lives in the separate
    /// [`Self::plan_out_requested`] bit.
    pub plan_out: Option<PathBuf>,
    /// Whether `--plan-out` was requested. Recorded and compared even though
    /// `plan_out`'s path is not: under `--resume` this bit is restored from the
    /// record while the path stays `None`.
    pub plan_out_requested: bool,
    pub purge_after: bool,
    pub purge_before: bool,
    /// `--staging-dir`: where the content-addressed chunk-staging blob store
    /// lives, spelled as the user gave it (filesystem overlap/foreign checks
    /// happen in the plan phase). Environmental: the path is never
    /// fingerprinted and never restored under `--resume` — a resumed run's
    /// own flag supplies it. `None` = no staging store is configured.
    pub staging_dir: Option<PathBuf>,
    /// `--stage-only`: stage missing chunks into the store and touch no game
    /// file. Conflicts with the run modes and resume modes that would make
    /// staging meaningless; those conflicts are refused at parse/config time.
    pub stage_only: bool,
    /// Which package a stage-only run targets; derived from `--predownload`
    /// in `Args::into_ctx`. Not fingerprinted (see [`StageTarget`]).
    pub stage_target: StageTarget,
    /// `--patch`: opt in to patch-diff repair. Patching is eligible only
    /// when this is set, `--repair-mode temp` was requested explicitly, and
    /// a staging store is configured (`staging_dir`); in every other run
    /// patch-derived work is skipped entirely and files take the chunk
    /// path. Environmental like `staging_dir`: never fingerprinted and
    /// never restored under `--resume` — a resumed run's own flag supplies
    /// it. `None`-equivalent default (`false`) keeps an unflagged run
    /// byte-identical.
    pub patch_enabled: bool,
    /// `--update`: trust files whose whole-file `(md5, size)` is unchanged
    /// between the old and live manifests and skip them unread. Output-
    /// affecting and fingerprinted (restored under `--resume`): the trust
    /// changes which bytes a run may skip, including a corrupt-but-
    /// version-correct unchanged file, which then passes silently.
    pub update_trusted: bool,
    /// How the data plane is rendered: `key=value` lines (the default) or NDJSON.
    /// One [`crate::Record`] per line either way.
    pub output: OutputFormat,
    /// Offline/test endpoint overrides: when a slot is `Some`, the HYP /
    /// Sophon APIs are fetched from that base instead of the production
    /// CDNs (e.g. a local mock server in `tests/`). `None` = production,
    /// unless the matching env slot is set (the resolved `GIRPR_HYP_BASE`
    /// / `GIRPR_SOPHON_BASE` value supplied at construction; binary-level
    /// e2e runs supply the process environment there, and an explicit
    /// `Some` wins over it). A `Some` value is validated by
    /// [`Self::api_bases`] — and, on the binary path, already in
    /// `Args::into_ctx` — as an absolute http(s) base with a host.
    pub endpoints: EndpointOverrides,
    /// `--fast-resume`: record this run's config and verified files, reusing
    /// compatible rows from an earlier session. The config still comes from
    /// the flags; this recorder mode composes with every output flag.
    pub fast_resume: bool,
    /// `--resume`: take the output-affecting config from the recorded session.
    /// Mutually exclusive with `--fast-resume` and with every output-affecting
    /// flag; environmental flags remain settable.
    pub resume: bool,
    /// Test-only seam, hidden from the CLI: when `true`, the fast-resume
    /// record's commits are not durable — a crash could lose rows a test
    /// run has just written, which is acceptable there because the
    /// record is rebuilt on every run and no crash is exercised through
    /// this path. The value travels as data on the context, so two runs
    /// in one process cannot see each other's setting and a run under
    /// threaded `cargo test` needs no process-global state. Production
    /// never sets it: the CLI leaves it `false`, unset means durable,
    /// and a shipped build resolves even a requested relaxation to
    /// durable (see `StateDb::open_create_with_relaxation` and
    /// `StateDb::begin_write_pinned_with_relaxation` in
    /// `app/fast-resume/src/db.rs`).
    #[doc(hidden)]
    pub fast_resume_durability_relaxed: bool,
    /// Retry wait policy: production uses exponential backoff with jitter;
    /// tests use [`BackoffPolicy::none`] so retries are instant.
    pub backoff: BackoffPolicy,
}

/// Validate one endpoint override as an absolute `http://`/`https://` base
/// URL with a host, returning the trimmed spelling.
///
/// `source` names where the value came from (a flag like `--hyp-base`, or an
/// environment variable like `GIRPR_HYP_BASE`) so the refusal names it. An
/// empty or whitespace-only value, a relative or unparsable one, a non-http(s)
/// scheme, a missing host, a port no server listens on, and a query or
/// fragment (the API path and query are appended to the base, so either would
/// corrupt every request URL built from it) are all errors here — at the point
/// the value enters — rather than a client or request failure deep in a run.
fn validate_endpoint_base(source: &str, raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("{source} must not be empty: want an absolute http:// or https:// base URL");
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|e| anyhow::anyhow!("{source} {trimmed:?} is not an absolute URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        anyhow::bail!(
            "{source} {trimmed:?} must be an http:// or https:// base URL, not {:?}",
            url.scheme()
        );
    }
    if url.host_str().is_none_or(|host| host.is_empty()) {
        anyhow::bail!(
            "{source} {trimmed:?} has no host: want an absolute http:// or https:// base URL"
        );
    }
    if url.query().is_some() || url.fragment().is_some() {
        anyhow::bail!(
            "{source} {trimmed:?} must be a base URL without a query or fragment: \
             the API path and query are appended to it"
        );
    }
    if url.port() == Some(0) {
        anyhow::bail!("{source} {trimmed:?} has port 0, which no server listens on");
    }
    Ok(trimmed.to_string())
}

/// Resolve the env half of one endpoint override from an already-read value.
///
/// `None` (the variable is unset) stays `None`. A present value is validated
/// exactly like a flag: empty/whitespace, garbage and non-UTF-8 values are
/// errors naming the variable — never a silent fall-through to the production
/// endpoint, which is what `env::var(..).ok()` would do with a value that is
/// not valid UTF-8. Reading the variable is kept out of this function so the
/// resolution itself is testable without mutating the process environment.
fn endpoint_from_env_value(
    var: &str,
    value: Option<std::ffi::OsString>,
) -> anyhow::Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let raw = value.into_string().map_err(|_| {
        anyhow::anyhow!(
            "{var} is set but is not valid UTF-8: unset it or give it an absolute \
             http:// or https:// base URL"
        )
    })?;
    validate_endpoint_base(var, &raw).map(Some)
}

/// Resolve one endpoint's flag/env pair, keeping the two apart:
/// `(flag_override, env_override)`.
///
/// A present flag (even empty or invalid) is validated as the flag and the
/// env lookup is not called at all, yielding `(Some(flag), None)`; with no
/// flag, the lookup supplies the env value, which is validated as the
/// variable and yields `(None, env)`. An unset env value yields `None` in
/// the second slot — production. The precedence rule for a
/// present-but-invalid value is an error naming its source, never a
/// fall-through: falling through would silently send a run that asked for
/// a specific (or a mistyped) endpoint at a different one. Surrounding
/// whitespace on an otherwise valid base is trimmed by
/// [`validate_endpoint_base`].
///
/// The env value arrives through `env_lookup` as data — asked only where
/// the flag is absent, read once by the caller that owns the environment
/// (the process environment at the binary entry point, a controlled
/// source in tests, the stored value in [`RunCtx::api_bases`]) — so this
/// resolution never touches the ambient process environment itself.
///
/// Callers keep the pair apart rather than collapsing it here:
/// `Args::into_ctx` stores the two slots on the context, and
/// [`RunCtx::api_bases`] re-resolves them at fetch time (flag slot >
/// env slot > production) and re-validates whichever slot wins. That
/// re-validation is load-bearing: the context's fields are `pub` and
/// callers (tests above all) mutate them after construction, so a stored
/// spelling that was valid when it landed may no longer be.
pub(crate) fn endpoint_pair(
    flag_value: Option<&String>,
    flag: &str,
    env_var: &str,
    env_lookup: impl FnOnce(&str) -> Option<std::ffi::OsString>,
) -> anyhow::Result<(Option<String>, Option<String>)> {
    match flag_value {
        Some(raw) => Ok((Some(validate_endpoint_base(flag, raw)?), None)),
        None => Ok((None, endpoint_from_env_value(env_var, env_lookup(env_var))?)),
    }
}

/// The effective API bases one [`RunCtx::api_bases`] call resolves: the
/// HYP base and the Sophon base, each an override spelling or `None` for
/// the production endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiBases {
    /// The HYP API base override, when one won.
    pub hyp: Option<String>,
    /// The Sophon API base override, when one won.
    pub sophon: Option<String>,
}

impl RunCtx {
    /// The global RAM pool all in-flight jobs share
    /// (`--max-global-mem-budget-bytes`, alias `--max-mem-budget-bytes`).
    ///
    /// `None` = no pool was asked for. A pool is not a refusal: a job that
    /// cannot charge its bytes waits until enough is released, then proceeds
    /// with the same tier.
    pub fn global_mem_budget(&self) -> Option<u64> {
        self.limits.global_mem_budget_bytes
    }

    /// The effective per-job memory budget a repair tier is compared against.
    ///
    /// `min(--max-job-mem-budget-bytes or ∞, --max-global-mem-budget-bytes if
    /// set)` (R6), so the pool alone still caps a job. `None` = unlimited. A
    /// budget is not a refusal either: a file whose preferred tier needs more
    /// is repaired in bands within the cap, producing the same file; `0`
    /// repairs with no staging (live-copy/download only).
    pub fn job_mem_budget(&self) -> Option<u64> {
        self.limits.effective_mem_budget_bytes()
    }

    /// `--dry-run` and `--check-only` must not write anything: `--dry-run`
    /// logs actions only, `--check-only` verifies only. Every delete/write in
    /// the pipeline is gated on this, which covers `--purge-before` as well as
    /// the phases `--check-only` never reaches.
    ///
    /// This is **not** the whole read-only story: `--print-plan` is read-only
    /// by construction (it returns before the execution phase), but it does
    /// reach the metadata phase, where the explicit-`--audio` scan path is
    /// **validated** under `!readonly() && !print_plan`. The scan file itself
    /// is not written there: the write lives in the execution phase, which
    /// `--print-plan` never reaches. A new write site must ask `!readonly()`
    /// (and must be unreachable from the plan-only returns), not trust this
    /// method alone.
    pub fn readonly(&self) -> bool {
        self.dry_run || self.check_only
    }

    /// Resolve the effective API bases: explicit override > the env value
    /// supplied at construction (`*_env_override`) > production (`None`).
    ///
    /// A present-but-invalid override is a usage failure naming its source
    /// (see `endpoint_pair`): an empty/whitespace/garbage flag does not
    /// fall through to the env value, and an empty/whitespace/garbage env
    /// value does not silently become production. When a flag is present
    /// the env value is not consulted, so an invalid env value beside a
    /// valid flag cannot fail the run. The stored spellings are validated
    /// again here, on every call: the fields are `pub`, so a caller may
    /// have replaced a validated value with an invalid one since
    /// construction. No process environment is read here: the binary path
    /// resolves the real `GIRPR_*_BASE` variables once, in
    /// `Args::into_ctx`, and stores the result on this context.
    pub fn api_bases(&self) -> Result<ApiBases, RunFailure> {
        let (hyp_flag, hyp_env) = endpoint_pair(
            self.endpoints.hyp_base_override.as_ref(),
            "--hyp-base",
            "GIRPR_HYP_BASE",
            |_| {
                self.endpoints
                    .hyp_base_env_override
                    .clone()
                    .map(std::ffi::OsString::from)
            },
        )
        .map_err(RunFailure::usage)?;
        let (sophon_flag, sophon_env) = endpoint_pair(
            self.endpoints.sophon_base_override.as_ref(),
            "--sophon-base",
            "GIRPR_SOPHON_BASE",
            |_| {
                self.endpoints
                    .sophon_base_env_override
                    .clone()
                    .map(std::ffi::OsString::from)
            },
        )
        .map_err(RunFailure::usage)?;
        Ok(ApiBases {
            hyp: hyp_flag.or(hyp_env),
            sophon: sophon_flag.or(sophon_env),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        RunExit, RunFailure, endpoint_from_env_value, endpoint_pair, validate_endpoint_base,
    };

    /// A present env value that is not valid UTF-8, as `std::env::var_os`
    /// would hand it over on this platform.
    #[cfg(any(windows, unix))]
    fn non_utf8_value() -> std::ffi::OsString {
        #[cfg(windows)]
        {
            std::os::windows::ffi::OsStringExt::from_wide(&[0xD800])
        }
        #[cfg(unix)]
        {
            std::os::unix::ffi::OsStringExt::from_vec(vec![0xFF])
        }
    }

    #[test]
    fn endpoint_bases_must_be_absolute_http_bases_with_a_host() {
        for valid in [
            "http://127.0.0.1:9",
            "http://127.0.0.1:9/hyp/hyp-connect/api",
            "https://example.com/api",
            "http://localhost:8080/x",
        ] {
            assert_eq!(
                validate_endpoint_base("--hyp-base", valid).expect("a valid base"),
                valid,
                "{valid:?}"
            );
        }
        // Surrounding whitespace is trimmed, not carried downstream.
        assert_eq!(
            validate_endpoint_base("--hyp-base", "  http://127.0.0.1:9/hyp  ")
                .expect("a padded valid base"),
            "http://127.0.0.1:9/hyp"
        );
        for invalid in [
            "",
            "   ",
            "not-a-url",
            "127.0.0.1:9",
            "//127.0.0.1:9/hyp",
            "ftp://127.0.0.1:9/hyp",
            "http://",
            "https://:8080/hyp",
            // A query or fragment in the base would corrupt the appended API
            // path/query; port 0 is a port no server listens on.
            "http://127.0.0.1:9/hyp?x=1",
            "http://127.0.0.1:9/hyp#frag",
            "http://127.0.0.1:0/hyp",
        ] {
            let err = validate_endpoint_base("--hyp-base", invalid)
                .expect_err(&format!("{invalid:?} must be refused"));
            let text = err.to_string();
            assert!(text.contains("--hyp-base"), "{invalid:?}: {text}");
        }
        let empty = validate_endpoint_base("GIRPR_HYP_BASE", "")
            .expect_err("an empty env value is refused, not treated as unset")
            .to_string();
        assert!(empty.contains("GIRPR_HYP_BASE"), "{empty}");
        assert!(empty.contains("must not be empty"), "{empty}");
    }

    #[test]
    fn env_endpoint_values_are_validated_never_silently_dropped() {
        // Unset stays unset (production), through the value-level seam the
        // real env read feeds.
        assert_eq!(
            endpoint_from_env_value("GIRPR_HYP_BASE", None).expect("unset is production"),
            None
        );
        for present in ["", "  ", "garbage", "ftp://host/x"] {
            let err =
                endpoint_from_env_value("GIRPR_HYP_BASE", Some(std::ffi::OsString::from(present)))
                    .expect_err(&format!("{present:?} must be refused"));
            assert!(
                err.to_string().contains("GIRPR_HYP_BASE"),
                "{present:?}: {err}"
            );
        }
        assert_eq!(
            endpoint_from_env_value(
                "GIRPR_HYP_BASE",
                Some(std::ffi::OsString::from(" http://127.0.0.1:9 "))
            )
            .expect("a padded valid env base"),
            Some("http://127.0.0.1:9".to_string())
        );
    }

    /// A non-UTF-8 `GIRPR_*_BASE` must fail loudly naming the variable; the
    /// old `var().ok()` reading turned it into the production endpoint.
    #[cfg(any(windows, unix))]
    #[test]
    fn a_non_utf8_env_endpoint_value_is_a_usage_error_naming_the_variable() {
        let err = endpoint_from_env_value("GIRPR_SOPHON_BASE", Some(non_utf8_value()))
            .expect_err("a non-UTF-8 env value must not become production");
        let text = err.to_string();
        assert!(text.contains("GIRPR_SOPHON_BASE"), "{text}");
        assert!(text.contains("not valid UTF-8"), "{text}");
    }

    #[test]
    fn endpoint_pair_keeps_flag_and_env_apart_and_never_falls_through() {
        use std::cell::Cell;

        // A present flag is the value; the env lookup is not even called,
        // so an invalid env value beside a valid flag cannot fail or
        // replace it — and an invalid flag never falls through to it.
        let asked = Cell::new(0usize);
        let flag = "http://127.0.0.1:9/hyp".to_string();
        let (flagged, env) =
            endpoint_pair(Some(&flag), "--hyp-base", "GIRPR_HYP_BASE", |_: &str| {
                asked.set(asked.get() + 1);
                Some(std::ffi::OsString::from("garbage"))
            })
            .expect("a valid flag");
        assert_eq!(asked.get(), 0, "a present flag never asks about the env");
        assert_eq!(flagged, Some(flag));
        assert_eq!(env, None);

        for invalid in ["", "  ", "garbage"] {
            asked.set(0);
            let bad = invalid.to_string();
            let err = endpoint_pair(Some(&bad), "--hyp-base", "GIRPR_HYP_BASE", |_: &str| {
                asked.set(asked.get() + 1);
                Some(std::ffi::OsString::from("garbage"))
            })
            .expect_err(&format!("{invalid:?} must be refused, not fall through"));
            assert_eq!(asked.get(), 0, "{invalid:?}: the env is not consulted");
            assert!(err.to_string().contains("--hyp-base"), "{invalid:?}: {err}");
        }

        // With no flag, the looked-up env value is the env slot, validated
        // as the variable and asked about under its own name; an unset
        // lookup stays production in both slots.
        let (flagged, env) = endpoint_pair(None, "--hyp-base", "GIRPR_HYP_BASE", |name| {
            assert_eq!(name, "GIRPR_HYP_BASE");
            Some(std::ffi::OsString::from(" http://127.0.0.1:9/hyp "))
        })
        .expect("a valid looked-up env value");
        assert_eq!(flagged, None);
        assert_eq!(env, Some("http://127.0.0.1:9/hyp".to_string()));

        assert_eq!(
            endpoint_pair(None, "--hyp-base", "GIRPR_HYP_BASE", |_| None)
                .expect("an unset lookup is production"),
            (None, None)
        );
        let err = endpoint_pair(None, "--hyp-base", "GIRPR_HYP_BASE", |_| {
            Some(std::ffi::OsString::from("garbage"))
        })
        .expect_err("a garbage looked-up env value must be refused");
        assert!(err.to_string().contains("GIRPR_HYP_BASE"), "{err}");
    }

    #[test]
    fn api_bases_trims_valid_overrides_and_refuses_invalid_ones_as_usage() {
        let mut ctx = crate::test_support::ctx_default(std::path::PathBuf::from("."));
        ctx.endpoints.hyp_base_override = Some(" http://127.0.0.1:9/hyp ".to_string());
        ctx.endpoints.sophon_base_override = Some("https://example.com/sophon".to_string());
        let bases = ctx.api_bases().expect("valid overrides resolve");
        assert_eq!(bases.hyp.as_deref(), Some("http://127.0.0.1:9/hyp"));
        assert_eq!(bases.sophon.as_deref(), Some("https://example.com/sophon"));

        ctx.endpoints.hyp_base_override = Some(String::new());
        let failure = ctx
            .api_bases()
            .expect_err("an empty flag override must not resolve");
        assert_eq!(failure.exit_code, RunExit::Usage);
        assert!(format!("{failure:#}").contains("--hyp-base"), "{failure:#}");
    }

    /// The env half of `api_bases` is the value stored on the context, not a
    /// fresh process-environment read: with no flag overrides, the stored
    /// env values resolve (whatever the runner's shell exported); a valid
    /// flag beside an invalid stored env value still wins; and an invalid
    /// stored env value with no flag is a usage failure naming the variable.
    #[test]
    fn api_bases_resolves_the_supplied_env_values_without_reading_the_process() {
        let mut ctx = crate::test_support::ctx_default(std::path::PathBuf::from("."));
        ctx.endpoints.hyp_base_env_override = Some(" http://127.0.0.1:9/hyp ".to_string());
        ctx.endpoints.sophon_base_env_override = Some("https://example.com/sophon".to_string());
        let bases = ctx.api_bases().expect("supplied env values resolve");
        assert_eq!(bases.hyp.as_deref(), Some("http://127.0.0.1:9/hyp"));
        assert_eq!(bases.sophon.as_deref(), Some("https://example.com/sophon"));

        ctx.endpoints.hyp_base_env_override = Some("garbage".to_string());
        let failure = ctx
            .api_bases()
            .expect_err("a garbage stored env value must not become production");
        assert_eq!(failure.exit_code, RunExit::Usage);
        assert!(
            format!("{failure:#}").contains("GIRPR_HYP_BASE"),
            "{failure:#}"
        );

        ctx.endpoints.hyp_base_override = Some("http://127.0.0.1:9/hyp".to_string());
        let bases = ctx
            .api_bases()
            .expect("a valid flag beside a garbage env value resolves to the flag");
        assert_eq!(bases.hyp.as_deref(), Some("http://127.0.0.1:9/hyp"));
    }

    /// The numbers are the automation contract, so pin the integer each named
    /// variant converts to. [`RunExit::ALL`] is the crate's exhaustive list;
    /// the compile-time check ties its order to the discriminants.
    #[test]
    fn every_named_code_keeps_its_documented_number() {
        for (number, status) in RunExit::ALL.into_iter().enumerate() {
            assert_eq!(status.code(), number as i32, "{status:?}");
        }
    }

    #[test]
    fn a_context_error_recovers_its_typed_class_or_defaults_to_usage() {
        // A plain context-building error is a usage error; the message is
        // the caller's, unchanged.
        let plain = RunFailure::from_context_error(anyhow::anyhow!("--jobs must be >= 1"));
        assert_eq!(plain.exit_code, RunExit::Usage);
        assert_eq!(format!("{plain:#}"), "--jobs must be >= 1");

        // A typed failure raised inside the context error (the resume
        // record's I/O arm) keeps its class instead of flattening to usage.
        let typed = RunFailure::from_context_error(anyhow::Error::new(RunFailure::write(
            anyhow::anyhow!("--resume cannot open the recorded session: denied"),
        )));
        assert_eq!(typed.exit_code, RunExit::Write);
        assert!(
            format!("{typed:#}").contains("--resume cannot open"),
            "{typed:#}"
        );
    }

    #[test]
    fn every_failure_constructor_carries_its_documented_code() {
        let cases = [
            (
                RunFailure::usage(anyhow::anyhow!("bad request")),
                RunExit::Usage,
            ),
            (
                RunFailure::metadata(anyhow::anyhow!("bad metadata")),
                RunExit::Metadata,
            ),
            (
                RunFailure::write(anyhow::anyhow!("bad write")),
                RunExit::Write,
            ),
        ];
        for (failure, expected) in cases {
            assert_eq!(failure.exit_code, expected);
            assert_eq!(RunExit::from(failure), expected);
        }
    }
}
