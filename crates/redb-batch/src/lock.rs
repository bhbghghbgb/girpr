//! The sidecar lock: a non-blocking OS lock on a small file beside the
//! database, never on the database file itself.
//!
//! redb locks a database with byte ranges and — on Windows — a blocking
//! whole-file lock can cover the byte it retries on, so a second open
//! would wait inside redb instead of being refused. A sidecar that only
//! the caller locks keeps the fail-fast behaviour independent of redb's
//! internals: the sidecar is taken first, and a holder elsewhere answers
//! `Taken` at once here, before redb is ever opened.
//!
//! The sidecar is empty — the lock is the whole of what it says, and an
//! empty file leaves nothing to go stale. The OS drops the lock when the
//! process ends, including when it is killed, so a sidecar left by a dead
//! run does not claim the database for good.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// Suffix that turns a database's file name into its lock sidecar's name.
pub const LOCK_SUFFIX: &str = "-lock";

/// The path of the lock sidecar for the database at `db_path`.
pub fn sidecar_path(db_path: &Path) -> PathBuf {
    let mut name = db_path.file_name().unwrap_or_default().to_os_string();
    name.push(LOCK_SUFFIX);
    db_path.with_file_name(name)
}

/// What a non-blocking attempt to take a sidecar lock found.
pub enum SidecarLock {
    /// The lock is ours, held for as long as the guard is alive.
    Held(File),
    /// Another open holds it: the caller must refuse immediately.
    Taken,
    /// This filesystem has no file locking, so there is no marker to take.
    Unsupported,
    /// A non-creating probe found no sidecar file at all. Nothing is held —
    /// and nothing was created — which callers read as "free": a writer
    /// always creates the sidecar before it can hold anything.
    Absent,
}

/// Try to take the sidecar lock for `db_path` without waiting, exclusively
/// unless `shared`.
///
/// When `create` is set the sidecar is created if absent; a probe that
/// must not write passes `create = false` and gets [`SidecarLock::Absent`]
/// for a missing file instead of creating one. `WouldBlock` means another
/// open holds it; an unsupported lock means the filesystem has no marker
/// to speak of, in which case the caller proceeds without one.
pub fn try_lock_sidecar(db_path: &Path, shared: bool, create: bool) -> io::Result<SidecarLock> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(sidecar_path(db_path))
    {
        Ok(file) => file,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => {
            return Ok(SidecarLock::Absent);
        }
        Err(e) => return Err(e),
    };
    match if shared {
        file.try_lock_shared()
    } else {
        file.try_lock()
    } {
        Ok(()) => Ok(SidecarLock::Held(file)),
        Err(TryLockError::WouldBlock) => Ok(SidecarLock::Taken),
        Err(TryLockError::Error(e)) if e.kind() == io::ErrorKind::Unsupported => {
            Ok(SidecarLock::Unsupported)
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch database path whose parent directory is removed on drop,
    /// after every lock guard taken from it has dropped (declared later,
    /// dropped earlier).
    struct TempDb(PathBuf);

    impl std::ops::Deref for TempDb {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    fn temp_db(name: &str) -> TempDb {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "girpr-redb-batch-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TempDb(dir.join("record.redb"))
    }

    #[test]
    fn the_sidecar_is_named_after_the_database() {
        assert_eq!(
            sidecar_path(Path::new("root/sub/record.redb")),
            PathBuf::from("root/sub/record.redb-lock")
        );
    }

    #[test]
    fn a_second_exclusive_acquire_is_refused_while_the_first_is_held() {
        let db = temp_db("exclusive");
        let first = try_lock_sidecar(&db, false, true).unwrap();
        assert!(
            matches!(first, SidecarLock::Held(_)),
            "the first acquire holds"
        );
        assert!(
            matches!(
                try_lock_sidecar(&db, false, true).unwrap(),
                SidecarLock::Taken
            ),
            "a second exclusive acquire is refused"
        );
        assert!(
            matches!(
                try_lock_sidecar(&db, true, true).unwrap(),
                SidecarLock::Taken
            ),
            "a shared acquire is refused by an exclusive holder"
        );
    }

    #[test]
    fn shared_acquires_coexist_and_a_later_exclusive_one_is_refused() {
        let db = temp_db("shared");
        let first = try_lock_sidecar(&db, true, true).unwrap();
        let second = try_lock_sidecar(&db, true, true).unwrap();
        assert!(matches!(first, SidecarLock::Held(_)));
        assert!(matches!(second, SidecarLock::Held(_)));
        assert!(matches!(
            try_lock_sidecar(&db, false, true).unwrap(),
            SidecarLock::Taken
        ));
    }

    #[test]
    fn the_lock_is_released_when_its_guard_is_dropped() {
        let db = temp_db("drop");
        drop(try_lock_sidecar(&db, false, true).unwrap());
        assert!(matches!(
            try_lock_sidecar(&db, false, true).unwrap(),
            SidecarLock::Held(_)
        ));
    }

    /// A probe that must not write creates nothing: an absent sidecar is
    /// answered `Absent`, and the file is still absent afterwards.
    #[test]
    fn a_non_creating_probe_creates_no_sidecar() {
        let db = temp_db("probe");
        assert!(!sidecar_path(&db).exists());
        assert!(matches!(
            try_lock_sidecar(&db, false, false).unwrap(),
            SidecarLock::Absent
        ));
        assert!(
            !sidecar_path(&db).exists(),
            "the probe must not create the sidecar it only asks about"
        );
    }
}
