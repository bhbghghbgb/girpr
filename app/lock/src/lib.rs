//! The single-writer lock.
//!
//! Two `girpr` runs against one install can write conflicting bytes into the
//! same file — different `--audio` or `--include` plans, or a `discard` that
//! deletes a file the other run has open — and neither run can know about the
//! other.
//!
//! The lock is an **OS advisory lock** on a file at the install root:
//! `{game_dir}/girpr.lock`, where `game_dir` is the canonical install
//! directory. Every run that mutates the install takes it, regardless of the
//! path scope, so a scoped run cannot write beside an unscoped one.
//!
//! The file lives inside the install on purpose. Its location is derived
//! from the target itself, so every process computes the same path: there is
//! no per-process temp directory to diverge between shells, services and
//! sandboxes, and no hash of the path for two installs to collide on (or for
//! another local user to predict and pre-hold in a shared temp directory —
//! pre-holding now needs write access to the install). A process that
//! already has write access to the install can still hold the lock and make
//! other runs refuse (exit 3); that is inherent to an advisory lock and is
//! the residual denial-of-service surface. The canonical form is required:
//! when the install directory cannot be canonicalized, taking the lock fails
//! rather than keying a file by whatever spelling this run happened to use.
//! Runs of older builds lock a hashed file in the temp directory instead, so
//! an old and a new build running at the same time do not exclude each other;
//! the exclusion only holds between builds that share this location rule.
//!
//! The open handle holds the lock: the OS releases it when the process dies,
//! so a killed run never leaves a wall-clock wait behind. The file body names
//! the pid and the time it was taken, so a refusal can usually name the run to
//! look at. An exclusive lock can hide that body on some platforms; the
//! refusal then says the body is unreadable instead of inventing a pid. A
//! leftover file with no holder is harmless: the next `try_lock`
//! succeeds and overwrites its body. `Drop` only releases the handle; it never
//! removes the file, because deleting it after unlocking would let a second and
//! a third run hold two different files for the same install at once. The
//! install's own files-cleanup keeps this name, so a run never deletes the
//! file it holds; deleting it from outside while a run holds it would break
//! the exclusion the same way a temp-directory cleaner unlinking a held file
//! would, and is a residual of any path-based lock.
//!
//! Read-only runs (`--check-only`, `--dry-run`, `--print-plan`) take no lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The lock file at the install root. The files-cleanup keeps this name so a
/// run never deletes the file it holds.
pub const LOCK_FILE: &str = "girpr.lock";

/// A held lock. The open handle is what excludes; dropping it unlocks.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    file: File,
}

impl Lock {
    /// Take the lock, or say why it could not be taken.
    ///
    /// The refusal names the file and the holder from its body, because the
    /// person hitting it wants to know *which* run to look at. An exclusive
    /// lock can only be held by a live process, so there is no staleness
    /// rule: the OS releases a dead owner's handle.
    pub fn acquire(game_dir: &Path) -> Result<Lock> {
        Self::acquire_at(lock_path(game_dir)?)
    }

    /// Take the lock for a game dir already known to be canonical.
    ///
    /// The repair facade resolves `game_dir` before it reaches this call, so
    /// recomputing the canonical form inside [`lock_path`] would touch the
    /// filesystem again before the lock is held. This form skips that step;
    /// callers that only have a path spelling must use [`acquire`](Self::acquire).
    pub fn acquire_canonical(game_dir: &Path) -> Result<Lock> {
        Self::acquire_at(lock_path_for_canonical(game_dir))
    }

    /// The implementation, with the path injected so tests can take two
    /// locks for one install without depending on the global temp directory.
    fn acquire_at(path: PathBuf) -> Result<Lock> {
        let (mut file, created) =
            open_lock_file(&path).with_context(|| format!("open lock file {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(held(&path)),
            Err(TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("lock {}", path.display()));
            }
        }
        // The contents are for a human: which process holds it, and since
        // when. A lock whose body cannot be written is still a lock — the
        // open handle and its OS lock are what exclude. A file we did not
        // create is only rewritten when its body is already one of ours; an
        // arbitrary file (or a symlink target) is never truncated.
        write_body(&path, &mut file, created)?;
        Ok(Lock { path, file })
    }

