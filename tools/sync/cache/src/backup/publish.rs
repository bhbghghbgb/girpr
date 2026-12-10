//! The filesystem mechanics of publishing a cache copy.
//!
//! This module owns the **partial + rename** half of the backup protocol: a
//! copy is written under a unique working name ([`WORK_PREFIX`]), flushed, and
//! only then published under a name of a bounded list — by a hard link where
//! the filesystem allows it, and by a claim plus rename where it does not.
//!
//! The cross-process half of the protocol — the record a published copy
//! carries, the process-wide registries that spare a run's own copies, and the
//! age-ordered retention — stays in [`super::super::open`] and is reached from
//! here through the narrow [`PublishHooks`] interface. Nothing in this module
//! touches those records or registries directly.
//!
//! The invariants the protocol depends on are spelled out in the `open` module
//! docs: a name in a copy list never holds half a copy, and a publish whose
//! claim is no longer this run's fails loudly rather than landing over another
//! run's copy. The two-call gaps those docs describe are preserved verbatim by
//! the code here — a publish is still a link, or a claim, an identity check and
//! a rename, with no new advisory lock added around them.

use anyhow::{Context, Result, bail};
use girpr_util_path::atomic::ClaimedTemp;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use tracing::{info, trace, warn};

use crate::helpers::{self, FileId};

use super::super::open::{CacheHooks, Claim, PublishHooks};

/// The prefix of a copy that is still being made.
///
/// A copy is written under this prefix and published under one of the two
/// published prefixes only once it is complete, so the bound — which ranges
/// over the published copies — cannot see a copy that is still being written,
/// let alone select it.
///
/// The name is in the tool's own namespace (`girpr-cache*`), so a working
/// copy is tool state and is never mirrored as content. A working name is
/// claimed with atomic creation and a random suffix, with the start stamp
/// folded into the prefix so two runs still leave distinguishable scratch
/// names.
///
/// **No bound reclaims a working name.** The bound ranges over the published
/// copies, and a working name is not one of them: a working name is a copy
/// that is still being made, and a bound that could select it could take the
/// copy another run is making there — the one thing the publish exists to
/// prevent. So a working name left behind — a run killed mid-copy, a
/// removal that failed after the copy was published, or a claim that would
/// not be removed and was renamed aside (see [`drop_the_claim`]) — stays in
/// the folder until it is removed by hand.
pub(crate) const WORK_PREFIX: &str = "girpr-cache-partial-";

impl<H: PublishHooks> FsPublisher<H> {
    /// Copy `db_path` beside itself as `<prefix><ts>`. The destination never
    /// replaces an existing sibling.
    ///
    /// **The copy is published, not written in place.** It is written under a
    /// working name ([`WORK_PREFIX`]) and published under its own name once it
    /// is complete, so:
    ///
    /// - a name of a bounded list never holds half a copy, and
    /// - a copy that is still being made is not a member of any list, so no
    ///   bound — however often it is applied — can select it.
    ///
    /// The publish is what claims the published name, so two runs cannot publish
    /// over each other.
    ///
    /// **The copy is stamped twice, and the two stamps say different things.** The
    /// working name says when the copy *started*; it is scratch, and nothing but
    /// the run making it ever reads it. The published name says when the copy
    /// became *whole*, because that is the moment it joins a bounded list, and
    /// the bound orders the copies by that name. A published name that said when
    /// the copy started would make the copy of a slow run look old the moment it
    /// landed, and the bound would take it away from the run that had just made
    /// it.
    fn copy_one(
        &self,
        db_path: &Path,
        prefix: &str,
        label: &str,
        stamp: &mut dyn FnMut() -> String,
    ) -> Result<Option<PathBuf>> {
        if !db_path.exists() {
            trace!(path = %db_path.display(), "{label} skip: db missing");
            return Ok(None);
        }
        let parent = db_path.parent().unwrap_or_else(|| Path::new("."));
        let work = working_name(parent, &stamp())?;
        info!(src = %db_path.display(), dst = %work.display(), "{label} start");
        if let Err(e) = std::fs::copy(db_path, &work)
            .with_context(|| format!("copy {} -> {}", db_path.display(), work.display()))
        {
            // The working copy is ours and the copy did not land. A half-written
            // file is not a backup, and leaving it would be a file a later run
            // reads as one — so it goes, and the failure is reported either way.
            let _ = remove_cache_path(&work);
            return Err(e);
        }
        // The published name is only ever a whole copy, so the bytes behind it
        // have to be on disk before the name appears: the name can reach the disk
        // before the data it names does.
        if let Err(e) = flush_copy(&work) {
            let _ = remove_cache_path(&work);
            return Err(e);
        }
        match self.publish_copy(&work, parent, prefix, &stamp()) {
            Ok(dest) => {
                self.hooks.remember(&dest);
                info!(src = %db_path.display(), dst = %dest.display(), "{label} done");
                Ok(Some(dest))
            }
            Err(e) => {
                // Nothing was published, so there is no backup to report: the
                // run fails rather than say it made one.
                let _ = remove_cache_path(&work);
                Err(e)
            }
        }
    }
}

