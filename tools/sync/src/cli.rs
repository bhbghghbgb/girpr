//! Command-line surface.
//!
//! The three subcommands share every flag except their positional inputs and a
//! handful of mode switches, so the shared ones live in [`CommonArgs`] and are
//! flattened into each variant. `run` converts them into [`crate::config`]
//! structs once, which is where the strings get validated.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

// The five global flags are declared once in `girpr-cli`. Only this program's
// published descriptions and its `global` spelling are inputs; the field order
// and layout are unchanged.
girpr_cli::global_args! {
    #[derive(Parser, Debug)]
    #[command(
        name = "girsync",
        about = "Dev-only one-way folder mirror with hash cache"
    )]
    pub struct Cli {
        order = log_first;
        global = true;
        output_value_name = "OUTPUT";
        docs = {
            log_level = "Console log level: trace|debug|info|warn|error.\n\n`RUST_LOG` *adds* to it: it can turn up other crates\n(`RUST_LOG=redb=debug`), but it cannot change this program's own\nlevel, because a flag is what the person running the tool typed.",
            log_file_level = "Log file level: trace|debug|info|warn|error.\n\nIn a debug build it defaults one step louder than the console (`debug`);\na release build defaults to `info`, like the console.\n`GIRSYNC_LOG_FILE_LEVEL` says otherwise when this flag is absent. The two\nlevels are separate because they answer separate questions.",
            log_file = "Where the log file goes.\n\nIn a **release** build the default is `logs/girsync_<timestamp>.log` in\na `logs/` directory beside the executable; in a **debug** build there is\nno default and the file is written only because this flag named it.\n`GIRSYNC_LOG_FILE` names one when this flag does not. The file is\nappended to, as JSON lines.",
            no_log_file = "Write no log file at all.\n\nThe console is unaffected: this turns off the *file*, which is where a\nrun is read afterwards, and not the console, which is where it is\nwatched while it happens.\n\nA release build writes a log file by default and this turns that off;\na debug build writes none by default and this says so explicitly. It\ncannot be combined with `--log-file`: the two say opposite things about\nthe same file, and a usage error says so rather than one of them\nsilently winning.",
            output = "How stdout reports are written: text (one human line per record) or json\n(one JSON object per line, same records and same order).\n\nOnly stdout is affected. Diagnostics go to stderr as `tracing` events\neither way, so `--output json` yields a stream of JSON records on stdout\nwith no human chatter mixed in. The log file is a third, separate\nstream: it is JSON too, but it is written beside the run rather than\ninto it.",
        };
        possible_values = {
            text = "One human-readable line per record: `MISSING a.txt`, `COPY a.txt`, `SUMMARY renamed=2 mkdir=1 ...`. The default, and the format the README's examples are written in",
            json = "One JSON object per line (NDJSON), same records, same order: `{\"event\":\"missing\",\"path\":\"a.txt\"}`",
        };
        rest = {
            #[command(subcommand)]
            pub cmd: Cmd,
        }
    }
}

