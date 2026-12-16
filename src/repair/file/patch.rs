//! The patch executor: one planned file rewritten from a single-file
//! diff slice, beside the chunk writers.
//!
//! Dispatch lives in `repair_one_file` (before mode resolution, after
//! the skip/dry-run gates the writers apply): a patch always lands
//! through the temp sibling and renames over the target, so it cannot
//! live inside either chunk writer. Dispatch requires an explicit
//! `--repair-mode temp` context (derivation produces candidates only
//! for such runs; the dispatch gate is the defensive half of that
//! rule), so `auto`/`inplace`/`discard` contexts never reach this
//! module. Every gate that fails downgrades
//! the file to the chunk writers exactly as an unpatched run — patch
//! failure is never a file error. The one exception is the write
//! ceiling: a tripped ceiling is a run stop
//! ([`PatchOutcome::CeilingStop`]), because chunk fallback would only
//! spend more against the same tripped meter.
//!
//! Integrity is two streamed MD5 gates (source before apply, diff file
//! before use) plus the temp writer's whole-file gate at promote,
//! behind which a wrong byte can never publish. The slice source is
//! injected as file + offset + length (the staging store's blob file
//! in the wired run, a fixture file in tests) and is read through
//! [`SliceClip`], a slice-relative seekable reader: the applier's
//! `SeekFrom::Start(0)` origin is the slice start, whatever the
//! slice's offset inside its file.

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use girpr_chunk_cost::nonneg;
use girpr_chunk_verify::digest_matches;
use girpr_repair_plan::{PatchCandidate, PlannedFile, est_file_download_bytes};

use super::temp::promote_tmp;
use super::{ChunkStats, FileCtx, FileId, FileWrites, Mode, note_write, reusable_verdict};
use crate::repair::diagnostics;
use crate::util;

/// The slice source type lives in the parent module beside the
/// `FileCtx` field that carries it, so every `FileCtx` constructor in
/// the `repair` tree can name the map's value type.
pub(super) use super::PatchSliceSource;

/// What one patch attempt decided.
pub(super) enum PatchOutcome {
    /// The slice produced the planned bytes and they were promoted.
    Applied(ChunkStats),
    /// A gate refused the patch; the file was left exactly as found
    /// (any patch temp deleted) and the chunk writers take it.
    Fallback(String),
    /// The write ceiling tripped mid-apply: the temp sibling is
    /// deleted and the run stops instead of falling back.
    CeilingStop,
}

/// Whether the target already is the planned file, by the same two
/// probes the writers use: a guarded plan-scan verdict when one is
/// reusable, else a fresh length + streamed-MD5 check. Only candidate
/// files pay for the fresh read, and only to keep the patcher from
/// rewriting a file the writers would have reported skipped.
pub(super) fn target_already_correct(
    ctx: &FileCtx,
    file_id: FileId,
    file: &PlannedFile,
    final_path: &Path,
) -> bool {
    if ctx.scan.is_some()
        && let Some(verdict) = reusable_verdict(ctx, file_id, file, std::fs::metadata(final_path))
        && verdict.file_len == nonneg(file.size)
    {
        return digest_matches(&file.md5, &verdict.file_md5.to_hex());
    }
    let Ok(meta) = std::fs::metadata(final_path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != nonneg(file.size) {
        return false;
    }
    let Ok(mut handle) = File::open(final_path) else {
        return false;
    };
    match util::md5::with_hash_scratch(|buf| {
        util::md5::md5_reader_digest_with_buf(&mut handle, buf)
    }) {
        Ok(digest) => digest_matches(&file.md5, &digest.to_hex()),
        Err(_) => false,
    }
}

/// Record and return one fallback. The counter and the warning are
/// the only trace a refused patch leaves besides the log; the file
/// itself is untouched by the fallback path.
fn fallback(file: &PlannedFile, reason: String) -> PatchOutcome {
    diagnostics::record_patch_fallback();
    tracing::warn!(file = %file.rel, reason = %reason, "patch attempt fell back to chunk writing");
    PatchOutcome::Fallback(reason)
}

/// Delete the patch temp sibling after a failure that already created
/// or truncated it. Patch temps are never resumed: a partial patched
/// file must not be trusted by chunk resume beyond its per-chunk
/// re-validation, and a clean delete removes the question.
fn delete_patch_tmp(tmp_path: &Path) {
    match std::fs::remove_file(tmp_path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            tracing::warn!(tmp = %tmp_path.display(), error = %e, "cannot delete the failed patch temp file");
        }
    }
}

/// A write to the patch temp sibling that charges the live write
/// ceiling per piece, like the sink seam. A refusal trips the run's
/// write stop (inside [`super::reserve_write`]) and records
/// `tripped` here, so the executor propagates a stop instead of
/// falling back into chunk writing against a tripped ceiling.
struct CeilingWriter<'a> {
    ctx: &'a FileCtx,
    inner: &'a mut File,
    written: u64,
    tripped: bool,
}

impl Write for CeilingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.tripped {
            return Err(io::Error::other("write-bytes ceiling reached"));
        }
        if super::reserve_write(self.ctx, buf.len() as u64).is_err() {
            self.tripped = true;
            return Err(io::Error::other("write-bytes ceiling reached"));
        }
        // The piece is reserved whole above; land it whole so the
        // reservation and the bytes can never disagree by a partial
        // `write`. On error some bytes may have landed — the temp is
        // deleted on every failure path, so that is accounted spend,
        // like an abandoned chunk attempt's.
        self.inner.write_all(buf)?;
        self.written = self.written.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A bounded, slice-relative reader over one window of a file.
///
/// `SeekFrom::Start(0)` is the slice start and every seek is resolved
/// against the slice window before it reaches the file, so the
/// applier's absolute section seeks land inside
/// `[offset, offset + length)` whatever that offset is. `std`'s
/// `Take` cannot promise this (its `Start` origin is the file's), so
/// the clip is spelled out here and pinned by test.
struct SliceClip {
    inner: File,
    start: u64,
    len: u64,
    pos: u64,
}

impl SliceClip {
    fn new(mut inner: File, start: u64, len: u64) -> io::Result<Self> {
        inner.seek(SeekFrom::Start(start))?;
        Ok(Self {
            inner,
            start,
            len,
            pos: 0,
        })
    }
}