/// Flush a finished copy before its name is published.
///
/// The publish puts the name on the copy, and the name can be durable before
/// the data it names is, so the bytes are flushed first.
fn flush_copy(work: &Path) -> Result<()> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(work)
        .with_context(|| format!("open {}", work.display()))?;
    file.sync_all()
        .with_context(|| format!("flush {}", work.display()))
}

/// Publish a finished copy under a name of the bounded lists.
///
/// The copy is published by **linking** it into place, so the name is created
/// with the copy's bytes in it: the name appears whole, and it appears *with*
/// the copy rather than a moment before it. The link is also the claim — it
/// fails when the name is taken — so two runs cannot publish onto one name.
///
/// **The record of the copy is taken before the name is claimed.** The record
/// says the copy is in use by the run that is about to publish it, and a
/// bound that met the name without the record would have nothing to read and
/// would take the copy away from the run publishing it. Taking the record
/// first also settles the name: a run whose record for a name is already held
/// is looking at a name another run is publishing under, so it moves on to the
/// next one rather than racing for it.
///
/// A filesystem that cannot lock a file has no records to speak, so the copy
/// is published without one — as it was published before a record existed —
/// rather than not published at all. The record the attempt made goes with it:
/// a record nobody holds and nobody can lock reads as "a live run holds it"
/// to a bound, which would spare the copy for good.
///
/// **A claim that is taken away fails the publish.** On a filesystem that can
/// neither link nor lock a file, the claim can go: a bound cannot tell a claim
/// from a published copy, and there is no record beside the name to say the
/// name is being claimed. The publish checks that the name still holds *its
/// own* claim before the copy lands on it — the same file, and not merely
/// something at the name — and fails loudly when it does not: landing the
/// copy on a name this run no longer holds would publish it over whatever
/// holds it now, which is the one thing the claim exists to prevent.
///
/// The check and the rename are two calls, and no portable rename is
/// conditional on the name holding this run's claim, so the gap between them
/// is one syscall wide: a claim taken away in it is still landed on. Only a
/// filesystem that can neither link nor lock a file gets there — with a link
/// the publish is atomic, and with a lock the record beside the name keeps a
/// bound off the claim until the run opens its cache.
impl<H: PublishHooks> FsPublisher<H> {
    fn publish_copy(
        &self,
        work: &Path,
        parent: &Path,
        prefix: &str,
        stamp: &str,
    ) -> Result<PathBuf> {
        for n in 1..=MAX_CLAIM_ATTEMPTS {
            let name = candidate_name(prefix, stamp, n);
            let cand = parent.join(&name);
            // Ask first whether the name is taken: the error kind of an
            // exclusive create alone cannot tell an occupied name from one that
            // cannot be written here.
            match std::fs::symlink_metadata(&cand) {
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("stat {}", cand.display())),
            }
            // The record comes before the claim, so a published name is never
            // without one.
            let hold = match self.hooks.take_record(parent, &name)? {
                Claim::Ours(hold) => Some(hold),
                // A live run holds this name's record: the name is that run's,
                // and the next one is ours to try.
                Claim::Taken => continue,
                // The filesystem cannot lock a file, so there is no record to
                // keep: the copy is published as it was before a record existed,
                // and the run's own bound still spares it through the published
                // registry.
                Claim::Unusable => None,
            };
            match publish_file(work, &cand) {
                Ok(()) => {
                    self.hooks.keep_record(hold);
                    return Ok(cand);
                }
                // The name is another run's: the next one is ours to try.
                Err(PublishError::Taken) => {
                    self.hooks.discard_record(hold);
                    continue;
                }
                Err(PublishError::Io(e)) => {
                    self.hooks.discard_record(hold);
                    return Err(e).with_context(|| format!("publish {}", cand.display()));
                }
            }
        }
        bail!(
            "no free backup name in {} after {MAX_CLAIM_ATTEMPTS} tries",
            parent.display()
        )
    }
}

