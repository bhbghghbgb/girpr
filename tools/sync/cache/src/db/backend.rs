//! Backend setup for the redb cache: the page-cache size, the builder, the
//! shared in-memory registry, and the test-only backend switch.

use redb::{Builder, Database};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};
use tracing::warn;

/// The default redb page-cache size, in MiB.
///
/// redb's default page cache is 1 GiB per handle. Tests run one process per
/// test case (nextest), so parallel tests each reserve that much virtual
/// memory and exhaust this machine's commit limit. Keep it small so they fit.
pub(crate) const DEFAULT_CACHE_SIZE_MIB: usize = 64;

/// The environment variable that names the page-cache size, in MiB.
const CACHE_SIZE_ENV: &str = "GIRSYNC_CACHE_SIZE_MIB";

/// The page-cache size, in MiB, that every redb handle in this process gets.
///
/// Resolved **once per process**: the variable is read the first time a
/// handle is opened and never again, so every handle in a run gets the same
/// budget and the answer cannot change under a running process.
///
/// A value that names no usable size falls back to
/// [`DEFAULT_CACHE_SIZE_MIB`] and says so, once, through the tracing
/// subscriber if one is listening. An unset variable is not a mistake and is
/// not reported.
pub(crate) fn cache_size_mib() -> usize {
    static SIZE: OnceLock<usize> = OnceLock::new();
    *SIZE.get_or_init(|| {
        let raw = std::env::var(CACHE_SIZE_ENV).ok();
        match parse_cache_size_mib(raw.as_deref()) {
            Some(mib) => mib,
            None => {
                if let Some(text) = raw.as_deref() {
                    warn!(
                        value = %text,
                        default_mib = DEFAULT_CACHE_SIZE_MIB,
                        "cache size names no usable MiB count; using the default"
                    );
                }
                DEFAULT_CACHE_SIZE_MIB
            }
        }
    })
}

/// The page-cache size, in MiB, that a raw value names, if it names one.
///
/// `None` when the value names no usable size: it is absent, it is blank, it
/// is not a whole number of MiB, or it is zero. Zero is refused because a
/// cache with no room is not a cache; the caller answers
/// [`DEFAULT_CACHE_SIZE_MIB`] for a `None`, and says so.
///
/// A count too large for the platform to address is **saturated** to the
/// largest one it can, rather than refused: the user asked for a lot of
/// memory, and the machine has a lot.
///
/// Pure: it takes the value and answers, so it can be tested without touching
/// the process's environment.
fn parse_cache_size_mib(raw: Option<&str>) -> Option<usize> {
    let text = raw?.trim();
    let mib = text.parse::<u128>().ok()?;
    if mib == 0 {
        return None;
    }
    // The builder multiplies the MiB count into bytes, so the count is capped
    // at the largest one whose bytes still fit in a `usize`: the
    // multiplication that follows then cannot overflow on any platform.
    let max_mib = usize::MAX / (1024 * 1024);
    let mib = usize::try_from(mib).unwrap_or(max_mib);
    Some(mib.min(max_mib))
}

/// A [`redb::Database`] builder with the page-cache size applied, so every redb
/// open in this crate sets the cache size from one place instead of repeating
/// `.set_cache_size` at each call site.
pub(crate) fn redb_builder() -> Builder {
    let mut b = Database::builder();
    b.set_cache_size(cache_size_mib() * 1024 * 1024);
    b
}

/// A cache the test backend shares between every open of one path.
///
/// The database is shared so the rows a command wrote are still there for
/// the next command that opens the same path. The read counter is shared
/// for the same reason: the count belongs to the **cache**, so a handle
/// opened later can say what an earlier one did.
#[derive(Clone)]
pub(crate) struct SharedCache {
    /// The database every open of this path talks to.
    pub db: Arc<Database>,
    /// The entries-table reads this cache has served.
    ///
    /// The count answers "how many reads did this cache serve?" — the seam a
    /// test uses to tell a single batched read from one transaction per key.
    /// Public because girsync's own tests reach it through the crate boundary.
    ///
    /// **One counter, shared by every handle on this path.** That is what
    /// makes the figure the *cache's* count: a handle opened after a run can
    /// say what that run's handle did. A file-backed cache reaches the same
    /// answer without sharing anything — redb locks a writable database
    /// exclusively, so the read/write handle on a cache file excludes every
    /// other handle on that file, and that handle's own fresh counter is
    /// already the cache's count.
    ///
    /// **Where the filesystem can lock a file at all.** redb skips the lock
    /// entirely on a filesystem that cannot lock one, so there another handle
    /// can be open on the same file, and the count is then that handle's own
    /// reads and nothing more.
    ///
    /// A handle on the shared backend holds this very counter; the handle's
    /// side of it is `CacheDb::reads`.
    pub reads: Arc<AtomicU64>,
}