impl Read for SliceClip {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.len.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        // `want <= buf.len()` by the `min`, so the cast cannot
        // truncate and the slice index cannot exceed the buffer.
        let want = remaining.min(buf.len() as u64) as usize;
        if want == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..want])?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Seek for SliceClip {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target: i128 = match from {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::End(d) => self.len as i128 + i128::from(d),
            SeekFrom::Current(d) => self.pos as i128 + i128::from(d),
        };
        let target = u64::try_from(target).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek lands outside the slice")
        })?;
        let absolute = self.start.checked_add(target).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek overflows the slice file")
        })?;
        self.inner.seek(SeekFrom::Start(absolute))?;
        self.pos = target;
        Ok(target)
    }
}

/// Stream one planned file through its candidate slice, or fall back.
///
/// Gates, in order — any failure is a chunk fallback with the temp
/// sibling deleted if it was created and the target untouched:
/// candidate present; manifest gates (`patch_mode` 0 or 2, no declared
/// encryption); an injected slice source whose length is the
/// candidate's saturated `diff_length` and beats the file's
/// chunk-download estimate; disk-plan figures covering this file;
/// source verification (below); the diff file's MD5 over the whole
/// slice source when declared;
/// and mode/magic agreement. Only then is the temp sibling created,
/// written through a [`CeilingWriter`], gated whole-file at promote
/// (the temp writer's gate), and renamed over the target.
///
/// Source rule (mode 2 only — a mode-0 literal needs no old data):
/// `original_file_name` non-empty names the old file, `clean_rel`-
/// validated and resolved under the install root, verified regular,
/// exact size and streamed MD5; empty with a nonzero declared
/// original size means the planned path itself is the old file, same
/// verification; empty with size zero is an empty old stream.
pub(super) fn attempt_patch(
    ctx: &FileCtx,
    file_id: FileId,
    file: &PlannedFile,
    final_path: &Path,
    tmp_path: &Path,
    writes: &mut FileWrites,
) -> PatchOutcome {
    let Some(candidate) = ctx.patch_candidates.get(&file.rel) else {
        return fallback(file, "no patch candidate for this file".to_string());
    };
    // Manifest-level gates. Encryption is a hard gate when declared;
    // compression is only logged here — a compressed slice is refused
    // per-slice by the applier (or by the slice/target MD5 gates for a
    // literal), which is the fallback the wiring plan settled on.
    if let Some(encryption) = &candidate.encryption
        && !encryption.is_empty()
        && encryption != "0"
        && !encryption.eq_ignore_ascii_case("none")
    {
        return fallback(
            file,
            format!("patch encryption {encryption:?} is unsupported"),
        );
    }
    if let Some(compression) = &candidate.compression
        && !compression.is_empty()
        && compression != "0"
    {
        tracing::debug!(file = %file.rel, compression = %compression, "patch slice declares compression; expecting the per-slice refusal");
    }
    if candidate.patch_mode != 0 && candidate.patch_mode != 2 {
        return fallback(
            file,
            format!("unsupported patch_mode {}", candidate.patch_mode),
        );
    }

    let Some(slice) = ctx.patch_slices.get(&file.rel) else {
        return fallback(
            file,
            "no fetched slice source for the candidate".to_string(),
        );
    };
    let wire = nonneg(candidate.diff_length);
    if slice.length != wire {
        return fallback(
            file,
            format!(
                "slice source length {} does not match the candidate's diff_length {wire}",
                slice.length
            ),
        );
    }
    // The patch must beat the chunk-download estimate by the same
    // saturating fold the plan figures use; staged exclusion is not
    // threaded here, so the estimate is the unstaged one — the shipped
    // gate (see *Patch executor* in `docs/girpr/machine-contracts.md`).
    let estimate = est_file_download_bytes(file, ctx.local_map.get(&file.rel), None);
    if wire >= estimate {
        return fallback(
            file,
            format!(
                "patch slice ({wire} bytes) is not smaller than the chunk download estimate ({estimate} bytes)"
            ),
        );
    }

    // Temp space: the disk plan's per-file figure must cover this
    // file. No figures for the run means no patch — conservative; the
    // wiring builds figures against the filtered plan whenever
    // candidates exist.
    match &ctx.disk {
        Some(disk) if disk.for_id(file_id).is_some() => {}
        Some(_) => {
            return fallback(
                file,
                "the disk plan has no figure for this file".to_string(),
            );
        }
        None => {
            return fallback(file, "no disk figures for this run".to_string());
        }
    }

    // Source gate (mode 2). The spelling is validated for any mode,
    // so an escaping `original_file_name` never reaches a filesystem
    // open; only mode 2 opens and verifies the source it will read.
    // Resolution is the shared [`resolve_patch_source`] helper: the
    // execute half's pre-download pre-filter resolves and verifies
    // through the same code (verify-only, handle dropped), and this
    // executor keeps the authoritative revalidation -- gate order and
    // wording are unchanged by the factoring.
    let mut source_file: Option<File> = None;
    match resolve_patch_source(&ctx.game_dir, ctx.root.as_ref(), final_path, candidate) {
        Ok(Some(source_path)) => match open_and_verify_source(&source_path, candidate, file) {
            Ok(handle) => source_file = Some(handle),
            Err(reason) => return fallback(file, reason),
        },
        Ok(None) => {}
        Err(reason) => return fallback(file, reason),
    }

    // Slice source: bounded by framing, MD5-gated when declared, and
    // (mode 2) magic-checked before any byte is produced. All of this
    // happens before the temp sibling exists.
    let slice_file = match File::open(&slice.file) {
        Ok(handle) => handle,
        Err(e) => {
            return fallback(
                file,
                format!("cannot open the slice source {}: {e}", slice.file.display()),
            );
        }
    };
    let slice_end = match slice.offset.checked_add(slice.length) {
        Some(end) => end,
        None => {
            return fallback(file, "slice offset + length overflows".to_string());
        }
    };
    match slice_file.metadata() {
        Ok(meta) if meta.is_file() && meta.len() >= slice_end => {}
        Ok(meta) if !meta.is_file() => {
            return fallback(file, "the slice source is not a regular file".to_string());
        }
        Ok(_) => {
            return fallback(
                file,
                "the slice extends past the end of its source file".to_string(),
            );
        }
        Err(e) => {
            return fallback(
                file,
                format!("cannot stat the slice source {}: {e}", slice.file.display()),
            );
        }
    }
    if !candidate.diff_file_md5.is_empty() {
        // `diff_file_md5` is the digest of the whole diff file (the bundle
        // object the slice is cut from), not of the slice window: the
        // size/md5 pair names the downloadable file, and the offset/length
        // pair then slices into it. The gate therefore digests the slice
        // source whole — in the wired run that source is the staging
        // store's blob, so one digest covers every slice cut from it.
        let mut handle = slice_file;
        let digest = util::md5::with_hash_scratch(|buf| {
            util::md5::md5_reader_digest_with_buf(&mut handle, buf)
        });
        match digest {
            Ok(digest) if digest_matches(&candidate.diff_file_md5, &digest.to_hex()) => {}
            Ok(digest) => {
                return fallback(
                    file,
                    format!(
                        "patch diff-file md5 mismatch: expect {} got {}",
                        candidate.diff_file_md5,
                        digest.to_hex()
                    ),
                );
            }
            Err(e) => {
                return fallback(file, format!("cannot digest the patch diff file: {e:#}"));
            }
        }
        // Reopen for the clip reader below: the digest walk left this
        // handle at the slice end, and the clip wants a fresh origin.
        let slice_file = match File::open(&slice.file) {
            Ok(handle) => handle,
            Err(e) => {
                return fallback(
                    file,
                    format!(
                        "cannot reopen the slice source {}: {e}",
                        slice.file.display()
                    ),
                );
            }
        };
        return attempt_with_slice(
            ctx,
            candidate,
            slice,
            slice_file,
            source_file,
            file,
            final_path,
            tmp_path,
            writes,
        );
    }
    attempt_with_slice(
        ctx,
        candidate,
        slice,
        slice_file,
        source_file,
        file,
        final_path,
        tmp_path,
        writes,
    )
}

