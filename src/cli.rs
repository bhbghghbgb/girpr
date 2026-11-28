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
use clap::{Args as ClapArgs, Parser};
use girpr_audio_language::{CaseFold, normalize_audio_token};

use crate::Biz;
use crate::config::RunCtx;
use crate::repair::file::CHUNK_FETCH_WINDOW;
use crate::repair::scope::Limits;
use crate::retry::BackoffPolicy;
use girpr_repair_plan::PathScope;
use girpr_repair_policy::RepairMode;
use girpr_value_ranges::{RangeBound, RangeFact, check_in_range};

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
        "Max concurrent FILES (chunks inside a file are sequential -> HDD friendly). \
         SSD: 4-8, HDD: 1-2. This bounds in-flight file tasks, not tokio worker \
         threads; `--io-threads` is a deprecated alias. Defaults to {DEFAULT_JOBS} \
         when omitted; values above {MAX_JOBS} are a usage error."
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
         max {MAX_CHUNK_WINDOW}). Keep {CHUNK_FETCH_WINDOW} on HDD: overlapping \
         writes contend for the same disk. Wider windows overlap more decode and \
         network work on SSD. Values above {MAX_CHUNK_WINDOW} are a usage error."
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
            log_level = "Console verbosity: `error`/`warn`/`info`/`debug`/`trace`.\n\nThe console is for the person watching the run, so it is `info` by\ndefault. `RUST_LOG` *adds* to it: it can turn up other crates\n(`RUST_LOG=reqwest=debug`), but it cannot change this program's own\nlevel, because a flag is what the person running the tool typed.",
            log_file_level = "Log file verbosity: `error`/`warn`/`info`/`debug`/`trace`.\n\nThe file is for the person reading it afterwards, so it is one step\nlouder than the console: `debug` by default. `GIRPR_LOG_FILE_LEVEL`\nsays otherwise when this flag is absent. The two levels are separate\nbecause they answer separate questions, and a run that wants a quiet\nconsole and a detailed file should not have to choose.",
            log_file = "Where the log file goes.\n\nIn a **release** build the default is `logs/girpr_<timestamp>.log` in a\n`logs/` directory beside the executable; in a **debug** build there is\nno default and the file is written only because this flag named it.\n`GIRPR_LOG_FILE` names one when this flag does not. Missing parent\ndirectories are created. A file that cannot be opened is a stderr\nwarning, never a failure.",
            no_log_file = "Write no log file at all.\n\nThe console is unaffected: this turns off the *file*, which is where a\nrun is read afterwards, and not the console, which is where a run is\nwatched while it happens.\n\nA release build writes a log file by default and this turns that off;\na debug build writes none by default and this says so explicitly.\nIt cannot be combined with `--log-file`: the two say opposite things\nabout the same file, and a usage error says so rather than one of them\nsilently winning.",
            output = "How stdout is written: one human `key=value` line per record, or one JSON\nobject per line (NDJSON) carrying the same records in the same order. Only\nstdout is affected — diagnostics stay on stderr as `tracing` events either\nway — and `--log-file`, if given, carries the same rendered lines.",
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

    /// Game biz / channel
    #[arg(long, value_enum)]
    pub biz: Biz,

    /// Audio languages to keep (repeatable). If omitted, keeps current selection
    /// (falls back to `en-us` if the scan file is missing). Use `--audio none`
    /// for game-only (no audio); it overwrites the scan file with an empty list.
    /// `none` cannot be mixed with language codes.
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

    /// Delete files not in the live manifest after patching (Collapse files-cleanup parity).
    /// Same cleanup as `--purge-before`, only the timing differs.
    #[arg(long, default_value_t = false)]
    pub purge_after: bool,

    /// Same files-cleanup as `--purge-after`, but run before patching
    /// (frees space for the repair itself).
    #[arg(long, default_value_t = false)]
    pub purge_before: bool,

    /// Only act on paths matching this glob (repeatable). Matched against the
    /// `/`-separated path relative to `--game-path`, case-insensitively.
    /// NOTE: `*` also crosses `/`, so `*.blk` matches at any depth. Paths that
    /// do not match are treated as nonexistent: not repaired, not deleted, and
    /// `config.ini` is not bumped. With no `--include`, every path is admitted.
    #[arg(long = "include", value_name = "GLOB")]
    pub include: Vec<String>,

    /// Treat paths matching this glob as nonexistent (repeatable). Beats
    /// `--include`. e.g. `--exclude "*_tmp"` protects in-flight temp files.
    #[arg(long = "exclude", value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Refuse the run (exit 5) if the plan touches more than N files. `0` is a
    /// valid ceiling, not a usage error. Checked *after* `--include`, so it
    /// means "the files the scope selected".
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
    /// reuse path breaks. Does not bound metadata or manifest traffic.
    #[arg(long, value_name = "N")]
    pub max_download_bytes: Option<u64>,

    /// Hard-stop mid-flight (exit `5`, `SUMMARY stopped=--max-write-bytes`)
    /// once this many bytes have been written into the install — the target
    /// itself on the in-place path, `{path}_tmp` on the temp path. Unlike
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

    /// Cap the RAM the in-place repair may use to stage the bytes it has to
    /// move inside a file. A file that cannot get its reservation is written
    /// in the other direction instead of failing — the same file, with less
    /// reuse. `0` forces that path.
    #[arg(long, value_name = "N")]
    pub max_ram_bytes: Option<u64>,

    /// How each file is repaired.
    /// `auto` (the default) repairs in place when the target can be opened
    /// for writing, and writes it the `temp` way when it cannot; `inplace`
    /// forces the in-place path; `temp` assembles the repair in `{path}_tmp`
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
    #[arg(long, default_value_t = false)]
    pub scan: bool,

    /// Query the dispatcher and include the `Persistent/` update in the plan.
    /// Opt-in: without it no dispatcher or persistent request is made and the
    /// `PLAN`, `SUMMARY` and exit codes stay byte-identical. Read-only modes
    /// list the persistent work without writing markers or mirrors;
    /// `--purge-only` does no persistent work at all.
    #[arg(long, default_value_t = false)]
    pub with_persistent: bool,

    /// Only verify (size+md5) and report; writes nothing
    #[arg(long, default_value_t = false)]
    pub check_only: bool,

    /// Make the install match the live manifest without repairing anything:
    /// runs the files-cleanup and the post-phase, skips the repair loop. The
    /// inverse of `--check-only` ("is it intact?" → "make it match").
    /// `config.ini` is **not** bumped — a cleanup does not put the bytes in
    /// place, so claiming the newer version would desync the launcher.
    #[arg(long, default_value_t = false)]
    pub purge_only: bool,

    /// Stop the run as soon as one file exhausts its retries: no further files
    /// are started, and a file gets one attempt instead of five. Without it a
    /// failing file spends a bounded retry-sleep budget (5 s shared by its file
    /// and chunk retries), so a plan of a few thousand failing files can still
    /// hang for hours before reaching its SUMMARY. Counters stay honest: the
    /// file that failed still counts as failed, exit `3`.
    #[arg(long, default_value_t = false)]
    pub fail_fast: bool,

    /// Print actions without writing anything
    #[arg(long, default_value_t = false)]
    pub dry_run: bool,

    /// Print the whole plan (`PLAN files=… est_download_bytes=… purge_files=…`)
    /// to stdout and exit 0 without repairing, purging or bumping anything.
    /// NOT an offline mode: the plan *is* the manifest, so this still fetches
    /// the API and the manifests, exactly as any other run does.
    #[arg(long, default_value_t = false)]
    pub print_plan: bool,

    /// Also write the per-file plan detail to this file as JSON
    /// `{repair:[{rel,size,chunks_total,est_download_bytes,mode,extra_bytes}],purge:[{rel,size}]}`.
    /// `mode` is `inplace` or `temp`; `extra_bytes` is the extra disk the file
    /// needs beyond the install.
    /// Implies nothing: use it with `--print-plan`, or on its own to dump the
    /// plan of a run that does the work.
    #[arg(long, value_name = "FILE")]
    pub plan_out: Option<PathBuf>,

    #[command(flatten)]
    pub globals: GlobalArgs,

    /// Point the HYP API at this base URL instead of the production CDN.
    /// Overrides the `GIRPR_HYP_BASE` env var. NOTE: this redirects
    /// `getGameConfigs`/`getGameBranches`/`getBuild`/`getGameDeprecatedFileConfigs`
    /// only — the manifest and chunk URLs come from `url_prefix` inside the
    /// *response bodies*, so a mock server must return bodies pointing at itself.
    #[arg(long, value_name = "URL")]
    pub hyp_base: Option<String>,

    /// Point the Sophon `getBuild` API at this base URL. Overrides
    /// `GIRPR_SOPHON_BASE`. Same caveat as `--hyp-base`: only `getBuild` is
    /// redirected; manifests and chunks follow `url_prefix` in the bodies.
    #[arg(long, value_name = "URL")]
    pub sophon_base: Option<String>,
}