/// Why a copy did not land on the name it was published under.
pub(crate) enum PublishError {
    /// The name is taken: another run has it, and the next name is ours.
    Taken,
    /// The publish itself failed.
    Io(std::io::Error),
}

/// Publish a finished file copy under its published name.
///
/// The publish is a **link**: the name is created with the copy's bytes in
/// it, so there is no moment at which the name is there and empty. A
/// rename cannot do that on its own — the rename has to be preceded by a
/// claim of the name, and the claim leaves the name empty for as long as
/// the rename takes.
///
/// The link is also the claim: it fails when the name is taken, so two runs
/// cannot publish onto one name.
///
/// A filesystem that cannot link a file has no such publish. The copy is
/// then renamed onto a name it claims first, and the name is briefly empty
/// there — which is how a copy was published before links were used. The
/// claim is checked before the copy lands on it, so a claim that was taken
/// away fails the publish rather than landing the copy on a name this run no
/// longer holds.
///
/// The check and the rename are two calls, and no portable rename is
/// conditional on the name holding this run's claim, so the gap between them
/// is one syscall wide: a claim taken away in it is still landed on.
///
/// The rename has to be able to replace the claim for the copy to land at
/// all, and a filesystem whose rename cannot is one where the copy can never
/// be published. The claim is dropped and the publish fails there, rather
/// than dropped and tried again: a rename of a file replaces whatever is at
/// the name, so a second try could put the copy over another run's published
/// copy — and the only platform whose rename cannot replace anything at all
/// is the one where the copy never lands, so there is nowhere a second try
/// would be worth making.
///
/// **A rename that does not land drops the claim.** The copy is not
/// published, so the publish fails and the run reports the failure rather
/// than a backup that is not on disk. The claim is dropped with it, so the
/// name is left free for the next run to take — and it is dropped only while
/// the name still holds it: a name another run has taken over holds that
/// run's copy, and that copy is not this run's to remove.
///
/// The removal is retried briefly, and a removal that still fails does not
/// leave the claim under the published name: the claim is renamed aside
/// under the working prefix, which no bound ranges over, so the published
/// name is left free and the leftover empty file is never counted as a
/// published copy. Only a claim that can neither be removed nor renamed
/// aside stays under the published prefix, and that is warned about so it
/// is not silent — but either way only the publish's own failure is
/// reported as the run's failure.
fn publish_file(work: &Path, cand: &Path) -> Result<(), PublishError> {
    match link_file(work, cand) {
        Ok(()) => {
            // The name exists with the copy's bytes in it. The working name
            // is scratch, so it goes: the copy now lives under its
            // published name alone.
            #[cfg(test)]
            pause_publish();
            if let Err(e) = remove_working_copy(work) {
                warn!(
                    path = %work.display(),
                    error = %e,
                    "the working copy of a published copy could not be removed; the working name is left behind"
                );
            }
            Ok(())
        }
        // The name is taken: it is another run's.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(PublishError::Taken),
        Err(e) => {
            // The filesystem cannot link a file, so the copy is published by
            // renaming it onto a name it claims first.
            trace!(
                path = %cand.display(),
                error = %e,
                "the copy cannot be linked into place; it is renamed onto a claimed name"
            );
            // The name is claimed, and the claim is what the rename replaces.
            let file = match claim_name(cand) {
                Ok(file) => file,
                Err(e) if name_is_taken(&e) => return Err(PublishError::Taken),
                Err(e) => return Err(PublishError::Io(e)),
            };
            // The identity is read from the handle and not from the name: the
            // handle names the claim this run created even if the name has
            // been taken away since, so the answer cannot be another run's
            // file.
            let claim = match helpers::identity_owned(file) {
                Ok(id) => NameClaim { id },
                Err(e) => return Err(PublishError::Io(e)),
            };
            // The publish is held still for a moment, so a test can look at
            // the folder in the middle of one: the claim is there, empty,
            // under a published name.
            #[cfg(test)]
            pause_publish();
            // The claim has to still be ours when the copy lands on it.
            if !claim_is_in_place(cand, &claim) {
                return Err(PublishError::Io(claim_taken_away()));
            }
            match rename_onto(work, cand) {
                Ok(()) => Ok(()),
                Err(e) => {
                    // The copy did not land on the claim: the claim is
                    // dropped, so the name is left free for the next run to
                    // take. It is dropped only while the name still holds
                    // it — a name another run has taken over holds that run's
                    // copy, and that copy is not this run's to remove. The
                    // removal is retried; a claim that still will not go is
                    // renamed aside under the working prefix, so no bound
                    // counts it as a published copy.
                    drop_the_claim(cand, &claim);
                    Err(PublishError::Io(e))
                }
            }
        }
    }
}