/// Resolve the patch source file a candidate reads its old bytes
/// from, or `None` when the candidate needs no source read: a mode-0
/// literal, or a mode-2 diff against an empty old (`original_file_name`
/// empty and declared original size zero). A non-empty
/// `original_file_name` is `clean_rel`-validated and resolved under
/// the install root for every mode (so an escaping spelling is
/// refused before any filesystem open); empty with a nonzero declared
/// size reads the planned path itself. Shared by [`attempt_patch`]
/// (which keeps and rewinds the verified handle) and the execute
/// half's pre-download pre-filter (which only asks whether the source
/// is intact). The error strings are the executor's fallback reasons,
/// spelled here once so both consumers word a refusal identically.
pub(in crate::repair) fn resolve_patch_source(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    final_path: &Path,
    candidate: &PatchCandidate,
) -> Result<Option<std::path::PathBuf>, String> {
    if !candidate.original_file_name.is_empty() {
        let cleaned = util::clean_rel(&candidate.original_file_name).map_err(|e| {
            format!(
                "original_file_name {:?} does not clean: {e:#}",
                candidate.original_file_name
            )
        })?;
        if candidate.patch_mode == 2 {
            let source_path = util::resolve_rel(game_dir, root, &cleaned).map_err(|e| {
                format!("patch source path for {cleaned:?} does not resolve: {e:#}")
            })?;
            return Ok(Some(source_path));
        }
        return Ok(None);
    }
    if candidate.patch_mode == 2 && nonneg(candidate.original_file_size) > 0 {
        return Ok(Some(final_path.to_path_buf()));
    }
    Ok(None)
}

/// Whether a candidate's patch source is intact, for the execute
/// half's validate-before-download pre-filter: resolve the source
/// through [`resolve_patch_source`] and verify it with
/// [`open_and_verify_source`], dropping the handle. A candidate that
/// needs no source read (mode 0, or mode-2 empty-old) passes with no
/// I/O. This never substitutes for the executor's own gate --
/// [`attempt_patch`] re-resolves and re-verifies authoritatively,
/// so a source swapped between the pre-filter and the attempt is
/// still refused there.
pub(in crate::repair) fn verify_patch_source(
    game_dir: &Path,
    root: Option<&util::PathRoot>,
    final_path: &Path,
    candidate: &PatchCandidate,
    file: &PlannedFile,
) -> Result<(), String> {
    match resolve_patch_source(game_dir, root, final_path, candidate)? {
        Some(source_path) => {
            open_and_verify_source(&source_path, candidate, file)?;
            Ok(())
        }
        None => Ok(()),
    }
}

/// Open a patch source and verify it against the candidate's declared
/// original size and MD5: regular file, exact length, streamed digest.
/// The returned handle is rewound to the start, ready for the applier
/// (the digest walk itself seeks to the beginning, but the handle's
/// position after it is the end — the rewind is spelled out so the
/// next reader never inherits a position by accident).
pub(in crate::repair) fn open_and_verify_source(
    path: &Path,
    candidate: &PatchCandidate,
    file: &PlannedFile,
) -> Result<File, String> {
    let mut handle = File::open(path)
        .map_err(|e| format!("cannot open the patch source {}: {e}", path.display()))?;
    let meta = handle
        .metadata()
        .map_err(|e| format!("cannot stat the patch source {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "patch source {} is not a regular file for {}",
            path.display(),
            file.rel
        ));
    }
    let want_size = nonneg(candidate.original_file_size);
    if meta.len() != want_size {
        return Err(format!(
            "patch source size {} != original_file_size {want_size} for {}",
            meta.len(),
            file.rel
        ));
    }
    let digest =
        util::md5::with_hash_scratch(|buf| util::md5::md5_reader_digest_with_buf(&mut handle, buf))
            .map_err(|e| format!("cannot digest the patch source {}: {e:#}", path.display()))?;
    if !digest_matches(&candidate.original_file_md5, &digest.to_hex()) {
        return Err(format!(
            "patch source md5 mismatch for {}: expect {} got {}",
            file.rel,
            candidate.original_file_md5,
            digest.to_hex()
        ));
    }
    handle
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("cannot rewind the patch source {}: {e}", path.display()))?;
    Ok(handle)
}