    /// The lock file's path (at the install root).
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Does a run with these read-only flags mutate the install and therefore
/// need the lock?
///
/// `check_only` is already part of `readonly`, but stating it keeps the
/// contract explicit. `--purge-only` is not read-only and does take the lock.
pub fn takes_lock(readonly: bool, check_only: bool, print_plan: bool) -> bool {
    !readonly && !check_only && !print_plan
}

/// Where the lock for `game_dir` lives: at the root of the canonical install
/// directory, so every spelling of the same install agrees and no
/// per-process location (such as the temp directory each process inherits)
/// can split one install across two lock files.
///
/// The canonical form is required. When `game_dir` cannot be canonicalized
/// this fails instead of falling back to the spelling as given, which would
/// key different spellings of a missing install to different files.
pub fn lock_path(game_dir: &Path) -> Result<PathBuf> {
    let canonical = game_dir
        .canonicalize()
        .with_context(|| format!("canonicalize game dir {}", game_dir.display()))?;
    Ok(lock_path_for_canonical(&canonical))
}

/// Where the lock for an **already-canonical** game dir lives.
///
/// `game_dir` must be the canonical form: the lock path is the given
/// directory joined with [`LOCK_FILE`], so two spellings of one install must
/// already have been folded into one before reaching here. The repair facade
/// satisfies that by canonicalizing once per phase and passing the result on;
/// other callers use [`lock_path`].
pub fn lock_path_for_canonical(game_dir: &Path) -> PathBuf {
    game_dir.join(LOCK_FILE)
}

impl Drop for Lock {
    fn drop(&mut self) {
        // The OS handle is the exclusion; releasing it lets the next run in.
        // The file is deliberately left behind. Removing it after unlocking
        // would race a run that opens the same path between our unlock and our
        // delete: it holds the old file while a third run creates a new one,
        // and both then think they are the single writer. A leftover unlocked
        // file is harmless because the next `try_lock` succeeds.
        let _ = self.file.unlock();
    }
}

/// Open the lock file without creating or truncating anything unexpected.
///
/// A fresh file is claimed with `create_new`, which refuses to follow a
/// dangling symlink into a new target. An existing path is opened read/write
/// without create, so a pre-created symlink cannot make us create its target,
/// and nothing is truncated at open time. The bool reports whether this call
/// created the file, the only case where the body is certainly ours.
fn open_lock_file(path: &Path) -> io::Result<(File, bool)> {
    // Bounded: an existing file may vanish between the two opens, but only a
    // hostile or broken process keeps doing that.
    for _ in 0..3 {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(file) => return Ok((file, true)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                match OpenOptions::new().read(true).write(true).open(path) {
                    Ok(file) => return Ok((file, false)),
                    // The path still exists (for example a dangling symlink)
                    // but cannot be opened without creating its target.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        if std::fs::symlink_metadata(path).is_ok() {
                            return Err(e);
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("lock file kept changing while opening it"))
}

/// May this run rewrite the body of the lock file?
///
/// A file we created is ours. An existing file is only ours if the *open
/// handle* is a regular file with exactly one name, the path still names that
/// same file, and the body already carries a lock body or is empty. Anything
/// else is left exactly as it is, except for the two shapes that would make the
/// check unsound: a second name for the file (a hard link, which may be a user
/// file that merely looks like ours) and a path that changed after the handle
/// was opened (a symlink swapped for a regular file, say). Those are refused
/// with an error rather than guessed at, because rewriting through the handle
/// would reach a file the path check was meant to protect.
///
/// The check is on the handle, not only on the path, so a path swapped between
/// `open` and this call cannot make a different file pass. On a platform that
/// cannot report the link count or file identity, the body is left alone.
fn may_write_body(path: &Path, file: &mut File, created: bool) -> Result<bool> {
    if created {
        return Ok(true);
    }
    // One read of the open handle supplies the file type, the link count and
    // the identity. Reading them together keeps the three answers from one
    // instant, and a later path read cannot make the handle answer twice.
    let open = girpr_fs_identity::handle_facts(file)
        .with_context(|| format!("inspect open lock file {}", path.display()))?;
    if !open.regular_file {
        return Ok(false);
    }
    // Read the body through the handle before deciding anything about the
    // path. A body that is already foreign is left alone even when the file is
    // shared: no write means no reason to refuse the run.
    if file.seek(SeekFrom::Start(0)).is_err() {
        return Ok(false);
    }
    let mut head = [0u8; 8];
    let Ok(read) = file.read(&mut head) else {
        return Ok(false);
    };
    if read != 0 && !head[..read].starts_with(b"pid=") {
        return Ok(false);
    }
    match open.links {
        Some(1) => {}
        Some(names) => return Err(unexpected_names(path, names)),
        // The platform cannot tell us whether another name exists: leave the
        // body alone rather than truncate a file that may be shared.
        None => return Ok(false),
    }
    let other = match path_facts(path) {
        Some(facts) => facts,
        None => return Ok(false),
    };
    if !other.regular_file {
        return Ok(false);
    }
    match (open.identity, other.identity) {
        (Some(open), Some(other)) if open == other => {}
        (Some(_), Some(_)) => bail!(
            "lock file {} no longer names the file that was opened; refusing to \
             overwrite a file the path check was meant to protect",
            path.display()
        ),
        // Same platform limitation as the link count: keep the body as it is.
        _ => return Ok(false),
    }
    Ok(true)
}

/// Write the lock body as one guarded sequence: check, truncate through the
/// verified handle, then re-verify.
///
/// The body is formatted before the check so the check and the truncate are
/// adjacent syscalls. A file this call created skipped that check, so it
/// gets the same re-verification before the truncate instead.
/// [`verify_body_still_ours`] also runs after the write, so a second name
/// (or a swapped path) that appeared during the write refuses the run
/// instead of leaving this holder's pid body reachable under a name the
/// guard never approved. A name created in the narrow window between the
/// last check and the truncate still receives the write before the
/// post-write re-verify can see it; that re-verify at least refuses to
/// proceed as the single writer, and creating such a name needs write
/// access to the directory the lock file lives in.
fn write_body(path: &Path, file: &mut File, created: bool) -> Result<()> {
    let body = format!(
        "pid={}\nstarted={}\n",
        std::process::id(),
        girpr_time::rfc3339_now()
    );
    if !may_write_body(path, file, created)? {
        return Ok(());
    }
    if created {
        // A file this call created skipped the check above, so give the
        // truncate the same identity re-verification first: a second name
        // that appeared since `create_new` refuses the run here, before any
        // byte is written through the shared file.
        verify_body_still_ours(path, file)?;
    }
    if file.set_len(0).is_ok() && file.seek(SeekFrom::Start(0)).is_ok() {
        let _ = file.write_all(body.as_bytes());
    }
    verify_body_still_ours(path, file)
}

/// Re-read the handle and the path after a body write.
///
/// The handle must still name a regular file with exactly one name, and —
/// where both sides can report an identity — the path must still name that
/// same file without following a reparse point. Facts a platform cannot
/// report are skipped here: [`may_write_body`] already declined to write on
/// an existing file when they were missing, and a file this call created is
/// the one case with nothing to compare against.
fn verify_body_still_ours(path: &Path, file: &File) -> Result<()> {
    let open = girpr_fs_identity::handle_facts(file)
        .with_context(|| format!("inspect open lock file {}", path.display()))?;
    if let Some(names) = open.links
        && names != 1
    {
        return Err(unexpected_names(path, names));
    }
    if let Some(other) = path_facts(path)
        && let (Some(open), Some(other)) = (open.identity, other.identity)
        && open != other
    {
        bail!(
            "lock file {} no longer names the file that was opened; refusing to \
             overwrite a file the path check was meant to protect",
            path.display()
        );
    }
    Ok(())
}

/// The refusal for a lock file with an unexpected number of names.
///
/// One name is the only count this check can rewrite. Two or more mean a hard
/// link, whose bytes are reachable under another path; zero means the handle
/// names a file the path no longer reaches. Neither is safe to truncate.
fn unexpected_names(path: &Path, names: u64) -> anyhow::Error {
    if names == 0 {
        anyhow::anyhow!(
            "lock file {} has no remaining names; refusing to overwrite a file \
             that may also be one of the user's",
            path.display()
        )
    } else {
        anyhow::anyhow!(
            "lock file {} has {names} names (hard links); refusing to overwrite \
             a file that may also be one of the user's",
            path.display()
        )
    }
}

/// The path-side facts the body guard compares with the open handle.
///
/// The path is read once and that one read answers both questions: is it a
/// regular file, and which file is it? A path swapped for a symlink after
/// `open` must not be read as its target, so the read does not follow a
/// reparse point. `None` means the platform cannot answer at all, so the
/// caller must not treat the unknown as a match.
struct PathFacts {
    regular_file: bool,
    identity: Option<girpr_fs_identity::IdentityFacts>,
}

/// The identity facts of the path itself, not of anything it points at.
#[cfg(unix)]
fn path_facts(path: &Path) -> Option<PathFacts> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(PathFacts {
        regular_file: meta.file_type().is_file(),
        identity: girpr_fs_identity::facts_of_metadata(&meta),
    })
}

#[cfg(windows)]
fn path_facts(path: &Path) -> Option<PathFacts> {
    use std::os::windows::fs::OpenOptionsExt;

    // Ask for the reparse point itself, not what it points at: if the path was
    // swapped for a symlink after `open`, the two identities must not match.
    // The handle's metadata answers the regular-file question from the same
    // read, so there is no separate `symlink_metadata` call to repeat.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let other = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    Some(PathFacts {
        regular_file: other.metadata().ok()?.is_file(),
        identity: girpr_fs_identity::facts_of(&other),
    })
}