/// Flags shared by every subcommand: hashing, glob filters, case mode, walk
/// depth, cache reset, and the dry run.
#[derive(Args, Debug, Clone)]
pub struct CommonArgs {
    /// Hash algorithm; repeatable (md5, sha256, xxhash64). "none" disables hashing entirely.
    ///
    /// **One algorithm per occurrence**: `--hash-all-of md5 --hash-all-of sha256`
    /// names two. A flag that names two values at once is refused before the run
    /// starts.
    ///
    /// **Every** algorithm named here must be available on both sides of a pair that
    /// size+mtime cannot settle. A folder backfills one it lacks; a record has no
    /// filesystem to read from, so a record that lacks one is an error naming the
    /// remedy, rather than the pair quietly falling back to stat.
    ///
    /// `--hash-any-of` asks for only one of several, and the run picks it per pair.
    #[arg(
        long = "hash-all-of",
        default_values_t = vec!["md5".to_string()],
        conflicts_with = "hash_any_of"
    )]
    pub hash_all_of: Vec<String>,
    /// As `--hash-all-of`, but only **one** of the named algorithms is required.
    ///
    /// **One algorithm per occurrence**, as above, so two of them are written
    /// `--hash-any-of sha256 --hash-any-of md5`.
    ///
    /// The run picks which, per pair: cheapest first — one both sides already hold
    /// costs nothing, one costs a read, two cost two — and within a tier, the order
    /// given here, so the example above prefers sha256.
    ///
    /// Use it when a side holds only some of what you would otherwise demand, which
    /// is the common case for a record written by an older run: any-of then reads
    /// the one the record has instead of refusing. Every algorithm it picks is
    /// still obtainable on **both** sides, so a pair settled this way is settled by
    /// a digest both sides hold — which is the difference between this and simply
    /// skipping whatever was missing and calling the pair equal.
    ///
    /// `none` is not accepted here: with nothing requested there is no "any of" to
    /// choose, and `--hash-all-of none` is the stat-only audit.
    #[arg(long = "hash-any-of", conflicts_with = "hash_all_of")]
    pub hash_any_of: Vec<String>,
    /// Do not let a **size** difference settle a pair: treat those pairs as needing a
    /// digest.
    ///
    /// A size difference already implies different content, so this cannot change a
    /// verdict — the digest comparison will always disagree. What it buys is the read,
    /// and that repairs the cache: a size-changed row arrives with its digests dropped
    /// (a stale row's are all suspect), so under the default it stays stat-only forever
    /// and can never become comparable again.
    ///
    /// Use `--no-trust-mtime` instead when a file's mtime moved but its bytes may not
    /// have — that one *can* change a verdict, because mtime alone is not evidence.
    #[arg(long, default_value_t = false)]
    pub no_trust_size: bool,
    /// Do not let an **mtime** difference settle a pair: treat those pairs as needing a
    /// digest.
    ///
    /// This is the flag that can change a verdict. A file whose mtime moved but whose
    /// bytes did not — a `touch`, an extractor rewriting identical bytes — is reported
    /// `CHANGED` by default; with this flag it is compared on content and may come back
    /// equal.
    ///
    /// The cost is a read of every mtime-changed pair on both sides.
    #[arg(long, default_value_t = false)]
    pub no_trust_mtime: bool,
    /// Say **why** each `CHANGED` record is `CHANGED`: add `why=<tag>` to it.
    ///
    /// A `CHANGED` line tells you *that* the two sides disagree; this tells you which
    /// check decided it. The tag is a short machine-readable string a parser can switch
    /// on — `stat-size`, `stat-mtime`, `stat-size+stat-mtime`, `digest-differs:<algos>`,
    /// `digest-matches:<algos>`, `stat-match`, `unverifiable:<fields>`, `dir-present`
    /// — split on the first `:` if there is detail after it.
    ///
    /// One tag per **decision**, never per check. The diff is a short circuit, so the
    /// tag names whatever settled the pair: a stat difference needs no digest at all, and
    /// mentioning the digest that was skipped would be reporting an effort rather than a
    /// reason.
    ///
    /// Only `CHANGED` gets one. `MISSING`, `EXTRA`, `TYPE-CONFLICT` and `CASE-MISMATCH`
    /// are self-explanatory — the bucket name is the reason — and a tag there would be
    /// an explanation nobody asked for.
    ///
    /// **Default off**, and an unflagged run is byte-identical to a run without this
    /// flag. It changes nothing but the text: not the exit code, not the counts, not the
    /// work done.
    #[arg(long, default_value_t = false)]
    pub why: bool,
    /// Also report the pairs that came out **equal**: one `IDENTICAL` record each,
    /// with its own `why=` tag.
    ///
    /// The complement of the diff report, for a caller that wants to account for every
    /// path rather than only the differing ones — "is this file in step, or did the
    /// tool simply not look at it" is not a question the `CHANGED` list can answer.
    ///
    /// **Default off**, and for a real reason rather than tidiness: this is one record
    /// per file on both sides, so on a matching tree it is the *entire* file list. It
    /// clutters a human read and dominates a parsed stream.
    ///
    /// Reports what the diff already concluded and changes nothing about it:
    ///
    /// - a pair that came out equal is **not** a difference, so `total_diff` and the
    ///   exit code are unaffected — a clean tree still exits `0` with the flag on;
    /// - `SUMMARY` gains `identical=N` only when this flag is passed, so an unflagged
    ///   run's output is byte-identical to a run that never passes it;
    /// - the tags come from the same `--why` vocabulary, and the two flags are
    ///   independent — either alone is legal, together is legal.
    ///
    /// Independent of `--why` on purpose: a parser asking "which files are in step"
    /// wants the list, and one asking "why is this file different" wants the reason.
    /// Neither implies the other.
    #[arg(long, default_value_t = false)]
    pub show_identical: bool,
    /// Only sync paths matching this glob; repeatable.
    #[arg(long = "include")]
    pub include: Vec<String>,
    /// Skip paths matching this glob; repeatable, wins over --include.
    #[arg(long = "exclude")]
    pub exclude: Vec<String>,
    /// Case-sensitive path handling. Default false = insensitive with rename/abort rules.
    #[arg(long, default_value_t = false)]
    pub case_sensitive: bool,
    /// Maximum directory depth to walk (applies to the whole tree).
    #[arg(long, default_value_t = 10)]
    pub max_depth: usize,
    /// Back up and rebuild the cache instead of trusting it.
    #[arg(long, default_value_t = false)]
    pub ignore_cache: bool,
    /// Do not copy the cache aside: no backup, and no dst snapshot.
    ///
    /// A backup is a **recovery aid**, not a correctness mechanism. The live
    /// cache is authoritative, and a backup or an `old-*` snapshot is never
    /// read back automatically, so skipping the copies changes what a run
    /// *leaves behind* — never what it answers.
    ///
    /// `--ignore-cache` still removes the caches; only the copies are skipped.
    /// That combination throws the cache away with no copy of it, so it is the
    /// one to be deliberate about.
    #[arg(long, default_value_t = false)]
    pub no_backup: bool,
    /// Keep N backups/snapshots with this prefix.
    ///
    /// The default keeps everything, so the copies accumulate until they are
    /// removed by hand. This bounds that: the oldest siblings of each prefix
    /// are removed until the folder holds N of them. A copy another run is
    /// still using is left alone, and does not spend the removal budget
    /// either, so a folder can hold more than N while one is there — and the
    /// copy the bound takes in its place can be one of the newest. The copies
    /// a folder keeps are therefore not necessarily its newest.
    ///
    /// The bound is about the **folder**, not about the run: it is applied
    /// whether or not this run copied anything aside, and it covers both
    /// prefixes in every folder the run touches — the `girpr-cache-backup-…`
    /// copies and the `girpr-cache-old-…` snapshots beside that folder's
    /// cache alike.
    ///
    /// A copy is published whole — its name appears only once the copy is
    /// complete — and the copy this run made is never the one its own bound
    /// removes.
    ///
    /// `N` must be at least 1 — keeping none of them is what `--no-backup` is
    /// for. A value of 0 is refused with exit `3`.
    #[arg(long, value_name = "N")]
    pub backup_retain: Option<usize>,
    /// Write nothing at all: no cache created, no cache updated, no backup, and
    /// for a command that moves files, no filesystem change.
    ///
    /// Every command accepts this, including the ones that never touch a file
    /// tree. `compare` does write — a folder side updates its own cache as it
    /// resolves — so without this flag there is no way to audit two folders and
    /// leave both caches byte-identical. `compare-self` never writes and ignores
    /// it with a warning.
    ///
    /// The guarantee is that the run *answers the same question*, not that it
    /// does less work: it still stats the tree, still reads cached digests, and
    /// still hashes whatever stat alone cannot settle. Only the writes are gone.
    #[arg(long, default_value_t = false)]
    pub dry_run: bool,
    /// How many file reads and writes may be in flight, and whether the two
    /// sides draw on one counter or two.
    ///
    /// **rw, not io.** The counter governs file *content* reads and writes —
    /// hashing, and a copy's stream plus the verify re-hash of what it wrote. It
    /// does not govern `stat`, which is orders of magnitude cheaper and would
    /// otherwise eat the whole budget on a tree of many small files.
    #[command(flatten)]
    pub rw: RwArgs,
}

