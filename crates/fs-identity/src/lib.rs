//! The shared file-identity and link-count facts.
//!
//! girpr's single-writer lock and girsync's copy guard both need two facts
//! about a file: how many names it has, and which file it is. The platform
//! reads those facts the same way on both sides — `nlink` on Unix, the
//! information record behind `GetFileInformationByHandle` on Windows — but the
//! callers ask different questions with them. girpr's guard is fail-closed (a
//! platform that cannot answer leaves the file alone) and compares an open
//! handle with a path read *without* following a reparse point; girsync's guard
//! reports explicit I/O errors and uses a handle-backed identity that stays
//! valid after the name is taken away.
//!
//! This crate owns only the facts and their platform mechanics. It classifies
//! no symlink, decides no refusal and interprets no count: each caller keeps
//! its own error type, its own path-read policy and its own link-count guard.
//! Both platforms are reached through maintained crates, so there is no FFI
//! here and no `unsafe_code` exception.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::fs::File;
#[cfg(unix)]
use std::fs::Metadata;
use std::io;
use std::path::Path;

/// The identity of a file, backed by an open handle so it stays exact after
/// the file's name has been taken away.
///
/// On Unix and Windows this is `same-file`'s `Handle`, whose equality is the
/// platform's own pair — device and inode, or volume serial number and file
/// index. On a platform with no such primitive identities are inert and all
/// compare equal; link counts are inert there too.
#[cfg(any(unix, windows))]
pub type Identity = same_file::Handle;

/// The inert identity on a platform without file identity.
#[cfg(not(any(unix, windows)))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity;

/// The raw platform identity pair, comparable, for callers that control how
/// the path side of a comparison is opened.
///
/// It is the same pair [`Identity`] compares, without the held handle. A caller
/// that must read the path itself rather than its target uses this after its
/// own no-follow open or `symlink_metadata` call; the classification stays in
/// the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdentityFacts {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    index: u64,
}

/// The number of names the file at `path` has, following links.
///
/// Every failure is returned as an error rather than read as a count; a
/// missing path is `NotFound`. The caller decides what a count above one means.
#[cfg(unix)]
pub fn link_count_at(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;

    Ok(std::fs::metadata(path)?.nlink())
}

/// The number of names the file at `path` has, following links.
///
/// `winapi-util` reaches `GetFileInformationByHandle` and opens directories
/// with backup semantics, so the count comes from the platform without FFI in
/// this crate.
#[cfg(windows)]
pub fn link_count_at(path: &Path) -> io::Result<u64> {
    use winapi_util::Handle;

    let handle = Handle::from_path_any(path)?;
    Ok(winapi_util::file::information(&handle)?.number_of_links())
}

/// No portable link metadata exists here, so the count is inert.
#[cfg(not(any(unix, windows)))]
pub fn link_count_at(_path: &Path) -> io::Result<u64> {
    Ok(1)
}

/// The number of names the file `file` names, or `None` when the platform
/// cannot report one.
///
/// `None` is not zero or one: it is the answer for a platform whose metadata
/// has no link count, so a caller that must not guess can stay fail-closed.
#[cfg(unix)]
pub fn link_count_of(file: &File) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    file.metadata().ok().map(|meta| meta.nlink())
}

#[cfg(windows)]
pub fn link_count_of(file: &File) -> Option<u64> {
    winapi_util::file::information(file)
        .ok()
        .map(|info| info.number_of_links())
}

#[cfg(not(any(unix, windows)))]
pub fn link_count_of(_file: &File) -> Option<u64> {
    None
}

/// The identity of the file at `path`, following links.
#[cfg(any(unix, windows))]
pub fn identity_at(path: &Path) -> io::Result<Identity> {
    Identity::from_path(path)
}

#[cfg(not(any(unix, windows)))]
pub fn identity_at(_path: &Path) -> io::Result<Identity> {
    Ok(Identity)
}

/// The identity of the file a handle names.
///
/// `same-file` takes ownership of the `File`, so the caller's handle is
/// duplicated and kept; the returned identity holds a handle of its own for as
/// long as it is held.
#[cfg(any(unix, windows))]
pub fn identity_of(file: &File) -> io::Result<Identity> {
    Identity::from_file(file.try_clone()?)
}