/// Link a file under a second name, if the filesystem can.
///
/// A filesystem that cannot link a file is not something a test can make, so
/// the failure is injected here: with the switch on, the link fails the way
/// it fails on such a filesystem.
fn link_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if LINKING_UNAVAILABLE.with(|f| f.get()) {
        return Err(std::io::Error::other("this filesystem cannot link a file"));
    }
    std::fs::hard_link(src, dst)
}

/// Rename the copy onto the name it has claimed.
///
/// The rename is what lands the copy, and it is the call a platform refuses
/// when it cannot replace what is at the name — so it is also the call the
/// publish cannot do without, on a filesystem that cannot link a file.
fn rename_onto(work: &Path, cand: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if RENAME_UNAVAILABLE.with(|f| f.get()) {
        return Err(std::io::Error::other(
            "this filesystem cannot rename onto a claimed name",
        ));
    }
    std::fs::rename(work, cand)
}

// The test-only switch that makes the rename onto a claimed name fail.
//
// A filesystem that cannot rename onto a name it has claimed is not something
// a test can make, so the failure is injected here: with the switch on, the
// rename fails the way it fails on such a filesystem.
#[cfg(test)]
std::thread_local! {
    pub(crate) static RENAME_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// The test-only switch that makes linking a file fail.
#[cfg(test)]
std::thread_local! {
    pub(crate) static LINKING_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// The test-only switch that makes removing the working copy fail.
//
// A removal that fails is not something a test can make the same way on
// every platform, so the failure is injected here: with the switch on, the
// removal fails the way it fails when the file will not go.
#[cfg(test)]
std::thread_local! {
    pub(crate) static REMOVAL_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// The test-only gate that pauses a publish once the name is there.
//
// A publish is over in microseconds, so a test that wants to look at the
// folder in the middle of one needs the publish to wait. The publishing
// thread installs a one-shot receiver here; `pause_publish` blocks on it
// until the main test has observed the claim and released its sender. There
// is no wall-clock sleep, so the race window is exact and costs no dead time.
//
// The gate is two one-shot channels, not one: the publisher also signals
// when it has *reached* the pause, and the test waits on that signal
// ([`PublishGate::wait_until_paused`]) instead of polling the folder for
// the name. Polling made the test's verdict a 1-second wall-clock budget —
// a starved publishing thread that simply had not got there yet read as a
// missing publish.
#[cfg(test)]
std::thread_local! {
    static PUBLISH_GATE: std::cell::RefCell<
        Option<(
            std::sync::mpsc::Receiver<()>,
            std::sync::mpsc::Sender<()>,
        )>,
    > = const { std::cell::RefCell::new(None) };
}

/// The send half of a one-shot publish gate, held by the test, plus the
/// receive half of the publisher's reached signal.
///
/// The main test releases it once it has observed the claim. If the test
/// panics or returns before releasing, dropping this sender closes the
/// channel and unblocks the paused publisher anyway, so a failure cannot
/// turn into a hang.
#[cfg(test)]
pub(crate) struct PublishGate {
    tx: Option<std::sync::mpsc::Sender<()>>,
    reached: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
impl PublishGate {
    /// Block until the publisher signals it is paused at the gate — the
    /// name (or claim) is in place and will stay there until [`Self::release`].
    /// A publisher that ended without reaching the gate closes the channel,
    /// which fails here with that stated rather than a poll budget expiring.
    /// The wait is bounded by a generous guard so a publisher stuck before
    /// the gate fails this call instead of hanging the test: the guard is
    /// orders of magnitude beyond the publish it waits for (copying a few
    /// bytes), so it is a deadlock stop, not a verdict window.
    pub(crate) fn wait_until_paused(&self) {
        self.reached
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the publisher reached the publish gate");
    }

    /// Let the paused publisher continue.
    pub(crate) fn release(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Create a one-shot gate. The receiver and the reached sender arm the
/// publishing thread; the returned [`PublishGate`] is kept by the test to
/// wait for the pause and release it once the claim is seen.
#[cfg(test)]
pub(crate) fn publish_gate() -> (
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    PublishGate,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    (
        rx,
        reached_tx,
        PublishGate {
            tx: Some(tx),
            reached: reached_rx,
        },
    )
}

/// Install the gate halves in this (publishing) thread.
#[cfg(test)]
pub(crate) fn arm_publish_gate(
    rx: std::sync::mpsc::Receiver<()>,
    reached: std::sync::mpsc::Sender<()>,
) {
    PUBLISH_GATE.with(|f| *f.borrow_mut() = Some((rx, reached)));
}

/// Hold a publish still until the test releases its gate, so a test can look
/// at the folder deterministically in the middle of one.
#[cfg(test)]
fn pause_publish() {
    let gate = PUBLISH_GATE.with(|f| f.borrow_mut().take());
    if let Some((rx, reached)) = gate {
        // Signal first: from here on the name/claim is observable and held.
        let _ = reached.send(());
        // A message releases us; a dropped sender (a test that panicked
        // before releasing) makes `recv` return Err and releases us too.
        // Either way there is no fixed sleep and no way to hang here.
        let _ = rx.recv();
    }
}

/// Take a name for a published copy, so that no two runs publish onto one.
///
/// The handle is returned rather than dropped: it names the claim this run
/// created, and the publish asks the name whether it still names that claim
/// before the copy lands on it.
fn claim_name(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// The claim this run holds on a published name.
///
/// A claim is an empty file the run created under a published name. The copy
/// is renamed onto it, so the claim has to be **this run's** when the copy
/// lands on it.
///
/// The identity is what says so. The name has to name the file this run
/// created — not merely hold *something*, which is a weaker question with a
/// weaker answer: a bound cannot tell a claim from a published copy, so on a
/// filesystem that cannot lock a file the claim can be taken away, and
/// another run can take the name and publish there.
pub(crate) struct NameClaim {
    /// The identity of the file the claim created.
    ///
    /// It owns the handle the exclusive create returned, so it names the file
    /// even after the name has gone and cannot be freed and reused for another
    /// file while the publish decides whether the claim is still in place. The
    /// one handle does both jobs; a second, duplicated handle is unnecessary.
    pub(crate) id: FileId,
}

/// Whether the claim on a published name is still this run's.
///
/// The claim is ours if the name still names the object this run created. A
/// name that holds something else — another run's published copy, or another
/// run's claim — is not ours, and the copy must not land on it: publishing
/// over another run's copy would leave that run reporting a backup that is
/// not on disk, which is the one thing the claim exists to prevent.
///
/// The answer is read at one moment, and the call that follows it is another
/// call: a claim taken away in between is still in reach. Nothing portable
/// makes the call that follows conditional on this answer.
fn claim_is_in_place(cand: &Path, claim: &NameClaim) -> bool {
    helpers::identity_at(cand).is_ok_and(|id| id == claim.id)
}

/// Drop the claim at a published name, and say whether the name still held
/// it.
///
/// The name is asked about **again** before the claim goes: a name another
/// run has taken over holds that run's copy, and that copy is not this run's
/// to remove — the copy is the one its run is about to report. The re-ask
/// happens between removal attempts too, so a claim taken over while a
/// removal is being retried is left alone from that attempt on.
///
/// **A removal that will not go renames the claim aside.** A removal that
/// fails transiently — a sharing lock another process holds for a moment,
/// the usual shape on a filesystem where removals contend — is tried again
/// a few times before it is given up on. Giving up on the removal does not
/// leave the claim where it is: the claim is renamed under
/// [`WORK_PREFIX`], a name no bound ranges over, so the leftover empty
/// file is never counted as a published copy and never kept by a bound in
/// place of a whole copy, and the published name is left free for the next
/// run. Only a claim that can neither be removed nor renamed aside stays
/// under the published prefix, and that leftover is logged rather than
/// silent: the publish has already failed loudly by then, so the warning
/// is the only trace that the *name* is not free.
///
/// The ask and the removal are two calls, and so are the ask and the rename
/// aside, so a takeover in between is still in reach either way: there is
/// no portable call that removes or moves a claim by what it is rather
/// than by what it is called. The gap is therefore one syscall wide, and
/// it cannot be closed. It is reachable only where the filesystem cannot
/// lock a file: a record a live run holds keeps a bound off the name until
/// the run opens its cache.
pub(crate) fn drop_the_claim(cand: &Path, claim: &NameClaim) -> bool {
    if !claim_is_in_place(cand, claim) {
        return false;
    }
    let mut last_err = None;
    for attempt in 0..CLAIM_REMOVAL_ATTEMPTS {
        match remove_claim_file(cand) {
            Ok(()) => return true,
            // Already gone: dropped, by us or by whoever took the name away.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) => last_err = Some(e),
        }
        if attempt + 1 < CLAIM_REMOVAL_ATTEMPTS {
            std::thread::sleep(std::time::Duration::from_millis(10));
            if !claim_is_in_place(cand, claim) {
                return false;
            }
        }
    }
    if let Some(e) = last_err {
        // The removal will not go, so the claim is renamed aside under a
        // working name before it is given up on: the bound ranges over the
        // published prefixes only, so a claim under a working prefix is
        // never counted as a published copy, and the published name is
        // free for the next run either way.
        match move_the_claim_aside(cand, claim) {
            // Moved aside: the published name no longer holds the claim.
            Ok(true) => {}
            // No longer ours to move: the name was taken over, and what is
            // there now is not this run's to move.
            Ok(false) => return false,
            Err(aside_err) => {
                warn!(
                    path = %cand.display(),
                    error = %e,
                    aside_error = %aside_err,
                    "the claim of a copy that did not land could not be removed or moved aside; the empty claim is left under a published name and counts as a published copy"
                );
            }
        }
    }
    true
}

/// Rename a claim that would not be removed under a working name.
///
/// The destination is **claimed first**, with the same exclusive creation a
/// working copy uses: a rename replaces whatever is at its destination, so
/// the rename may only ever land on a name this run claimed and holds
/// empty — never on a name another run picked, whose copy or claim it
/// would replace. The name is asked about again immediately before the
/// rename, so a claim taken over while the destination was being claimed
/// is left alone; the gap between that ask and the rename is the same
/// one-syscall gap the removal has.
///
/// The rename is within the claim's own folder, onto a name claimed by the
/// same exclusive create that made the claim itself, so it needs nothing
/// the claim's creation did not already need: no link and no lock. A
/// filesystem where even that rename fails keeps the claim where it is,
/// and the caller warns about the leftover.
///
/// The answer is whether the name was moved: `Ok(false)` says the name no
/// longer held this run's claim when it was asked, so there was nothing
/// this run's to move.
fn move_the_claim_aside(cand: &Path, claim: &NameClaim) -> std::io::Result<bool> {
    if !claim_is_in_place(cand, claim) {
        return Ok(false);
    }
    let parent = cand
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let aside_prefix = format!("{WORK_PREFIX}{}", helpers::ts_now());
    let aside = ClaimedTemp::claim(parent, &aside_prefix, "")?.keep()?;
    if !claim_is_in_place(cand, claim) {
        let _ = std::fs::remove_file(&aside);
        return Ok(false);
    }
    match rename_claim_aside_file(cand, &aside) {
        Ok(()) => Ok(true),
        Err(e) => {
            let _ = std::fs::remove_file(&aside);
            Err(e)
        }
    }
}

/// Rename a claim file under its claimed working name.
///
/// This is a plain rename within one folder, deliberately not
/// [`rename_onto`]: that seam models the publish rename failing, and a
/// claim that would not be removed is moved aside by a rename that really
/// happens. A rename that fails is not something a test can make the same
/// way on every platform, so the failure is injected here under
/// `#[cfg(test)]`: with the switch on, the rename fails the way it fails
/// when the file will not move.
fn rename_claim_aside_file(cand: &Path, aside: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if CLAIM_ASIDE_UNAVAILABLE.with(|f| f.get()) {
        return Err(std::io::Error::other("this file cannot be renamed aside"));
    }
    std::fs::rename(cand, aside)
}

// The test-only switch that makes renaming a claim aside fail.
#[cfg(test)]
std::thread_local! {
    pub(crate) static CLAIM_ASIDE_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How many times dropping a claim tries the removal before moving the
/// claim aside.
///
/// The retry is for the transient shape only — a sharing lock held for a
/// moment by another process. Three tries with a short pause between them
/// cover that shape without turning a permanently unremovable claim into a
/// wait: the publish has already failed, so the claim's removal is owed
/// seconds at most, never an unbounded spin.
const CLAIM_REMOVAL_ATTEMPTS: u32 = 3;

/// Remove a claim file.
///
/// A removal that fails is not something a test can make the same way on
/// every platform, so the failure is injected here under `#[cfg(test)]`:
/// with the switch on, the removal fails the way it fails when the file
/// will not go.
fn remove_claim_file(path: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if CLAIM_REMOVAL_UNAVAILABLE.with(|f| f.get()) {
        return Err(std::io::Error::other("this file cannot be removed"));
    }
    std::fs::remove_file(path)
}

// The test-only switch that makes removing a claim fail.
#[cfg(test)]
std::thread_local! {
    pub(crate) static CLAIM_REMOVAL_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The error a publish fails with when its claim was taken away.
fn claim_taken_away() -> std::io::Error {
    std::io::Error::other("the claimed name was taken away before the copy landed on it")
}

/// Remove the working copy of a published copy.
///
/// The working name is scratch: the copy now lives under its published name
/// alone, so the working name goes. A removal that fails is not a failure of
/// the publish — the copy is published and whole — so the caller warns about
/// the leftover rather than failing the run over it.
fn remove_working_copy(work: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if REMOVAL_UNAVAILABLE.with(|f| f.get()) {
        return Err(std::io::Error::other("this file cannot be removed"));
    }
    std::fs::remove_file(work)
}

/// Whether an error says the name was taken rather than that the copy failed.
fn name_is_taken(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::AlreadyExists
            | std::io::ErrorKind::DirectoryNotEmpty
            | std::io::ErrorKind::NotADirectory
    )
}

/// How many candidate names a claim tries before it gives up.
///
/// The `_2`, `_3` … spellings mean a candidate is only ever taken by a run
/// that collided on the same microsecond, so the bound is generous on
/// purpose: it is there so a pathological run of collisions cannot spin the
/// loop forever, not because the number is expected to be reached.
pub(crate) const MAX_CLAIM_ATTEMPTS: u32 = 1000;

/// Claim a free `<parent>/<prefix><ts>` sibling and return it.
///
/// The name is **claimed**, not chosen: the exclusive create is what takes
/// it, so two runs against one root cannot pick the same sibling. Probing
/// for a free name and then creating it has a window between the two, and
/// that window is exactly where two concurrent runs would collide.
///
/// The fallback names are the `_2`, `_3` … spellings the tool has always
/// used, so a run that collides on the timestamp still leaves a
/// recognisable sibling.
///
/// Production working names now come from the shared claim primitive (see
/// [`working_name`]), which folds the same start stamp into its prefix but
/// gets uniqueness from a random suffix instead of this `_2`, `_3` loop. The
/// primitive is kept for its tests, which pin the name family the tool has
/// always published under;
/// the published name itself is still claimed by [`publish_copy`], once the
/// copy is complete.
#[cfg(test)]
pub(crate) fn claim_sibling(parent: &Path, prefix: &str, stamp: &str) -> Result<PathBuf> {
    for n in 1..=MAX_CLAIM_ATTEMPTS {
        let cand = parent.join(candidate_name(prefix, stamp, n));
        // Ask first whether the name is taken: the error kind of an exclusive
        // create alone cannot tell an occupied name from one that cannot be
        // written here.
        match std::fs::symlink_metadata(&cand) {
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("stat {}", cand.display())),
        }
        let claimed = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
            .map(drop);
        match claimed {
            Ok(()) => return Ok(cand),
            Err(e) => {
                // A racing creator, or a candidate that appeared between the
                // stat and the claim: the name is ours only if we created it.
                match std::fs::symlink_metadata(&cand) {
                    Ok(_) => continue,
                    Err(_) => {
                        return Err(e).with_context(|| format!("claim {}", cand.display()));
                    }
                }
            }
        }
    }
    bail!(
        "no free backup name in {} after {MAX_CLAIM_ATTEMPTS} tries",
        parent.display()
    )
}

/// The `n`th candidate name for a prefix and a timestamp: the plain one, then
/// `_2`, `_3`, and so on.
pub(crate) fn candidate_name(prefix: &str, stamp: &str, n: u32) -> String {
    if n == 1 {
        format!("{prefix}{stamp}")
    } else {
        format!("{prefix}{stamp}_{n}")
    }
}

/// The filesystem half of publishing a copy.
///
/// The cross-process record protocol is supplied by the caller through
/// [`PublishHooks`]; this trait is only the partial-write and publish
/// mechanics that can be exercised against a plain filesystem.
pub(crate) trait Publisher {
    /// Copy `db_path` beside itself under `prefix`, returning the published
    /// path, or `None` when there was nothing to copy.
    fn copy_aside(
        &self,
        db_path: &Path,
        prefix: &str,
        label: &str,
        stamp: &mut dyn FnMut() -> String,
    ) -> Result<Option<PathBuf>>;
}

/// The default [`Publisher`]: real filesystem operations, with the
/// cross-process record protocol reached through [`PublishHooks`].
pub(crate) struct FsPublisher<H: PublishHooks> {
    hooks: H,
}

impl<H: PublishHooks> FsPublisher<H> {
    pub(crate) fn new(hooks: H) -> Self {
        Self { hooks }
    }
}

impl<H: PublishHooks> Publisher for FsPublisher<H> {
    fn copy_aside(
        &self,
        db_path: &Path,
        prefix: &str,
        label: &str,
        stamp: &mut dyn FnMut() -> String,
    ) -> Result<Option<PathBuf>> {
        self.copy_one(db_path, prefix, label, stamp)
    }
}

/// Remove a cache file.
///
/// A path that is already gone is not a failure: two runs bounding one
/// folder can pick the same sibling, and the second one to reach it finds
/// nothing there. This is the copy mechanic's own copy of the helper the
/// cache layer re-exports, so the publish mechanics do not depend on the
/// registries' module.
pub(crate) fn remove_cache_path(db_path: &Path) -> Result<()> {
    match std::fs::remove_file(db_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("remove {}", db_path.display())),
    }
    Ok(())
}

/// Create a unique working name under `parent` for a copy that starts now.
///
/// The start `stamp` is folded into the prefix so the name still says when the
/// copy began, but uniqueness and atomic creation come from the shared claim
/// primitive rather than from a hand-rolled `create_new` loop: the library
/// retries a collision with a fresh random suffix, so two runs cannot share a
/// working name. The returned path is kept — its removal is the publish's business,
/// and the working-copy failure seam has to stay under the publisher's
/// control — so no temporary object is dropped here.
fn working_name(parent: &Path, stamp: &str) -> Result<PathBuf> {
    let prefix = format!("{WORK_PREFIX}{stamp}");
    ClaimedTemp::claim(parent, &prefix, "")
        .and_then(ClaimedTemp::keep)
        .with_context(|| format!("create working file in {}", parent.display()))
}

/// The production entry point for a backup or snapshot copy.
///
/// The publisher is parameterised by the record hooks so the mechanics stay
/// testable against a plain filesystem; production supplies the cache layer's
/// real hooks. The `stamp` closure is called once for the working name and
/// once, later, for the published name — the two stamps say different things.
pub(crate) fn copy_aside(
    db_path: &Path,
    prefix: &str,
    label: &str,
    mut stamp: impl FnMut() -> String,
) -> Result<Option<PathBuf>> {
    FsPublisher::new(CacheHooks).copy_aside(db_path, prefix, label, &mut stamp)
}