/// Concurrency: how many **file reads and writes** may be in flight at once, and
/// whether the two sides draw on one counter or two.
///
/// All four fields are `Option`/`bool` with **no clap default**, rather than
/// `default_value_t`. A clap default is a value the user never typed, and
/// `conflicts_with_all` would then be evaluated against it — whether clap 4 skips
/// `ValueSource::DefaultValue` when detecting conflicts is not something to guess
/// at. `Option` makes "did the user type this" unambiguous and moves the default
/// into `TryFrom<CommonArgs>`, where this crate already validates every other
/// value. The cost is that `--help` prints no `[default: 1]`; the default is in
/// the flag's own doc comment instead, which is where a reader looks.
#[derive(Args, Debug, Clone, Default)]
pub struct RwArgs {
    /// One counter for the whole run: at most N file reads or writes at a time,
    /// counting src and dst together, as if they share a disk.
    ///
    /// **Default 1.** A single disk is the common case and the safe assumption,
    /// and one read at a time is what a spinning disk is actually good at. Raise
    /// it for an SSD, where more concurrent reads do go faster —
    /// `girsync sync --src OLD --dst NEW --rw-threads 4`.
    #[arg(
        long = "rw-threads",
        value_name = "N",
        conflicts_with_all = ["rw_threads_src", "rw_threads_dst", "rw_dual_drive"]
    )]
    pub rw_threads: Option<usize>,

    /// At most N reads **from src** at a time.
    ///
    /// Answering one side only is not a half-measure: it splits the run into two
    /// independent counters, so src being read stops waiting for dst. That is
    /// worth exactly what the hardware allows — and on one physical disk it is a
    /// seek storm rather than a speedup. Give both sides a number if you mean it:
    /// `girsync sync --src OLD --dst NEW --rw-threads-src 2 --rw-threads-dst 2`.
    ///
    /// The side you leave out defaults to 1, not to the number you gave the other.
    #[arg(
        long = "rw-threads-src",
        value_name = "N",
        conflicts_with_all = ["rw_threads", "rw_dual_drive"]
    )]
    pub rw_threads_src: Option<usize>,

    /// At most N writes **to dst** at a time. See `--rw-threads-src` for why
    /// answering one side is not a half-measure.
    ///
    /// Not mutually exclusive with `--rw-threads-src`: giving both is the explicit
    /// form of "the two sides are independent".
    #[arg(
        long = "rw-threads-dst",
        value_name = "N",
        conflicts_with_all = ["rw_threads", "rw_dual_drive"]
    )]
    pub rw_threads_dst: Option<usize>,

    /// src and dst are on **separate physical drives** — shorthand for
    /// `--rw-threads-src 1 --rw-threads-dst 1`.
    ///
    /// Not the same request as `--rw-threads 1`, and the difference is the point:
    /// one permits a single read or write in the entire run, while this permits one
    /// *per side*, so the two trees are hashed at the same time instead of in turn.
    /// A copy still runs one at a time — it needs both permits — so this buys
    /// overlapping hash phases, not overlapping copies.
    ///
    /// **This flag asserts something about your hardware that the tool cannot
    /// check.** Used on a single spinning disk it converts a sequential read/write
    /// pattern into a seek storm, and `--rw-threads 1` will be faster.
    #[arg(
        long = "rw-dual-drive",
        conflicts_with_all = ["rw_threads", "rw_threads_src", "rw_threads_dst"]
    )]
    pub rw_dual_drive: bool,
}