#[cfg(not(any(unix, windows)))]
pub fn identity_of(_file: &File) -> io::Result<Identity> {
    Ok(Identity)
}

/// The raw identity facts of the file a handle names, or `None` when the
/// platform cannot report them.
#[cfg(unix)]
pub fn facts_of(file: &File) -> Option<IdentityFacts> {
    use std::os::unix::fs::MetadataExt;

    let meta = file.metadata().ok()?;
    Some(IdentityFacts {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

#[cfg(windows)]
pub fn facts_of(file: &File) -> Option<IdentityFacts> {
    let info = winapi_util::file::information(file).ok()?;
    Some(IdentityFacts {
        volume: info.volume_serial_number(),
        index: info.file_index(),
    })
}

#[cfg(not(any(unix, windows)))]
pub fn facts_of(_file: &File) -> Option<IdentityFacts> {
    None
}

/// Every fact one read of an open handle can supply at once.
///
/// Callers that guard a write need the link count, the regular-file type and
/// the identity of the *same* handle. Reading them together keeps the three
/// answers from one instant instead of letting a later call re-open the
/// question; `None` for a count or identity still means the platform cannot
/// report it, so a fail-closed caller can stay fail-closed.
#[derive(Debug)]
pub struct HandleFacts {
    /// The number of names the handle's file has, or `None` when the
    /// platform cannot report one.
    pub links: Option<u64>,
    /// Whether the handle names a regular file.
    pub regular_file: bool,
    /// The raw identity pair, or `None` when the platform cannot report it.
    pub identity: Option<IdentityFacts>,
}

/// Read all of [`HandleFacts`] from one open handle.
#[cfg(unix)]
pub fn handle_facts(file: &File) -> io::Result<HandleFacts> {
    use std::os::unix::fs::MetadataExt;

    let meta = file.metadata()?;
    Ok(HandleFacts {
        links: Some(meta.nlink()),
        regular_file: meta.is_file(),
        identity: Some(IdentityFacts {
            dev: meta.dev(),
            ino: meta.ino(),
        }),
    })
}

/// Read all of [`HandleFacts`] from one open handle.
///
/// std's Windows metadata cannot report a link count or a stable identity, so
/// the link count and volume/index come from the same
/// `GetFileInformationByHandle` record; the file type comes from the handle's
/// metadata.
#[cfg(windows)]
pub fn handle_facts(file: &File) -> io::Result<HandleFacts> {
    let regular_file = file.metadata()?.is_file();
    let info = winapi_util::file::information(file)?;
    Ok(HandleFacts {
        links: Some(info.number_of_links()),
        regular_file,
        identity: Some(IdentityFacts {
            volume: info.volume_serial_number(),
            index: info.file_index(),
        }),
    })
}

/// Read all of [`HandleFacts`] from one open handle on a platform with no
/// link count or identity primitive.
#[cfg(not(any(unix, windows)))]
pub fn handle_facts(file: &File) -> io::Result<HandleFacts> {
    Ok(HandleFacts {
        links: None,
        regular_file: file.metadata()?.is_file(),
        identity: None,
    })
}

/// Open `path` once and return both the pinned identity and the facts read
/// from that one handle.
///
/// A caller that must compare a path with a handle it already holds keeps the
/// handle-backed [`Identity`] (it pins the inode for as long as it is held),
/// while the count and the type come from the same open. On a platform with no
/// identity primitive the count is inert and the type comes from a stat.
#[cfg(any(unix, windows))]
pub fn identity_and_facts(path: &Path) -> io::Result<(Identity, HandleFacts)> {
    let id = identity_at(path)?;
    let facts = handle_facts(id.as_file())?;
    Ok((id, facts))
}

#[cfg(not(any(unix, windows)))]
pub fn identity_and_facts(path: &Path) -> io::Result<(Identity, HandleFacts)> {
    let meta = std::fs::metadata(path)?;
    Ok((
        Identity,
        HandleFacts {
            links: Some(1),
            regular_file: meta.is_file(),
            identity: None,
        },
    ))
}

/// Take ownership of `file` as a pinned [`Identity`] without duplicating its
/// handle.
///
/// [`identity_of`] is for callers that must keep using their own `File`, so it
/// duplicates the handle. A caller that only needs the identity can hand its
/// handle over instead and keep the one open handle that pins the file.
#[cfg(any(unix, windows))]
pub fn identity_owned(file: File) -> io::Result<Identity> {
    Identity::from_file(file)
}

#[cfg(not(any(unix, windows)))]
pub fn identity_owned(_file: File) -> io::Result<Identity> {
    Ok(Identity)
}

/// The raw identity facts of metadata already read from a path or handle, or
/// `None` when the platform cannot report them.
///
/// Unix only: it exists for the no-follow `symlink_metadata` read a caller can
/// make without opening a file. Windows reports volume serial and file index
/// only through a handle, so callers there use [`facts_of`] instead.
#[cfg(unix)]
pub fn facts_of_metadata(meta: &Metadata) -> Option<IdentityFacts> {
    use std::os::unix::fs::MetadataExt;

    Some(IdentityFacts {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A private scratch directory. The leaf has no dependency on any program
    /// (including its test helper), so tests make their own unique directory.
    /// tempfile supplies the random name and removes the tree in its own Drop,
    /// which is the best-effort `remove_dir_all` this helper used to do here.
    struct Scratch(tempfile::TempDir);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = tempfile::Builder::new()
                .prefix(&format!("girpr-fs-identity-{tag}-"))
                .tempdir()
                .expect("create scratch directory");
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }
    }

    #[test]
    fn a_plain_file_has_one_link_and_one_identity() {
        let t = Scratch::new("one");
        let p = t.join("a.txt");
        std::fs::write(&p, b"x").unwrap();
        let file = File::open(&p).unwrap();

        assert_eq!(link_count_at(&p).unwrap(), 1);
        assert_eq!(link_count_of(&file), Some(1));
        assert_eq!(identity_at(&p).unwrap(), identity_of(&file).unwrap());
        let again = File::open(&p).unwrap();
        assert_eq!(facts_of(&file).unwrap(), facts_of(&again).unwrap());
        #[cfg(unix)]
        assert_eq!(
            facts_of(&file).unwrap(),
            facts_of_metadata(&file.metadata().unwrap()).unwrap()
        );
    }

    #[test]
    fn two_names_share_the_count_and_the_facts() {
        let t = Scratch::new("two");
        let a = t.join("a.txt");
        let b = t.join("b.txt");
        std::fs::write(&a, b"shared").unwrap();
        std::fs::hard_link(&a, &b).unwrap();

        assert_eq!(link_count_at(&a).unwrap(), 2);
        assert_eq!(link_count_at(&b).unwrap(), 2);
        let fa = File::open(&a).unwrap();
        let fb = File::open(&b).unwrap();
        assert_eq!(facts_of(&fa).unwrap(), facts_of(&fb).unwrap());
        assert_eq!(identity_at(&a).unwrap(), identity_at(&b).unwrap());
    }

    #[test]
    fn separate_files_have_distinct_facts() {
        let t = Scratch::new("distinct");
        let a = t.join("a.txt");
        let b = t.join("b.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();

        let fa = File::open(&a).unwrap();
        let fb = File::open(&b).unwrap();
        assert_ne!(facts_of(&fa).unwrap(), facts_of(&fb).unwrap());
        assert_ne!(identity_at(&a).unwrap(), identity_at(&b).unwrap());
    }

    #[test]
    fn a_missing_path_is_not_found() {
        let t = Scratch::new("missing");
        let err = link_count_at(&t.join("gone")).expect_err("there is no count to take");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    /// One handle read answers every question the separate leaf calls answer.
    #[test]
    fn handle_facts_agree_with_the_separate_calls() {
        let t = Scratch::new("facts");
        let a = t.join("a.txt");
        let b = t.join("b.txt");
        let c = t.join("c.txt");
        std::fs::write(&a, b"shared").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::write(&c, b"other").unwrap();

        for p in [&a, &b, &c] {
            let file = File::open(p).unwrap();
            let facts = handle_facts(&file).unwrap();
            assert_eq!(facts.links, link_count_of(&file));
            assert_eq!(facts.regular_file, file.metadata().unwrap().is_file());
            assert_eq!(facts.identity, facts_of(&file));
        }

        let (id, facts) = identity_and_facts(&a).unwrap();
        assert_eq!(id, identity_at(&a).unwrap());
        assert_eq!(facts.links, Some(2));
        assert!(facts.regular_file);
        assert_eq!(facts.identity, facts_of(id.as_file()));
    }
}