impl Args {
    /// Validate the raw flags into a [`RunCtx`]. Every failure here is a usage
    /// error (exit 1), so the caller only has to pick the exit code.
    pub fn into_ctx(self) -> Result<RunCtx> {
        let requested_jobs = self.jobs;
        let jobs = requested_jobs.unwrap_or(DEFAULT_JOBS);
        // The leaf supplies only the crossed-bound fact; this binary maps it to
        // its own `bail!` wording and keeps its usage-error exit class local.
        match check_in_range(jobs, 1, Some(MAX_JOBS)) {
            RangeFact::OutOfRange {
                bound: RangeBound::Minimum,
                ..
            } => bail!("--jobs must be >= 1"),
            RangeFact::OutOfRange {
                bound: RangeBound::Maximum,
                ..
            } => bail!("--jobs must be <= {MAX_JOBS}"),
            RangeFact::InRange => {}
        }
        let available = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        if let Some(warning) = excessive_jobs_warning(requested_jobs, available) {
            tracing::warn!("{warning}");
        }
        let chunk_window = self.chunk_window.unwrap_or(CHUNK_FETCH_WINDOW);
        // Bounded independently of `--jobs`: the window multiplies the number
        // of in-flight chunk writes *inside* a file, so an unbounded flag would
        // defeat the per-file doctor that keeps HDD writes sequential-ish.
        match check_in_range(chunk_window, 1, Some(MAX_CHUNK_WINDOW)) {
            RangeFact::OutOfRange {
                bound: RangeBound::Minimum,
                ..
            } => bail!("--chunk-window must be >= 1"),
            RangeFact::OutOfRange {
                bound: RangeBound::Maximum,
                ..
            } => bail!("--chunk-window must be <= {MAX_CHUNK_WINDOW}"),
            RangeFact::InRange => {}
        }
        let (audio, _saw_none) = parse_audio_selection(&self.audio)?;
        // A bad glob is a usage error (exit 1) and says which one it was.
        let path_scope = PathScope::new(&self.include, &self.exclude)?;
        Ok(RunCtx {
            game_dir: self.game_path,
            biz: self.biz,
            audio,
            // No `--audio` at all -> autodetect (keep scan file, else en-us).
            // `--audio none` alone -> explicit game-only (empty set, overwrites
            // scan file).
            audio_explicit: !self.audio.is_empty(),
            path_scope,
            limits: Limits {
                files: self.max_files,
                delete_bytes: self.max_delete_bytes,
                download_bytes: self.max_download_bytes,
                write_bytes: self.max_write_bytes,
                verified_download_bytes: self.max_verified_download_bytes,
                verified_write_bytes: self.max_verified_write_bytes,
                ram_bytes: self.max_ram_bytes,
            },
            repair_mode: self.repair_mode.unwrap_or_default(),
            // The flag's *presence* is what the `SUMMARY repair_mode=` key
            // reports, so it is tracked next to the value: an unflagged run
            // must not grow a key.
            repair_mode_explicit: self.repair_mode.is_some(),
            jobs,
            chunk_window,
            with_persistent: self.with_persistent,
            persistent_dispatch_override: None,
            check_only: self.check_only,
            scan: self.scan,
            purge_only: self.purge_only,
            fail_fast: self.fail_fast,
            dry_run: self.dry_run,
            print_plan: self.print_plan,
            plan_out: self.plan_out,
            purge_after: self.purge_after,
            purge_before: self.purge_before,
            output: self.globals.output,
            // Endpoint overrides: explicit flag > GIRPR_*_BASE env > production, resolved
            // by `RunCtx::api_bases`. Omitted flags stay `None`, so the env seam
            // every offline test already uses is untouched.
            hyp_base_override: self.hyp_base,
            sophon_base_override: self.sophon_base,
            backoff: BackoffPolicy::real(),
        })
    }
}