/// One side of a two-sided run, as named on the command line.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustSide {
    /// The `--src` side.
    Src,
    /// The `--dst` side.
    Dst,
}

/// Cache-trust overrides, shared by the two-sided subcommands.
///
/// `update` is absent on purpose: it is defined as a full repopulate, so it
/// never trusts cached digests and has nothing to override.
#[derive(Args, Debug, Clone, Default)]
pub struct TrustArgs {
    /// Rehash this side even when size+mtime match a cached digest. Repeatable;
    /// pass `src`, `dst`, or both. Off by default.
    #[arg(long = "no-trust-cached-hashes", value_name = "SIDE")]
    pub no_trust_cached_hashes: Vec<TrustSide>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Build/refresh the record for a folder (always hashes per --hash-all-of, prunes missing).
    Update {
        #[arg(long)]
        dir: PathBuf,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Compare two sides (each: folder root or girpr-cache* record dir).
    ///
    /// Never modifies the two trees, but a folder side does write its cache as it
    /// resolves. Pass `--dry-run` to leave both caches exactly as they were.
    Compare {
        #[arg(long)]
        src: PathBuf,
        #[arg(long)]
        dst: PathBuf,
        #[command(flatten)]
        trust: TrustArgs,
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Compare a folder against its own cache, writing nothing.
    ///
    /// The record side is `--dir`'s own `girpr-cache`, so this is `compare`
    /// with one argument: report what the cache has drifted from, without
    /// repairing the cache in the process.
    ///
    /// The folder side is scanned with **no cache to consult**, which is what
    /// makes this an audit. A file whose size+mtime still match is rehashed, so
    /// content that changed while preserving both is reported rather than taken
    /// at its recorded digest.
    CompareSelf {
        /// The folder to audit. Its `girpr-cache` is the record side.
        #[arg(long)]
        dir: PathBuf,
        /// Accepted and ignored. The disk side has no cache to distrust, so an
        /// undecided pair is always rehashed and content drift that preserved size
        /// and mtime is already reported.
        #[arg(long, default_value_t = false)]
        no_trust_cached_hashes: bool,
        // `--dry-run` arrives here via `CommonArgs` and is accepted but has no
        // effect: this command opens its record read-only and scans the folder
        // against an in-memory cache, so it already writes nothing.
        // `cmd_compare_self` warns rather than erroring, so a script passing it
        // everywhere does not break here.
        #[command(flatten)]
        common: CommonArgs,
    },
    /// Mirror src folder -> dst folder.
    Sync {
        #[arg(long)]
        src: PathBuf,
        #[arg(long)]
        dst: PathBuf,
        /// Only copy src-only (missing) files; skip content updates.
        #[arg(long, default_value_t = false)]
        missing_only: bool,
        /// Keep dst-only files (default deletes them).
        #[arg(long, default_value_t = false)]
        keep_extra: bool,
        // `--dry-run` arrives via `CommonArgs`. This command threads it into the
        // rename and apply phases too, so it means no cache writes *and* no
        // filesystem change.
        //
        // The `--rw-threads*` family is on `CommonArgs` too, and bounds reads and
        // writes everywhere rather than copies alone — see `RwArgs`.
        #[command(flatten)]
        trust: TrustArgs,
        #[command(flatten)]
        common: CommonArgs,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// The `--log-file-level` help names the build-dependent default the
    /// shared log policy resolves: `debug` in a debug build, `info` in a
    /// release build. A flat "Defaults to `debug`" was wrong for every
    /// release build.
    #[test]
    fn the_log_file_level_help_names_the_build_dependent_default() {
        let help = super::Cli::command().render_long_help().to_string();
        let flat: String = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "In a debug build it defaults one step louder than the console \
                 (`debug`); a release build defaults to `info`, like the console"
            ),
            "--log-file-level help names both build defaults:\n{help}"
        );
        assert!(
            !flat.contains("Defaults to `debug`;"),
            "--log-file-level help must not claim a flat debug default:\n{help}"
        );
    }
}