#[cfg(not(any(unix, windows)))]
fn path_facts(_path: &Path) -> Option<PathFacts> {
    None
}

/// The refusal for a lock that a live process holds.
fn held(path: &Path) -> anyhow::Error {
    match read_held_body(path) {
        Some(body) => {
            let pid = pid_field(&body);
            match started_field(&body) {
                Some(started) => anyhow::anyhow!(
                    "another girpr run holds {} (pid {}, started {}); refusing to run",
                    path.display(),
                    pid,
                    started
                ),
                None => anyhow::anyhow!(
                    "another girpr run holds {} (pid {}); refusing to run",
                    path.display(),
                    pid
                ),
            }
        }
        None => anyhow::anyhow!(
            "another girpr run holds {} (its body is unreadable, possibly because \
             an exclusive lock hides it); refusing to run",
            path.display()
        ),
    }
}

/// How much of a held lock's body the refusal reads. A body this module
/// writes is two short lines; anything beyond this cap is not ours to parse,
/// and the cap keeps a planted huge file (or a symlink swapped in after the
/// type check) from forcing an unbounded read on the refusal path.
const HELD_BODY_MAX: u64 = 4096;

/// Read the head of a held lock's body without following a link to it.
///
/// The path must name a regular file itself — a symlink, directory or any
/// other shape reads as unreadable rather than being followed. The read is
/// bounded by [`HELD_BODY_MAX`] even if the path is swapped in between the
/// check and the open. `None` covers every failure, including a platform
/// that cannot report the path facts: the refusal then simply cannot name
/// the holder, which is display-only information.
fn read_held_body(path: &Path) -> Option<String> {
    let facts = path_facts(path)?;
    if !facts.regular_file {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(HELD_BODY_MAX).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The `pid` field, echoed only when it is a plain decimal process id.
///
/// The body of a held lock may have been written by anyone who could create
/// the file, so its text is display-only: anything that is not digits is
/// reported as an unknown holder instead of being spelled out.
fn pid_field(body: &str) -> &str {
    field(body, "pid")
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 10
                && value.bytes().all(|byte| byte.is_ascii_digit())
        })
        .unwrap_or("?")
}