/// The warning for a file window wider than the host's parallelism.
///
/// `--jobs` bounds in-flight file tasks, not worker threads: each file task
/// does synchronous disk I/O, so admitting more tasks than logical CPUs can
/// contend for the disk without adding throughput. The runtime itself is sized
/// to `max(parallelism, jobs + 1)`, so it keeps a worker free for timers and
/// network polling; this warning is about oversubscription, not starvation. It
/// is a warning rather than a refusal because an oversized window can still be
/// a deliberate choice.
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

/// Split the repeatable `--audio` values into a canonical language set.
///
/// Returns `(set, saw_none)`. `none` is the game-only sentinel and is handled
/// separately from [`normalize_audio_lang`] so it is never confused with an
/// unknown language code. The second element only feeds logging; the
/// game-only/empty-set decision is already visible in `set.is_empty()`.
pub fn parse_audio_selection(values: &[String]) -> Result<(HashSet<String>, bool)> {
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
    Ok((audio, saw_none))
}

/// `true` for the game-only sentinel (`--audio none`, case-insensitive).
pub fn is_audio_none(s: &str) -> bool {
    s.eq_ignore_ascii_case("none")
}

/// Normalize user audio input ("English(US)", "en_us", ...) to sophon matching_field.
///
/// The lower + `_`→`-` step is shared with the capture tool; the alias map,
/// the `none` sentinel and the unknown-code error stay local, so this tool's
/// selection decisions do not change.
pub fn normalize_audio_lang(s: &str) -> Option<String> {
    let token = normalize_audio_token(s, CaseFold::Unicode);
    match token.as_str() {
        "zh-cn" | "chinese" => Some("zh-cn".to_string()),
        "en-us" | "english" | "english(us)" => Some("en-us".to_string()),
        "ja-jp" | "japanese" => Some("ja-jp".to_string()),
        "ko-kr" | "korean" => Some("ko-kr".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn sel(values: &[&str]) -> Result<(HashSet<String>, bool)> {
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
        assert_eq!(normalize_audio_lang("zh-cn"), Some("zh-cn".to_string()));
        assert_eq!(normalize_audio_lang("Chinese"), Some("zh-cn".to_string()));
        assert_eq!(normalize_audio_lang("chinese"), Some("zh-cn".to_string()));
        assert_eq!(normalize_audio_lang("en-us"), Some("en-us".to_string()));
        assert_eq!(normalize_audio_lang("en_us"), Some("en-us".to_string()));
        assert_eq!(normalize_audio_lang("English"), Some("en-us".to_string()));
        assert_eq!(
            normalize_audio_lang("English(US)"),
            Some("en-us".to_string())
        );
        assert_eq!(normalize_audio_lang("ja-jp"), Some("ja-jp".to_string()));
        assert_eq!(normalize_audio_lang("Japanese"), Some("ja-jp".to_string()));
        assert_eq!(normalize_audio_lang("ko-kr"), Some("ko-kr".to_string()));
        assert_eq!(normalize_audio_lang("Korean"), Some("ko-kr".to_string()));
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
        let (set, saw_none) = sel(&["zh-cn", "chinese", "ja-jp"]).unwrap();
        assert!(!saw_none);
        assert_eq!(set.len(), 2);
        assert!(set.contains("zh-cn") && set.contains("ja-jp"));

        let (set, saw_none) = sel(&["none"]).unwrap();
        assert!(saw_none);
        assert!(set.is_empty());
    }

    #[test]
    fn none_cannot_be_mixed_and_unknown_is_rejected() {
        assert!(sel(&["en-us", "none"]).is_err());
        assert!(sel(&["fr-fr"]).is_err());
    }

    #[test]
    fn zero_jobs_is_a_usage_error() {
        let err = parse(&["--jobs", "0"]).into_ctx().unwrap_err().to_string();
        assert!(err.contains("--jobs must be >= 1"), "{err}");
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
            assert_eq!(args.into_ctx().unwrap().jobs, 8, "{flag}");

            // The largest accepted value still reaches the file window unchanged.
            let ctx = parse(&[flag, &MAX_JOBS.to_string()]).into_ctx().unwrap();
            assert_eq!(ctx.jobs, MAX_JOBS, "{flag}");

            for jobs in [MAX_JOBS + 1, usize::MAX] {
                let err = parse(&[flag, &jobs.to_string()])
                    .into_ctx()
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
        // The runtime is sized to `max(parallelism, jobs + 1)`, so a file task
        // never outnumbers a worker; the warning is about CPU oversubscription.
        assert!(
            !warning.contains("more file tasks than workers"),
            "the warning must not claim the runtime has fewer workers than the file window: \
             {warning}"
        );

        assert_eq!(parse(&["--jobs", "1000"]).into_ctx().unwrap().jobs, 1000);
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
    }

    #[test]
    fn omitted_audio_is_not_explicit_and_defaults_jobs_to_4() {
        assert_eq!(DEFAULT_JOBS, 4, "the documented default stays 4");
        let args = parse(&[]);
        assert_eq!(args.jobs, None, "the default is not an explicit value");
        let ctx = args.into_ctx().unwrap();
        assert!(!ctx.audio_explicit);
        assert!(ctx.audio.is_empty());
        assert_eq!(ctx.jobs, DEFAULT_JOBS);
    }

    #[test]
    fn the_repair_mode_defaults_to_auto_and_is_not_reported_as_asked_for() {
        // The default is `auto`, and the *absence* of the flag is tracked
        // separately: the `SUMMARY repair_mode=` key is emitted only when
        // the flag was passed.
        let ctx = parse(&[]).into_ctx().unwrap();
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
            let ctx = parse(&["--repair-mode", flag]).into_ctx().unwrap();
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
    fn the_ram_budget_is_none_unless_it_was_asked_for() {
        let ctx = parse(&[]).into_ctx().unwrap();
        assert_eq!(ctx.ram_budget(), None);

        let ctx = parse(&["--max-ram-bytes", "1048576"]).into_ctx().unwrap();
        assert_eq!(ctx.ram_budget(), Some(1_048_576));
        assert!(ctx.limits.is_active());
    }
}