/// The second half of [`attempt_patch`], entered once every pre-temp
/// gate has passed: magic agreement, temp creation, the bounded
/// produce, and the promoted publish. From the temp's creation on,
/// every failure deletes the temp sibling; a tripped write ceiling
/// propagates as a stop.
#[allow(clippy::too_many_arguments)]
fn attempt_with_slice(
    ctx: &FileCtx,
    candidate: &PatchCandidate,
    slice: &PatchSliceSource,
    slice_file: File,
    mut source_file: Option<File>,
    file: &PlannedFile,
    final_path: &Path,
    tmp_path: &Path,
    writes: &mut FileWrites,
) -> PatchOutcome {
    if candidate.patch_mode == 2 {
        // Read only the prefix the magic check needs, through the
        // source handle itself: seek back to the slice start after.
        let mut prefix_handle = match slice_file.try_clone() {
            Ok(handle) => handle,
            Err(e) => {
                return fallback(file, format!("cannot clone the slice source handle: {e}"));
            }
        };
        let mut prefix = [0u8; 8];
        let mut read = 0usize;
        let seeked = prefix_handle.seek(SeekFrom::Start(slice.offset));
        if seeked.is_err() {
            return fallback(file, "cannot seek to the slice start".to_string());
        }
        while read < prefix.len() {
            match prefix_handle.read(&mut prefix[read..]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) => {
                    return fallback(file, format!("cannot read the slice magic: {e}"));
                }
            }
        }
        if !girpr_hdiffpatch::is_hdiff13_slice_prefix(&prefix[..read]) {
            return fallback(
                file,
                "mode 2 slice does not start with the HDIFF13& magic".to_string(),
            );
        }
    }

    let mut tmp_file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp_path)
    {
        Ok(handle) => handle,
        Err(e) => {
            return fallback(
                file,
                format!("cannot create the patch temp {}: {e}", tmp_path.display()),
            );
        }
    };

    let mut clip = match SliceClip::new(slice_file, slice.offset, slice.length) {
        Ok(clip) => clip,
        Err(e) => {
            drop(tmp_file);
            delete_patch_tmp(tmp_path);
            return fallback(file, format!("cannot position the slice clip: {e}"));
        }
    };
    // The source handle is held only while the applier reads it; it
    // is dropped with the writer below, before any promote (a
    // same-path source must not hold the target open across the
    // rename on Windows).
    let (produced, tripped, written, flushed) = {
        let mut writer = CeilingWriter {
            ctx,
            inner: &mut tmp_file,
            written: 0,
            tripped: false,
        };
        let produced: Result<u64, String> = if candidate.patch_mode == 0 {
            copy_literal(&mut clip, &mut writer, slice.length)
        } else {
            apply_slice(source_file.as_mut(), &mut clip, &mut writer)
        };
        let tripped = writer.tripped;
        let written = writer.written;
        let flushed = writer.flush();
        (produced, tripped, written, flushed)
    };
    drop(source_file);
    drop(clip);
    drop(tmp_file);

    if tripped {
        delete_patch_tmp(tmp_path);
        tracing::warn!(file = %file.rel, "write-bytes ceiling reached -> stopping the run");
        return PatchOutcome::CeilingStop;
    }
    if let Err(reason) = produced {
        delete_patch_tmp(tmp_path);
        return fallback(file, reason);
    }
    if let Err(e) = flushed {
        delete_patch_tmp(tmp_path);
        return fallback(file, format!("cannot flush the patch temp: {e}"));
    }

    let stats_in = ChunkStats {
        chunks_total: file.chunks.len() as u64,
        ..ChunkStats::default()
    };
    match promote_tmp(
        file,
        tmp_path,
        final_path,
        &stats_in,
        &FileWrites::default(),
    ) {
        Ok(mut stats) => {
            // Settle the settled write figure once, here at the
            // successful promote — the temp path settles per chunk as
            // it writes, but a patch's gate is whole-file at promote,
            // so the bytes settle when they publish. The settle
            // commits either way (the bytes landed); a verified
            // refusal has already tripped the stop inside
            // `note_write` and logged there.
            let _ = note_write(ctx, writes, written);
            stats.settled_writes = writes.settled;
            stats.mode = Mode::Temp;
            diagnostics::record_patch_applied();
            tracing::info!(file = %file.rel, bytes = written, "patch applied");
            PatchOutcome::Applied(stats)
        }
        Err(e) => {
            // `promote_tmp` deletes the temp on a length/digest
            // verdict; the digest-unavailable arm leaves it, and a
            // patch temp is never resumed either way.
            delete_patch_tmp(tmp_path);
            fallback(file, format!("patch promote refused: {e:#}"))
        }
    }
}

impl PatchOutcome {
    /// The fallback reason, for tests and logs that name it.
    #[cfg(test)]
    fn reason(&self) -> Option<&str> {
        match self {
            PatchOutcome::Fallback(reason) => Some(reason),
            PatchOutcome::Applied(_) | PatchOutcome::CeilingStop => None,
        }
    }
}

/// Bounded literal copy (mode 0): the slice is the file. Copies
/// through a fixed scratch piece into the ceiling writer and refuses
/// a slice that ends early.
fn copy_literal(
    clip: &mut SliceClip,
    writer: &mut CeilingWriter<'_>,
    length: u64,
) -> Result<u64, String> {
    let mut scratch: Vec<u8> = Vec::new();
    let buf = girpr_util_io::scratch(&mut scratch, super::COPY_BUF.min(length as usize));
    let mut total: u64 = 0;
    loop {
        let n = clip
            .read(buf)
            .map_err(|e| format!("cannot read the literal slice: {e}"))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("cannot write the patch temp: {e}"))?;
        total = total.saturating_add(n as u64);
    }
    if total != length {
        return Err(format!(
            "literal slice ended after {total} of {length} bytes"
        ));
    }
    Ok(total)
}