/// The `started` field, echoed only when it has the shape of the timestamp
/// this module writes: digits and the RFC 3339 separators of
/// [`girpr_time::rfc3339_now`], at most that spelling's length. Anything
/// else is omitted from the refusal rather than repeated.
fn started_field(body: &str) -> Option<&str> {
    field(body, "started").filter(|value| {
        !value.is_empty()
            && value.len() <= 40
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'T' | b'Z' | b':' | b'-' | b'+' | b'.'))
    })
}

/// One `name=value` field from a lock body.
fn field<'a>(body: &'a str, name: &str) -> Option<&'a str> {
    body.lines().find_map(|line| {
        line.strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('='))
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use girpr_util_path::symlink_support::require_symlink;
    #[cfg(unix)]
    use girpr_util_path::symlink_support::{
        require_symlink, symlink_fixture_decision, try_symlink_dir,
    };
    use girpr_util_path::test_support::FixtureRefusal;

    /// Removes a lock file when the case ends.
    ///
    /// A real run deliberately leaves an unlocked lock file behind so a racing
    /// opener cannot be unlinked. A test is not a run another test can race, and
    /// the shared temp directory would otherwise collect one file per case (and
    /// a dangling symlink from the symlink case). Declare the guard before the
    /// lock so it drops after it, while the file is no longer open on Windows.
    struct LockFileGuard(PathBuf);

    impl LockFileGuard {
        fn new(path: PathBuf) -> Self {
            Self(path)
        }
    }

    impl Drop for LockFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// Reusing an already-canonical path must pick the same lock file as the
    /// canonicalizing form. A mismatch would split runs of one install across
    /// two locks, so the fast path is pinned against the full one.
    #[test]
    fn lock_path_for_canonical_agrees_with_lock_path() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "canonical");
        let canonical = dir.canonicalize().unwrap();
        assert_eq!(
            lock_path_for_canonical(&canonical),
            lock_path(&canonical).expect("the install dir canonicalizes")
        );
    }

    #[test]
    fn a_fresh_lock_excludes_a_second_run() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "fresh");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        let lock = Lock::acquire(&dir).expect("the first run takes the lock");
        assert!(lock.path().exists());
        // The lock lives at the root of the canonical install dir, so every
        // process computes the same path for it.
        let canonical = dir.canonicalize().unwrap();
        assert_eq!(lock.path(), canonical.join(LOCK_FILE).as_path());
        let name = lock.path().file_name().unwrap().to_string_lossy();
        assert_eq!(name, LOCK_FILE, "{name}");
        // The second run is refused, and the refusal names the file.
        let err = Lock::acquire(&dir).expect_err("the second run is refused");
        let msg = format!("{err:#}");
        assert!(
            msg.contains(lock.path().to_string_lossy().as_ref()),
            "{msg}"
        );
        // An exclusive OS lock can hide the body from another process (on
        // Windows it does); the refusal says so rather than inventing a pid.
        assert!(
            msg.contains(&std::process::id().to_string()) || msg.contains("body is unreadable"),
            "{msg}"
        );
        // The lock is released when it is dropped, and the file is left for
        // the next run to reuse rather than unlinked under a racing opener.
        drop(lock);
        assert!(
            path.exists(),
            "the unlocked file is left in place, not removed"
        );
        // And the next run takes it.
        let lock = Lock::acquire(&dir).expect("the lock is free again");
        assert_eq!(lock.path(), path);
    }

    #[test]
    fn a_junk_body_names_an_unknown_holder() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "body");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::write(&path, "not a pid at all").unwrap();
        let msg = format!("{:#}", held(&path));
        assert!(msg.contains("pid ?"), "an unknown holder is named: {msg}");
    }

    #[test]
    fn an_unreadable_body_says_so() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "unreadable");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        let msg = format!("{:#}", held(&path));
        // The body may be hidden while the holder owns the file; the refusal
        // must say that rather than claim a pid it cannot read.
        assert!(msg.contains("body is unreadable"), "{msg}");
        assert!(msg.contains("an exclusive lock hides it"), "{msg}");
        assert!(msg.contains("refusing to run"), "{msg}");
        assert!(msg.contains(path.to_string_lossy().as_ref()), "{msg}");
    }

    #[test]
    fn attacker_controlled_body_text_is_not_echoed() {
        // The body is whoever created the file, so a pid that is not decimal
        // and a started stamp with anything but timestamp characters (here a
        // terminal escape) must not be spelled out in the refusal.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "attacker_body");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::write(&path, "pid=../../evil\nstarted=\u{1b}[31mboom\n").unwrap();
        let msg = format!("{:#}", held(&path));
        assert!(msg.contains("pid ?"), "an undecimal pid is unknown: {msg}");
        assert!(!msg.contains("evil"), "the pid text is not echoed: {msg}");
        assert!(
            !msg.contains("boom"),
            "the started text is not echoed: {msg}"
        );
        assert!(
            !msg.contains('\u{1b}'),
            "no escape reaches the display: {msg}"
        );
        assert!(!msg.contains("started"), "no started stamp is named: {msg}");
    }

    #[test]
    fn a_huge_body_is_named_from_its_head_only() {
        // A multi-megabyte body must not be read whole merely to refuse the
        // run: the refusal names the holder from the bounded head it reads.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "huge_body");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        let mut body = b"pid=424242\nstarted=2026-10-14T10:15:00+00:00\n".to_vec();
        body.resize(1024 * 1024, b'x');
        std::fs::write(&path, &body).unwrap();
        let msg = format!("{:#}", held(&path));
        assert!(msg.contains("pid 424242"), "{msg}");
        assert!(msg.contains("started 2026-10-14T10:15:00+00:00"), "{msg}");
        assert!(
            msg.len() < 512,
            "the refusal stays a one-line message, not the body: {} bytes",
            msg.len()
        );
    }

    /// A lock path that is a symlink to a large file must read as unreadable,
    /// not be followed into its target.
    ///
    /// The case needs a symlink, and a host that provably refuses one cannot
    /// confirm the refusal, so the case is skipped with the reason rather
    /// than failed — unless `GIRPR_TEST_REQUIRE_SYMLINK` says it must run.
    /// Every other failure is a broken test environment and fails loudly.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_lock_path_is_not_followed_for_the_refusal() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "held_symlink");
        let target = dir.join("big.txt");
        let mut body = b"pid=424242\n".to_vec();
        body.resize(1024 * 1024, b'x');
        std::fs::write(&target, &body).unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        if let Err(e) = try_symlink_dir(&target, &path) {
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }
        let msg = format!("{:#}", held(&path));
        assert!(msg.contains("body is unreadable"), "{msg}");
        assert!(
            !msg.contains("424242"),
            "the symlink target's pid is not read: {msg}"
        );
    }

    /// A lock path that is a symlink to a large file must read as unreadable,
    /// not be followed into its target.
    ///
    /// The case needs a file symlink, which Windows without developer mode
    /// refuses. A proven host refusal skips (or fails when
    /// `GIRPR_TEST_REQUIRE_SYMLINK` is set); every other failure is a broken
    /// environment and fails loudly.
    #[cfg(windows)]
    #[test]
    fn a_symlinked_lock_path_is_not_followed_for_the_refusal() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "held_symlink");
        let target = dir.join("big.txt");
        let mut body = b"pid=424242\n".to_vec();
        body.resize(1024 * 1024, b'x');
        std::fs::write(&target, &body).unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        if let Err(e) = std::os::windows::fs::symlink_file(&target, &path) {
            if matches!(e.raw_os_error(), Some(1314) | Some(1201)) {
                girpr_util_path::test_support::skip_fixture_refusal(
                    FixtureRefusal::Host,
                    "a file symlink",
                    "GIRPR_TEST_REQUIRE_SYMLINK",
                    e,
                    require_symlink(),
                );
                return;
            }
            panic!("could not create the test file symlink: {e}");
        }
        let msg = format!("{:#}", held(&path));
        assert!(msg.contains("body is unreadable"), "{msg}");
        assert!(
            !msg.contains("424242"),
            "the symlink target's pid is not read: {msg}"
        );
    }

    #[test]
    fn different_game_dirs_do_not_conflict() {
        let one = girpr_tempdir::TempDir::new("girpr_test_lock", "dir_one");
        let two = girpr_tempdir::TempDir::new("girpr_test_lock", "dir_two");
        let _clean_one =
            LockFileGuard::new(lock_path(&one).expect("the install dir canonicalizes"));
        let _clean_two =
            LockFileGuard::new(lock_path(&two).expect("the install dir canonicalizes"));
        let first = Lock::acquire(&one).expect("the first install is locked");
        let second = Lock::acquire(&two).expect("another install is independent");
        assert_ne!(first.path(), second.path());
    }

    #[test]
    fn dropping_releases_the_lock_and_keeps_the_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "release");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        {
            let lock = Lock::acquire(&dir).expect("the lock is taken");
            assert_eq!(lock.path(), path);
        }
        assert!(
            path.exists(),
            "the file is left behind so an opener cannot be unlinked"
        );
        let _again = Lock::acquire(&dir).expect("the OS released the lock");
    }

    #[test]
    fn a_file_left_by_a_dead_run_does_not_block() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "dead");
        // A killed run leaves its body behind, but the OS has released the
        // handle: there is no mtime rule and no wall-clock wait.
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::write(&path, "pid=1\nstarted=2000-01-01T00:00:00Z\n").unwrap();
        let lock = Lock::acquire(&dir).expect("an unlocked leftover is harmless");
        assert_eq!(lock.path(), path);
        // The stale body is replaced by the live holder's.
        drop(lock);
        let body = std::fs::read_to_string(&path).expect("the body is readable again");
        assert!(
            body.contains(&format!("pid={}", std::process::id())),
            "{body}"
        );
    }

    #[test]
    fn a_preexisting_foreign_file_is_not_truncated() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "foreign");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::write(&path, "this is not a lock body").unwrap();
        let lock = Lock::acquire(&dir).expect("the path can still be locked");
        assert_eq!(lock.path(), path);
        drop(lock);
        // The file is still ours to lock, but its contents were left alone.
        assert_eq!(
            std::fs::read(&path).expect("the file is still there"),
            b"this is not a lock body"
        );
    }

    /// A lock path that is already a symlink must not have the user's file
    /// truncated through it.
    ///
    /// The case needs a symlink, and a host that provably refuses one cannot
    /// confirm the refusal, so the case is skipped with the reason rather
    /// than failed — unless `GIRPR_TEST_REQUIRE_SYMLINK` says it must run.
    /// Every other failure is a broken test environment and fails loudly.
    #[cfg(unix)]
    #[test]
    fn a_preexisting_symlink_target_is_not_truncated() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "symlink");
        let target = dir.join("user-written.txt");
        std::fs::write(&target, "user data").unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        if let Err(e) = try_symlink_dir(&target, &path) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }
        let lock = Lock::acquire(&dir).expect("the existing target can be locked");
        assert_eq!(lock.path(), path);
        drop(lock);
        assert_eq!(
            std::fs::read(&target).expect("the target is untouched"),
            b"user data"
        );
    }

    #[test]
    fn a_hard_linked_lock_file_is_not_rewritten() {
        // A second name for the file means the body is not unambiguously ours:
        // the other name may be the user's file, and truncating through the
        // lock path would change it too.
        for (tag, body) in [
            ("hardlink_empty", &b""[..]),
            (
                "hardlink_pid",
                &b"pid=1\nstarted=2000-01-01T00:00:00Z\n"[..],
            ),
        ] {
            let dir = girpr_tempdir::TempDir::new("girpr_test_lock", tag);
            let target = dir.join("user-written.txt");
            std::fs::write(&target, body).unwrap();
            let path = lock_path(&dir).expect("the install dir canonicalizes");
            let _clean = LockFileGuard::new(path.clone());
            std::fs::hard_link(&target, &path).expect("create the second name");
            let err = Lock::acquire(&dir).expect_err("a hard-linked file is refused");
            let msg = format!("{err:#}");
            assert!(msg.contains("hard links"), "{msg}");
            assert!(msg.contains(path.to_string_lossy().as_ref()), "{msg}");
            assert_eq!(
                std::fs::read(&target).expect("the other name is still there"),
                body,
                "the file behind the other name was not touched"
            );
        }
    }

    #[test]
    fn a_lock_file_with_no_remaining_names_says_so() {
        let path = Path::new("girpr-0123456789abcdef.lock");
        let msg = format!("{:#}", unexpected_names(path, 0));
        assert!(msg.contains("has no remaining names"), "{msg}");
        assert!(!msg.contains("0 names"), "{msg}");
        assert!(msg.contains(path.to_string_lossy().as_ref()), "{msg}");
    }

    #[test]
    fn a_lock_file_with_more_than_one_name_keeps_the_numeric_wording() {
        let path = Path::new("girpr-0123456789abcdef.lock");
        let msg = format!("{:#}", unexpected_names(path, 2));
        assert!(msg.contains("has 2 names (hard links)"), "{msg}");
        assert!(msg.contains(path.to_string_lossy().as_ref()), "{msg}");
    }

    #[test]
    fn a_hard_link_to_a_foreign_body_is_left_alone() {
        // The link count only matters when the body looks like ours: with a
        // foreign body nothing would be written, so the run may still lock it.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "hardlink_foreign");
        let target = dir.join("user-written.txt");
        std::fs::write(&target, "this is not a lock body").unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::hard_link(&target, &path).expect("create the second name");
        let lock = Lock::acquire(&dir).expect("there is no body of ours to overwrite");
        assert_eq!(lock.path(), path);
        drop(lock);
        assert_eq!(
            std::fs::read(&target).expect("the other name is still there"),
            b"this is not a lock body"
        );
    }

    #[test]
    fn a_hard_link_added_after_the_check_is_refused_before_any_write() {
        // The guard's check and the truncate are separate steps, so a second
        // name created between them must be caught when the write runs its
        // own check — before anything is written through the shared file.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "link_window");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        let body = b"pid=1\nstarted=2000-01-01T00:00:00Z\n";
        std::fs::write(&path, body).unwrap();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .expect("open the lock file");
        assert!(
            may_write_body(&path, &mut file, false).expect("the first check passes"),
            "one name and our body look writable"
        );
        let other = dir.join("user-written.txt");
        std::fs::hard_link(&path, &other).expect("create the second name in the window");

        let err = write_body(&path, &mut file, false)
            .expect_err("the write's own check refuses the second name");
        let msg = format!("{err:#}");
        assert!(msg.contains("hard links"), "{msg}");
        assert_eq!(
            std::fs::read(&other).expect("the other name is still there"),
            body,
            "nothing was written through the shared file"
        );
    }

    #[test]
    fn a_fresh_file_that_gains_a_second_name_is_refused_before_the_write() {
        // A file this call created skips the body check, so the write runs
        // its own identity re-verification before truncating: a second name
        // that appeared since the file was created refuses the write before
        // any byte lands through the shared file.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "fresh_link");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        std::fs::write(&path, b"").unwrap();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .expect("open the lock file");
        let other = dir.join("user-written.txt");
        std::fs::hard_link(&path, &other).expect("create the second name");

        let err = write_body(&path, &mut file, true)
            .expect_err("the pre-write re-verify refuses the second name");
        let msg = format!("{err:#}");
        assert!(msg.contains("hard links"), "{msg}");
        assert_eq!(
            std::fs::read(&other).expect("the other name is still there"),
            b"",
            "nothing was written through the shared file"
        );
    }

    /// A path that is swapped for a regular file after it was opened must not be
    /// written through the handle that still points at the user's file.
    ///
    /// The case needs a symlink, and a host that provably refuses one cannot
    /// confirm the refusal, so the case is skipped with the reason rather
    /// than failed — unless `GIRPR_TEST_REQUIRE_SYMLINK` says it must run.
    /// Every other failure is a broken test environment and fails loudly.
    #[cfg(unix)]
    #[test]
    fn a_path_swapped_after_open_is_not_written_through_the_old_handle() {
        // `open` follows a symlink to the user's file; the path is then
        // swapped for a regular file before the body check runs. The path-only
        // view looks writable, but the handle still points at the target.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "swapped");
        let target = dir.join("user-written.txt");
        std::fs::write(&target, "user data").unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());
        if let Err(e) = try_symlink_dir(&target, &path) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .expect("open through the symlink");
        std::fs::remove_file(&path).expect("remove the symlink");
        std::fs::write(&path, "pid=1\nstarted=2000-01-01T00:00:00Z\n")
            .expect("put a regular file at the lock path");

        let err = may_write_body(&path, &mut file, false)
            .expect_err("the handle and the path no longer agree");
        let msg = format!("{err:#}");
        assert!(msg.contains("no longer names"), "{msg}");
        assert_eq!(
            std::fs::read(&target).expect("the target is untouched"),
            b"user data"
        );
    }

    /// A path swapped to a symlink after the handle was opened must not let
    /// the stale handle write to a file the path check never saw. The handle
    /// still names `held`; the path now resolves to `target`, whose bytes must
    /// stay untouched.
    ///
    /// Current Windows toolchains report a symlink from `symlink_metadata` as
    /// a symlink, not a regular file, so the body check declines before any
    /// identity comparison; toolchains that report the link as a file reach
    /// the no-follow identity check and refuse with "no longer names". Either
    /// way a swapped symlink must never authorize a body write.
    ///
    /// The case needs a file symlink, which Windows without developer mode
    /// refuses. A proven host refusal skips (or fails when
    /// `GIRPR_TEST_REQUIRE_SYMLINK` is set); every other failure is a broken
    /// environment and fails loudly.
    #[cfg(windows)]
    #[test]
    fn a_path_swapped_to_a_symlink_after_open_is_not_followed() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "symlink_swap");
        let held = dir.join("held.txt");
        let target = dir.join("other.txt");
        std::fs::write(&held, b"pid=1\nstarted=2000-01-01T00:00:00Z\n").unwrap();
        std::fs::write(&target, b"other data").unwrap();
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        let _clean = LockFileGuard::new(path.clone());

        // A symlink at the lock path resolves to `held`, so the handle names
        // that file, which keeps its one name throughout.
        if let Err(e) = std::os::windows::fs::symlink_file(&held, &path) {
            // The same raw refusals the shared symlink classifier names: 1314
            // is the privilege/developer-mode denial and 1201 a host that
            // cannot make the link. Anything else is a broken environment and
            // must fail rather than pass having checked nothing.
            if matches!(e.raw_os_error(), Some(1314) | Some(1201)) {
                girpr_util_path::test_support::skip_fixture_refusal(
                    FixtureRefusal::Host,
                    "a file symlink",
                    "GIRPR_TEST_REQUIRE_SYMLINK",
                    e,
                    require_symlink(),
                );
                return;
            }
            panic!("could not create the test file symlink: {e}");
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .expect("open through the first symlink");
        // Remove only the symlink: the open handle names its target, so this
        // needs no delete sharing on the file itself. Then put a different
        // symlink at the lock path before the body check runs.
        std::fs::remove_file(&path).expect("remove the first symlink");
        std::os::windows::fs::symlink_file(&target, &path)
            .expect("this host already created one file symlink");

        let verdict = may_write_body(&path, &mut file, false);
        match &verdict {
            Err(err) => {
                let msg = format!("{err:#}");
                assert!(msg.contains("no longer names"), "{msg}");
            }
            Ok(false) => {}
            Ok(true) => panic!("a swapped symlink path must not authorize a body write"),
        }
        assert_eq!(
            std::fs::read(&target).expect("the target is untouched"),
            b"other data"
        );
    }

    #[test]
    fn lock_policy_covers_every_run_mode() {
        // A mutating run, including `--purge-only`: takes the lock.
        assert!(takes_lock(false, false, false));
        // `--dry-run` (readonly) and `--check-only`: no lock.
        assert!(!takes_lock(true, false, false));
        assert!(!takes_lock(false, true, false));
        assert!(!takes_lock(true, true, false));
        // `--print-plan`: no lock.
        assert!(!takes_lock(false, false, true));
    }

    #[test]
    fn spelling_variants_of_one_install_share_one_lock_file() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "spellings");
        std::fs::create_dir(dir.join("sub")).expect("a subdir for the dotdot spelling");
        let canonical = dir.canonicalize().unwrap();
        let expected = canonical.join(LOCK_FILE);
        assert_eq!(lock_path(&dir).expect("the plain spelling"), expected);
        assert_eq!(
            lock_path(&dir.join(".")).expect("the dot spelling"),
            expected
        );
        assert_eq!(
            lock_path(&dir.join("sub").join("..")).expect("the dotdot spelling"),
            expected
        );
        assert_eq!(lock_path_for_canonical(&canonical), expected);
    }

    #[test]
    fn the_lock_lives_at_the_install_root_not_in_the_temp_dir() {
        // The location is derived from the install itself, so processes that
        // inherited different temp directories still compute this one path.
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "rooted");
        let path = lock_path(&dir).expect("the install dir canonicalizes");
        assert_eq!(path, dir.canonicalize().unwrap().join(LOCK_FILE));
        assert_ne!(path.parent(), Some(std::env::temp_dir().as_path()));
    }

    #[test]
    fn a_missing_install_fails_closed_instead_of_keying_a_spelling() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lock", "missing");
        let missing = dir.join("never-created");
        assert!(
            lock_path(&missing).is_err(),
            "no raw-spelling fallback for a path that cannot be canonicalized"
        );
        assert!(
            Lock::acquire(&missing).is_err(),
            "taking the lock fails closed for a missing install"
        );
        assert!(
            Lock::acquire_canonical(&missing).is_err(),
            "the canonical form cannot open a file under a missing install"
        );
        assert!(!missing.exists(), "a refused lock creates no install dir");
    }
}