/// The path-keyed in-memory caches tests share across calls.
///
/// One process is one test under `cargo nextest`, so this grows to at most the
/// caches a single test opened and is released with the process.
pub(crate) fn memory_registry() -> &'static Mutex<HashMap<PathBuf, SharedCache>> {
    static CACHES: OnceLock<Mutex<HashMap<PathBuf, SharedCache>>> = OnceLock::new();
    CACHES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Test-only switch: which backend a folder cache is opened against.
///
/// `File` (the default, and the only one production ever uses) opens the
/// real `<root>/girpr-cache` redb file. `Memory` serves
/// [`super::CacheDb::open_temp`] instead, so semantic tests that assert sync
/// results — not the cache file itself — pay no 1 MB create + fsync per
/// command. Deliberately not exposed on the CLI; the `GIRSYNC_TEST_CACHE`
/// variable is resolved at command start, when the run's options are
/// built, and every later reader asks for the field that resolution
/// produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TestCacheBackend {
    #[default]
    File,
    Memory,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every cache-size promise, asserted in one process. The parsing cases
    /// are pure and nextest gives each test its own process, so folding them
    /// keeps the same coverage while paying the binary load once instead of
    /// eight times.
    #[test]
    fn cache_size_parsing_keeps_every_promise() {
        // An unset variable names no size: there is nothing to use and nothing
        // to complain about.
        assert_eq!(parse_cache_size_mib(None), None, "unset variable");

        // A whole number of MiB is taken as it stands.
        for (raw, expected) in [("8", Some(8)), (" 128 ", Some(128)), ("1", Some(1))] {
            assert_eq!(
                parse_cache_size_mib(Some(raw)),
                expected,
                "{raw:?} is a whole number of MiB"
            );
        }

        // Zero is a number, and it is not a cache size: a page cache with no
        // room holds nothing.
        for raw in ["0", " 0 "] {
            assert_eq!(parse_cache_size_mib(Some(raw)), None, "{raw:?} is zero");
        }

        // Anything that is not a count of MiB names no size, rather than
        // panicking on the way to a number.
        for raw in ["", "   ", "eight", "8MiB", "-1", "8.5"] {
            assert_eq!(
                parse_cache_size_mib(Some(raw)),
                None,
                "{raw:?} is not a count of MiB"
            );
        }

        // A count too large for the platform is saturated, not refused: the
        // byte count the builder computes is the thing that must not overflow.
        // The largest count of MiB whose bytes still fit a `usize`.
        let max_mib = usize::MAX / (1024 * 1024);
        for huge in [u128::from(u64::MAX), u128::MAX, u128::MAX / 3] {
            let saturated = parse_cache_size_mib(Some(&huge.to_string()));
            assert_eq!(saturated, Some(max_mib), "{huge} MiB");
            // The multiplication the builder does is the thing that would
            // overflow, so it is the thing that is checked.
            assert!(
                saturated.unwrap().checked_mul(1024 * 1024).is_some(),
                "{huge} MiB saturates without overflowing the builder"
            );
        }

        // A count past what a `u128` holds is not a number this crate can read,
        // so it names no size — the same answer as a typo, and the same
        // fallback.
        let too_big = "340282366920938463463374607431768211456";
        assert_eq!(parse_cache_size_mib(Some(too_big)), None, "{too_big} MiB");

        // The default page-cache size, stated as the number it is. The reason
        // for the number is on the constant; what this case pins is the value,
        // so a change to it has to be a deliberate one.
        assert_eq!(DEFAULT_CACHE_SIZE_MIB, 64, "the default is 64 MiB");

        // The size a process uses is the one the variable names, or the
        // default. Stated against whatever the environment holds, so the case
        // says the same thing whatever the caller set.
        let raw = std::env::var(CACHE_SIZE_ENV).ok();
        let expected = parse_cache_size_mib(raw.as_deref()).unwrap_or(DEFAULT_CACHE_SIZE_MIB);
        assert_eq!(
            cache_size_mib(),
            expected,
            "resolved size follows {CACHE_SIZE_ENV}"
        );
    }
}