/// One library apply (mode 2) against the source handle, or an empty
/// old stream when the candidate declares none. The library refuses
/// a header old size that disagrees with the stream it is handed;
/// the source gate above has already verified the size and digest,
/// so that refusal here means the slice disagrees with its manifest.
fn apply_slice(
    mut source: Option<&mut File>,
    clip: &mut SliceClip,
    writer: &mut CeilingWriter<'_>,
) -> Result<u64, String> {
    let result = match source.as_mut() {
        Some(old) => girpr_hdiffpatch::apply(&mut **old, clip, writer),
        None => {
            let mut empty: Cursor<&[u8]> = Cursor::new(&[]);
            girpr_hdiffpatch::apply(&mut empty, clip, writer)
        }
    };
    result.map_err(|e| format!("hdiffpatch refused the slice: {e}"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use girpr_repair_plan::{LocalChunkMap, PatchCandidate, RepairPlan};
    use girpr_repair_policy::RepairMode;

    use super::*;
    use crate::report::Summary;
    use crate::retry::BackoffPolicy;
    use crate::sophon::SophonChunk;

    /// The hand-computed literal-only slice from the applier's vector
    /// suite: empty old, produces `hi`.
    const HI_SLICE: &[u8] = &[
        0x48, 0x44, 0x49, 0x46, 0x46, 0x31, 0x33, 0x26, // "HDIFF13&"
        0x00, // compressType: empty
        0x02, // newSize = 2
        0x00, // oldSize = 0
        0x00, // coverCount = 0
        0x00, 0x00, // covers: (0, 0)
        0x01, 0x00, // rleCtrl: (1, 0)
        0x00, 0x00, // rleCode: (0, 0)
        0x02, 0x00, // newDataDiff: (2, 0)
        0x01, // rleCtrl: fill-0 run, value 1 -> length 2
        b'h', b'i',
    ];

    /// The hand-computed single-cover slice: delta 0 over a 3-byte old,
    /// produces the old bytes verbatim.
    const COVER_SLICE: &[u8] = &[
        0x48, 0x44, 0x49, 0x46, 0x46, 0x31, 0x33, 0x26, // "HDIFF13&"
        0x00, // compressType: empty
        0x03, // newSize = 3
        0x03, // oldSize = 3
        0x01, // coverCount = 1
        0x03, 0x00, // covers: (3, 0)
        0x01, 0x00, // rleCtrl: (1, 0)
        0x00, 0x00, // rleCode: (0, 0)
        0x00, 0x00, // newDataDiff: (0, 0)
        0x00, 0x00, 0x03, // cover: delta +0, copyLength 0, coverLength 3
        0x02, // rleCtrl: fill-0 run, value 2 -> length 3
    ];

    fn md5_hex(bytes: &[u8]) -> String {
        util::md5::md5_digest(bytes).to_hex()
    }

    fn planned(rel: &str, data: &[u8], compressed: i64) -> PlannedFile {
        PlannedFile {
            rel: rel.into(),
            size: data.len() as i64,
            md5: md5_hex(data),
            url_prefix: Arc::from(""),
            chunks: vec![SophonChunk {
                id: "c0".into(),
                uncompressed_md5: md5_hex(data),
                offset: 0,
                compressed_size: compressed,
                uncompressed_size: data.len() as i64,
                unknown: 0,
                compressed_md5: String::new(),
            }],
        }
    }

    fn candidate(patch_mode: i32, slice_len: u64) -> PatchCandidate {
        PatchCandidate {
            patch_mode,
            diff_id: "d0".into(),
            diff_file_size: 0,
            diff_file_md5: String::new(),
            diff_offset: 0,
            diff_length: slice_len as i64,
            original_file_name: String::new(),
            original_file_size: 0,
            original_file_md5: String::new(),
            encryption: None,
            compression: None,
        }
    }

    /// A context over one planned file with disk figures for it, the
    /// candidate and slice source installed for `rel`.
    fn patch_ctx(
        game_dir: &Path,
        file: PlannedFile,
        cand: PatchCandidate,
        slice: PatchSliceSource,
        summary: Arc<Summary>,
    ) -> FileCtx {
        let plan = Arc::new(RepairPlan::from_files("", vec![file.clone()]));
        let rel = file.rel.clone();
        let mut candidates = HashMap::new();
        candidates.insert(rel.clone(), cand);
        let mut slices = HashMap::new();
        slices.insert(rel, slice);
        FileCtx {
            game_dir: game_dir.to_path_buf(),
            root: None,
            http: reqwest::Client::new(),
            decoders: Arc::new(girpr_fetch::sophon::DecodePool::new()),
            plan,
            local_map: Arc::new(LocalChunkMap::new()),
            staging: None,
            scan: None,
            summary,
            job_mem_budget: None,
            recorder: None,
            dry_run: false,
            repair_mode: RepairMode::Temp,
            chunk_window: crate::repair::file::CHUNK_FETCH_WINDOW,
            backoff: BackoffPolicy::none(),
            patch_candidates: Arc::new(candidates),
            patch_slices: Arc::new(slices),
            disk: None,
        }
    }

    fn with_disk(ctx: &mut FileCtx) {
        let plan = Arc::clone(&ctx.plan);
        let game_dir = ctx.game_dir.clone();
        ctx.disk = Some(Arc::new(crate::repair::scope::report::DiskPlan::new(
            &game_dir,
            None,
            &plan,
            RepairMode::Temp,
            1,
        )));
    }

    /// Mode 0: the slice is the file; a bounded copy publishes it.
    #[test]
    fn patch_mode0_literal_copy_applies() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "mode0");
        let literal = b"literal-new-bytes";
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, literal).unwrap();
        let file = planned("new.dat", literal, 10_000);
        let summary = Arc::new(Summary::new());
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, literal.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::clone(&summary),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        let tmp_path = dir.join("new.dat.tmp");
        let mut writes = FileWrites::default();

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut writes,
        );

        assert!(
            matches!(outcome, PatchOutcome::Applied(_)),
            "literal copy applies: {:?}",
            outcome.reason()
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), literal);
        assert!(!tmp_path.exists(), "promotion consumes the temp");
        assert_eq!(writes.settled, literal.len() as u64);
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 1);
        assert_eq!(diag.patch_fallbacks, 0);
    }

    /// Mode 2 with no original name: empty-old apply through the
    /// library, against the hand-computed slice.
    #[test]
    fn patch_mode2_empty_old_applies() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "empty_old");
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, HI_SLICE).unwrap();
        let file = planned("new.dat", b"hi", 10_000);
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(2, HI_SLICE.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: HI_SLICE.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(
            matches!(outcome, PatchOutcome::Applied(_)),
            "empty-old apply works: {:?}",
            outcome.reason()
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), b"hi");
    }

    /// Mode 2 through the library against a hand-encoded cover slice
    /// sitting at a non-zero offset inside a larger bundle fixture:
    /// the clip reader's slice-relative seeks are what make this
    /// apply at all.
    #[test]
    fn patch_mode2_library_apply_at_a_nonzero_slice_offset() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "offset");
        let old_bytes: [u8; 3] = [0x10, 0x20, 0x30];
        std::fs::write(dir.join("old.dat"), old_bytes).unwrap();
        let mut bundle: Vec<u8> = b"JUNKJUNK".to_vec();
        bundle.extend_from_slice(COVER_SLICE);
        bundle.extend_from_slice(b"TAIL");
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, &bundle).unwrap();

        let file = planned("new.dat", &old_bytes, 10_000);
        let mut cand = candidate(2, COVER_SLICE.len() as u64);
        cand.original_file_name = "old.dat".into();
        cand.original_file_size = 3;
        cand.original_file_md5 = md5_hex(&old_bytes);
        // The declared digest covers the whole diff file (this bundle
        // fixture, junk and tail included), not the slice window.
        cand.diff_file_md5 = md5_hex(&bundle);
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            cand,
            PatchSliceSource {
                file: slice_path,
                offset: 8,
                length: COVER_SLICE.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(
            matches!(outcome, PatchOutcome::Applied(_)),
            "offset slice applies: {:?}",
            outcome.reason()
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), old_bytes);
        assert_eq!(
            std::fs::read(dir.join("old.dat")).unwrap(),
            old_bytes,
            "the source is read-only throughout"
        );
    }

    /// The clip reader itself: reads stop at the window end and seeks
    /// resolve against the slice start, not the file's.
    #[test]
    fn patch_slice_clip_reads_and_seeks_relative_to_the_slice() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "clip");
        let path = dir.join("bundle.bin");
        std::fs::write(&path, b"0123456789ABCDEF").unwrap();
        let mut clip = SliceClip::new(File::open(&path).unwrap(), 4, 6).unwrap();
        let mut buf = [0u8; 16];
        let n = clip.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"456789", "reads stop at the window end");

        assert_eq!(clip.seek(SeekFrom::Start(2)).unwrap(), 2);
        let n = clip.read(&mut buf).unwrap();
        assert_eq!(
            &buf[..n],
            b"6789",
            "a Start seek repositions inside the window"
        );

        assert_eq!(clip.seek(SeekFrom::Current(-1)).unwrap(), 5);
        let n = clip.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"9");

        assert_eq!(clip.seek(SeekFrom::End(0)).unwrap(), 6);
        assert_eq!(clip.read(&mut buf).unwrap(), 0, "the window end is EOF");

        assert!(clip.seek(SeekFrom::Current(-100)).is_err());
    }

    /// Source MD5 mismatch: fallback before any temp exists, the
    /// target byte-identical.
    #[test]
    fn patch_source_md5_mismatch_falls_back_and_leaves_no_temp() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "source_md5");
        let old_bytes: [u8; 3] = [0x10, 0x20, 0x30];
        std::fs::write(dir.join("old.dat"), old_bytes).unwrap();
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, COVER_SLICE).unwrap();

        let file = planned("new.dat", &old_bytes, 10_000);
        let mut cand = candidate(2, COVER_SLICE.len() as u64);
        cand.original_file_name = "old.dat".into();
        cand.original_file_size = 3;
        cand.original_file_md5 = md5_hex(b"not the old bytes");
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            cand,
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: COVER_SLICE.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        std::fs::write(&final_path, b"keepme").unwrap();
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(matches!(outcome, PatchOutcome::Fallback(_)));
        assert!(
            outcome.reason().unwrap().contains("source md5"),
            "the source gate names itself: {:?}",
            outcome.reason()
        );
        assert!(!tmp_path.exists(), "no patch temp survives a fallback");
        assert_eq!(std::fs::read(&final_path).unwrap(), b"keepme");
        assert_eq!(diagnostics::take().patch_fallbacks, 1);
    }

    /// Target MD5 mismatch at promote: the literal produced the
    /// planned length but not the planned bytes, so the whole-file
    /// gate refuses, the temp is deleted, and the file falls back.
    #[test]
    fn patch_target_md5_mismatch_at_promote_falls_back() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "target_md5");
        let literal = b"wrong-bytes!!";
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, literal).unwrap();
        // Same length as the literal, different bytes: the planned
        // file is the other spelling.
        let file = planned("new.dat", b"right-bytes!!", 10_000);
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, literal.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        std::fs::write(&final_path, b"keepme").unwrap();
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "promote refusal falls back: {:?}",
            outcome.reason()
        );
        assert!(!tmp_path.exists());
        assert_eq!(std::fs::read(&final_path).unwrap(), b"keepme");
    }

    /// A zstd-named slice is refused by the library's raw-only gate
    /// and downgraded to a fallback, never a file error.
    #[test]
    fn patch_unsupported_compression_falls_back() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "zstd");
        let mut slice_bytes: Vec<u8> = b"HDIFF13&zstd\0".to_vec();
        slice_bytes.extend_from_slice(&[0u8; 11]);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, &slice_bytes).unwrap();
        let file = planned("new.dat", b"abc", 10_000);
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(2, slice_bytes.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: slice_bytes.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "unsupported compression falls back: {:?}",
            outcome.reason()
        );
        assert!(
            outcome.reason().unwrap().contains("hdiffpatch refused"),
            "the library refusal is named: {:?}",
            outcome.reason()
        );
        assert!(!tmp_path.exists());
        assert!(!final_path.exists());
    }

    /// A write-ceiling trip is a stop, not a fallback: the temp is
    /// deleted, no fallback is counted, and the run's write stop is
    /// tripped for every later unit to see.
    #[test]
    fn patch_write_ceiling_trip_stops_without_falling_back() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "ceiling");
        let literal = b"literal-new-bytes";
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, literal).unwrap();
        let file = planned("new.dat", literal, 10_000);
        let mut summary = Summary::new();
        summary.set_write_limit(Some(4));
        let summary = Arc::new(summary);
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, literal.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::clone(&summary),
        );
        with_disk(&mut ctx);
        let final_path = dir.join("new.dat");
        std::fs::write(&final_path, b"keepme").unwrap();
        let tmp_path = dir.join("new.dat.tmp");

        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &final_path,
            &tmp_path,
            &mut FileWrites::default(),
        );

        assert!(
            matches!(outcome, PatchOutcome::CeilingStop),
            "a tripped write ceiling stops: {:?}",
            outcome.reason()
        );
        assert!(
            !tmp_path.exists(),
            "the patch temp is deleted on a stop too"
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), b"keepme");
        let diag = diagnostics::take();
        assert_eq!(
            diag.patch_fallbacks, 0,
            "a stop is not counted as a fallback"
        );
        assert_eq!(diag.patch_applied, 0);
        assert_eq!(
            summary.stopped_by(),
            crate::repair::scope::ledger::StoppedBy::Write
        );
        assert_eq!(summary.write.live(), 0, "the refused piece charged nothing");
    }

    /// Mode 1 (grouped with literal in the proto comment, never
    /// observed) and a mode-2 slice without the magic both fall back;
    /// so does a slice that does not beat the chunk estimate, and a
    /// run with no disk figures.
    #[test]
    fn patch_mode_gates_and_estimate_gate_fall_back() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "gates");
        let literal = b"literal-new-bytes";
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, literal).unwrap();
        let file = planned("new.dat", literal, 10_000);

        // Mode 1.
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(1, literal.len() as u64),
            PatchSliceSource {
                file: slice_path.clone(),
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &dir.join("new.dat"),
            &dir.join("new.dat.tmp"),
            &mut FileWrites::default(),
        );
        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "mode 1 falls back"
        );
        assert!(outcome.reason().unwrap().contains("patch_mode 1"));

        // Mode 2 without the magic.
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(2, literal.len() as u64),
            PatchSliceSource {
                file: slice_path.clone(),
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &dir.join("new.dat"),
            &dir.join("new.dat.tmp"),
            &mut FileWrites::default(),
        );
        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "non-magic falls back"
        );
        assert!(outcome.reason().unwrap().contains("magic"));

        // Slice not smaller than the chunk estimate (compressed 10 <
        // wire 17).
        let small = planned("new.dat", literal, 10);
        let mut ctx = patch_ctx(
            &dir,
            small.clone(),
            candidate(0, literal.len() as u64),
            PatchSliceSource {
                file: slice_path.clone(),
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        with_disk(&mut ctx);
        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &small,
            &dir.join("new.dat"),
            &dir.join("new.dat.tmp"),
            &mut FileWrites::default(),
        );
        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "a slice that does not beat the estimate falls back"
        );
        assert!(outcome.reason().unwrap().contains("not smaller"));

        // No disk figures for the run.
        let ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, literal.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: literal.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        let outcome = attempt_patch(
            &ctx,
            FileId::new(0),
            &file,
            &dir.join("new.dat"),
            &dir.join("new.dat.tmp"),
            &mut FileWrites::default(),
        );
        assert!(
            matches!(outcome, PatchOutcome::Fallback(_)),
            "no disk figures falls back"
        );
        assert!(outcome.reason().unwrap().contains("no disk figures"));
        assert_eq!(diagnostics::take().patch_fallbacks, 4);
    }

    /// The summary the ceiling test reads is the run's, kept honest
    /// here so the import above is not test-only dead weight.
    #[test]
    fn patch_summary_counters_start_at_zero() {
        let summary = Summary::new();
        assert_eq!(summary.files_failed.load(Ordering::Relaxed), 0);
    }

    /// Compress `plain` into the one-frame shape the chunk endpoint
    /// serves (mirrors the sink seam's fixture).
    fn frame(plain: &[u8]) -> Vec<u8> {
        zstd::encode_all(plain, 0).expect("compress the fixture")
    }

    /// A canned origin answering every request with `body` verbatim;
    /// returns its chunk prefix and hit counter (mirrors the sink
    /// seam's fixture).
    fn serve_body(body: Vec<u8>) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the origin");
        let port = listener.local_addr().expect("the origin port").port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        std::thread::spawn(move || {
            loop {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                counter.fetch_add(1, Ordering::SeqCst);
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(&body);
                let _ = stream.write_all(&response);
            }
        });
        (format!("http://127.0.0.1:{port}/build"), hits)
    }

    /// `--repair-mode discard` never patches: it deletes the target
    /// (the patch source's home) first, so even a candidate that
    /// would apply cleanly is ignored and the chunk writer runs.
    #[tokio::test]
    async fn patch_discard_mode_never_patches() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "discard");
        let new_data = b"chunk-written bytes!";
        let framed = frame(new_data);
        let (prefix, hits) = serve_body(framed.clone());
        let file = PlannedFile {
            rel: "f.dat".into(),
            size: new_data.len() as i64,
            md5: md5_hex(new_data),
            url_prefix: Arc::from(prefix.as_str()),
            chunks: vec![SophonChunk {
                id: "c0".into(),
                uncompressed_md5: md5_hex(new_data),
                offset: 0,
                compressed_size: framed.len() as i64,
                uncompressed_size: new_data.len() as i64,
                unknown: 0,
                compressed_md5: String::new(),
            }],
        };
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, new_data.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        ctx.repair_mode = RepairMode::Discard;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        std::fs::write(&final_path, vec![b'x'; new_data.len()]).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("the discard run repairs through the chunk writer");

        assert!(
            matches!(outcome, super::super::Repaired::Repaired(_)),
            "discard repairs the file"
        );
        assert_eq!(
            std::fs::read(&final_path).unwrap(),
            new_data,
            "the bytes came from the chunk writer"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the chunk was downloaded");
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0, "discard never patches");
        assert_eq!(diag.patch_fallbacks, 0, "discard never even attempts");
    }

    /// `--repair-mode auto` never patches either: patching is
    /// temp-only by construction (derivation produces candidates only
    /// for explicit temp runs, and the dispatch gate re-checks it), so
    /// a candidate that would apply cleanly in temp mode is ignored
    /// here and the chunk writer produces the file in place.
    #[tokio::test]
    async fn patch_auto_mode_never_patches() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "auto");
        let new_data = b"chunk-written bytes for the auto case!!!";
        let (file, hits) = chunk_case(new_data);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, new_data.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        ctx.repair_mode = RepairMode::Auto;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        std::fs::write(&final_path, vec![b'x'; new_data.len()]).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("the auto run repairs through the chunk writer");

        match outcome {
            super::super::Repaired::Repaired(stats) => {
                assert_eq!(stats.mode, Mode::Inplace, "auto wrote the file in place");
            }
            _ => panic!("auto repairs the file in place"),
        }
        assert_eq!(
            std::fs::read(&final_path).unwrap(),
            new_data,
            "the bytes came from the chunk writer"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the chunk was downloaded");
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0, "auto never patches");
        assert_eq!(diag.patch_fallbacks, 0, "auto never even attempts");
    }

    /// One chunk-served planned file over a canned origin, for the
    /// through-the-dispatch cases below: `new_data` is the planned
    /// content, served as one framed chunk.
    fn chunk_case(new_data: &[u8]) -> (PlannedFile, Arc<std::sync::atomic::AtomicUsize>) {
        let framed = frame(new_data);
        let (prefix, hits) = serve_body(framed.clone());
        (
            PlannedFile {
                rel: "f.dat".into(),
                size: new_data.len() as i64,
                md5: md5_hex(new_data),
                url_prefix: Arc::from(prefix.as_str()),
                chunks: vec![SophonChunk {
                    id: "c0".into(),
                    uncompressed_md5: md5_hex(new_data),
                    offset: 0,
                    compressed_size: framed.len() as i64,
                    uncompressed_size: new_data.len() as i64,
                    unknown: 0,
                    compressed_md5: String::new(),
                }],
            },
            hits,
        )
    }

    /// An empty candidate map is the pre-patch world: the dispatch
    /// never fires, no patch counter moves, and the chunk writer
    /// produces the planned bytes exactly as before this feature.
    #[tokio::test]
    async fn patch_empty_candidate_map_keeps_chunk_behaviour() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "empty_map");
        let new_data = b"chunk-written bytes for the empty-map case!";
        let (file, hits) = chunk_case(new_data);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, new_data.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        // The pre-wiring state production runs in today.
        ctx.patch_candidates = Arc::new(HashMap::new());
        ctx.patch_slices = Arc::new(HashMap::new());
        ctx.repair_mode = RepairMode::Auto;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        std::fs::write(&final_path, vec![b'x'; new_data.len()]).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("the chunk writer repairs the file");

        assert!(matches!(outcome, super::super::Repaired::Repaired(_)));
        assert_eq!(std::fs::read(&final_path).unwrap(), new_data);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the chunk was downloaded");
        assert!(!dir.join("f.dat.tmp").exists());
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0);
        assert_eq!(
            diag.patch_fallbacks, 0,
            "no candidate, no attempt, no fallback"
        );
    }

    /// A failing patch attempt (here: the slice's declared MD5 does
    /// not match the slice bytes) lands in the chunk writers with the
    /// correct final bytes, one fallback counted, no temp left.
    #[tokio::test]
    async fn patch_failure_lands_in_chunk_writing() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "fallback_chunk");
        let new_data = b"chunk-written bytes for the fallback case!!";
        let (file, hits) = chunk_case(new_data);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut cand = candidate(0, new_data.len() as u64);
        cand.diff_file_md5 = md5_hex(b"a different slice entirely");
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            cand,
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        ctx.repair_mode = RepairMode::Temp;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        std::fs::write(&final_path, vec![b'x'; new_data.len()]).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("the fallback chunk writer repairs the file");

        assert!(matches!(outcome, super::super::Repaired::Repaired(_)));
        assert_eq!(
            std::fs::read(&final_path).unwrap(),
            new_data,
            "the chunk writer's bytes land, not the refused slice's"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the chunk was downloaded");
        assert!(!dir.join("f.dat.tmp").exists(), "no patch temp survives");
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0);
        assert_eq!(
            diag.patch_fallbacks, 1,
            "the refused attempt is counted once"
        );
    }

    /// A file already correct is skipped before the patcher is
    /// consulted: even a candidate whose slice would fail its MD5
    /// gate counts no fallback, because no attempt is made.
    #[tokio::test]
    async fn patch_skips_an_already_correct_target_without_attempting() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "skip_first");
        let new_data = b"already correct bytes, do not touch!!";
        let (file, hits) = chunk_case(new_data);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut cand = candidate(0, new_data.len() as u64);
        cand.diff_file_md5 = md5_hex(b"a different slice entirely");
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            cand,
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        ctx.repair_mode = RepairMode::Temp;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        std::fs::write(&final_path, new_data).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("an already-correct file is a cheap skip");

        assert!(
            matches!(outcome, super::super::Repaired::Skipped),
            "the writers' skip gate, not the patcher, answers"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0, "nothing was downloaded");
        assert_eq!(std::fs::read(&final_path).unwrap(), new_data);
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0);
        assert_eq!(diag.patch_fallbacks, 0, "no attempt was made");
    }

    /// A dry run never patches: the candidate is present and would
    /// apply, but the read-only mode answers DryRun with the target
    /// untouched and no counter moved.
    #[tokio::test]
    async fn patch_dry_run_never_patches() {
        let _ = diagnostics::take();
        let dir = girpr_tempdir::TempDir::new("girpr_test_patch", "dry_run");
        let new_data = b"dry run bytes that must not land!!!!";
        let (file, hits) = chunk_case(new_data);
        let slice_path = dir.join("bundle.bin");
        std::fs::write(&slice_path, new_data).unwrap();
        let mut ctx = patch_ctx(
            &dir,
            file.clone(),
            candidate(0, new_data.len() as u64),
            PatchSliceSource {
                file: slice_path,
                offset: 0,
                length: new_data.len() as u64,
            },
            Arc::new(Summary::new()),
        );
        ctx.repair_mode = RepairMode::Temp;
        ctx.dry_run = true;
        with_disk(&mut ctx);
        let final_path = dir.join("f.dat");
        let before = vec![b'x'; new_data.len()];
        std::fs::write(&final_path, &before).unwrap();

        let outcome = super::super::repair_one_file(&ctx, 0)
            .await
            .expect("a dry run answers without writing");

        assert!(
            matches!(outcome, super::super::Repaired::DryRun),
            "the dry-run gate answers"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(std::fs::read(&final_path).unwrap(), before);
        assert!(!dir.join("f.dat.tmp").exists());
        let diag = diagnostics::take();
        assert_eq!(diag.patch_applied, 0);
        assert_eq!(diag.patch_fallbacks, 0);
    }
}
