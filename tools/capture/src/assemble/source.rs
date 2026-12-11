//! Where decoded chunk bytes come from: the bundle's stored blobs, or an
//! in-memory map for a test that has no bundle.
//!
//! A trait here would be three implementors and a generic on every function
//! below; the union reads the same and keeps [`ChunkSource::decoded`] the one
//! place that decides how a chunk is obtained.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::blobs::ChunkIndex;
use crate::hash;

/// What the stored bytes of one blob said when the rebuild decoded it.
///
/// Every field is re-derived from the file itself: the compressed pair from a
/// digest of the bytes read off disk, the decompressed pair from the decoded
/// buffer. Nothing here is copied from the index, which is why a verifier can
/// still use these numbers as an independent A6 observation of the stored
/// bytes even though the rebuild produced them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobDigests {
    /// `len(raw file bytes)`.
    pub bytes: u64,
    /// Lowercase hex `md5(raw)`.
    pub md5: String,
    /// Lowercase hex `sha256(raw)`.
    pub sha256: String,
    /// `len(decoded)`.
    pub decoded_len: u64,
    /// Lowercase hex `md5(decoded)`.
    pub decoded_md5: String,
}

/// One cell per stored blob, filled on the decode that reads the blob.
///
/// `OnceLock` rather than a `Mutex`: the rebuild is serial, but the verifier's
/// A6 walk is parallel and only *reads* these cells, so no lock is taken on
/// that side. A blob nobody decodes has an empty cell, and a caller that wants
/// its own observation simply re-reads it.
#[derive(Debug, Clone, Default)]
pub struct DigestRecorder {
    cells: Arc<BTreeMap<String, OnceLock<BlobDigests>>>,
}

impl DigestRecorder {
    /// Size the cells from the index; a blob that is never decoded costs one
    /// empty cell, not a read.
    pub fn new(index: &ChunkIndex) -> Self {
        let cells = index
            .blobs
            .iter()
            .filter(|b| b.props.stored_path.is_some())
            .map(|b| (b.props.chunk_id.clone(), OnceLock::new()))
            .collect();
        Self {
            cells: Arc::new(cells),
        }
    }

    fn record(&self, chunk_id: &str, digests: BlobDigests) {
        if let Some(cell) = self.cells.get(chunk_id) {
            // A repeated decode would find the first observation already here;
            // A6 must see one read of the stored bytes, not the last of many.
            let _ = cell.set(digests);
        }
    }

    /// The observation for one blob, if the rebuild decoded it.
    pub fn get(&self, chunk_id: &str) -> Option<&BlobDigests> {
        self.cells.get(chunk_id).and_then(OnceLock::get)
    }
}

/// Hash every byte pulled from the reader on the way past.
///
/// The zstd decoder may stop at the end of a frame without pulling trailing
/// bytes, so the caller drains the reader after the decode: the compressed
/// digests describe the whole stored file, not just the part the frame needed.
struct HashingReader<R> {
    inner: R,
    digests: hash::DualDigest,
}

impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            digests: hash::DualDigest::new(),
        }
    }

    fn finish(self) -> (hash::Digests, R) {
        (self.digests.finish(), self.inner)
    }
}

impl<R: std::io::Read> std::io::Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n != 0 {
            // An in-memory digest sink cannot fail.
            let _ = self.digests.write_all(&buf[..n]);
        }
        Ok(n)
    }
}

/// Why one chunk's decoded bytes could not be supplied.
///
/// Which way it failed, and the values that decide it, are fields; the
/// `Display` wording is the established one each failure has always carried,
/// so a caller that renders the error keeps byte-identical output.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChunkDecodeError {
    /// An in-memory source was asked for a chunk it does not hold.
    #[error("chunk {chunk_id} is not in the source")]
    NotInSource {
        /// The chunk that was asked for.
        chunk_id: String,
    },
    /// The index has no blob recorded for this chunk.
    #[error("chunk {chunk_id} is not in the index")]
    NotInIndex {
        /// The chunk that was asked for.
        chunk_id: String,
    },
    /// The index records no stored blob for this chunk.
    #[error("chunk {chunk_id} has no stored blob")]
    NoStoredBlob {
        /// The chunk that was asked for.
        chunk_id: String,
    },
    /// The index's `stored_path` is not a path inside the bundle.
    #[error("chunk {chunk_id}: the index's stored_path {problem}")]
    InvalidStoredPath {
        /// The chunk whose stored path was refused.
        chunk_id: String,
        /// Why the stored path was refused.
        problem: String,
    },
    /// The stored blob is recorded as unusable, so it cannot be assembled from.
    #[error("chunk {chunk_id} cannot be assembled from: {why}")]
    Unusable {
        /// The chunk that was asked for.
        chunk_id: String,
        /// Why the stored blob is unusable.
        why: String,
    },
    /// The stored blob file could not be opened.
    #[error("open {path}: {detail}")]
    Open {
        /// The blob file that could not be opened, as displayed to the reader.
        path: String,
        /// The operating system's refusal, as text.
        detail: String,
    },
    /// Draining the rest of the stored blob after its frame failed to read.
    #[error("chunk {chunk_id}: {rel}: read failed: {detail}")]
    ReadFailed {
        /// The chunk being decoded.
        chunk_id: String,
        /// The stored path the bytes were being read from.
        rel: String,
        /// The operating system's refusal, as text.
        detail: String,
    },
    /// The stored bytes are not a decodable frame, or decode past the bound.
    ///
    /// The wording comes from the decode mechanics crate, which owns how a
    /// frame refusal is spelled; this variant carries that typed refusal
    /// verbatim, so a caller matching on it keeps the condition and its
    /// values rather than only its rendering.
    #[error("{error}")]
    Decode {
        /// The decode refusal, as typed by the crate that decoded the frame.
        error: hash::ZstdDecodeError,
    },
    /// The decoded bytes do not hash to what the index declares.
    #[error("chunk {chunk_id}: {rel} decodes to md5 {got}, the index says {expected}")]
    Md5Mismatch {
        /// The chunk that was asked for.
        chunk_id: String,
        /// The stored path the bytes were read from.
        rel: String,
        /// The MD5 of the bytes that were decoded.
        got: String,
        /// The MD5 the index declares for the decoded bytes.
        expected: String,
    },
    /// A memoised decode filled no cell to hand back, which cannot happen
    /// unless the cell was already full of different bytes.
    #[error("chunk {chunk_id}: the memo cell was not filled")]
    MemoCellNotFilled {
        /// The chunk that was asked for.
        chunk_id: String,
    },
}

/// Where decoded chunk bytes come from.
///
/// Two modes and no more: the bundle's stored blobs, or an in-memory map for a
/// test that has no bundle. A trait here would be three implementors and a
/// generic on every function below; the union reads the same and keeps
/// [`ChunkSource::decoded`] the one place that decides how a chunk is obtained.
#[derive(Debug, Clone)]
pub struct ChunkSource<'i> {
    inner: Inner<'i>,
}

#[derive(Debug, Clone)]
enum Inner<'i> {
    /// Read `chunks/blobs/<id>.zst` and decompress it.
    Disk {
        root: PathBuf,
        /// Borrowed, not copied. A `BTreeMap` of every chunk's id, stored path
        /// and md5 built at construction would be a second copy of the index's
        /// whole id space for the life of the source.
        index: &'i ChunkIndex,
        /// The run's `--max-decompressed-bytes`, recorded in `MANIFEST.json`.
        /// Every blob decode is bounded by it, whatever the index declares.
        ceiling: u64,
        /// One cell per stored blob, filled on first decode, when
        /// [`ChunkSource::memoizing`] asked for it.
        cache: Option<BTreeMap<String, OnceLock<Vec<u8>>>>,
        /// Optional record of the digests of the stored bytes, made during the
        /// same decode. The verifier uses it for A6 so the blob is read and
        /// decompressed once, not once for the rebuild and once again for the
        /// check.
        digests: Option<DigestRecorder>,
    },
    /// Already-decoded bytes, keyed by chunk id.
    Memory(BTreeMap<String, Vec<u8>>),
}

impl<'i> ChunkSource<'i> {
    /// A source that reads the bundle's stored blobs.
    ///
    /// Nothing is copied out of `index` and nothing is cached: the two expensive
    /// choices this type makes are the caller's, and both are documented on
    /// [`ChunkSource::decoded`].
    pub fn from_index(
        root: &std::path::Path,
        index: &'i ChunkIndex,
        ceiling: u64,
    ) -> ChunkSource<'i> {
        ChunkSource {
            inner: Inner::Disk {
                root: root.to_path_buf(),
                index,
                ceiling,
                cache: None,
                digests: None,
            },
        }
    }

    /// Record each blob's compressed and decompressed digests as it is decoded.
    ///
    /// Only the bytes already being read are hashed, so this adds no second
    /// read and no second decode. The values are observations of the stored
    /// file, not of the index or of the rebuilt file, which is what lets a
    /// verifier consume them for A6 without weakening that check.
    pub fn recording(mut self, recorder: DigestRecorder) -> Self {
        if let Inner::Disk { digests, .. } = &mut self.inner {
            *digests = Some(recorder);
        }
        self
    }

    /// Keep every chunk this source decodes, so one referenced N times is read
    /// and decompressed once.
    ///
    /// **Verify asks for this; capture does not**, and the reason is the same
    /// fact seen from two ends.
    ///
    /// A capture assembles each file once per side and the repeats are close
    /// together in time, so the page cache serves them; remembering the bytes
    /// instead would hold the whole fixture resident, which is the one thing
    /// capture is careful not to do.
    ///
    /// A `verify` is the opposite. It rebuilds every capture the index knows
    /// about, and a blob that two captures share — which is most of them, since
    /// sharing is the point of a blob store — is read and decompressed once per
    /// reference. Measured on the reference bundle (`gircap verify`, 38 blobs,
    /// 66 references):
    ///
    /// | | today | memoised |
    /// |---|---|---|
    /// | blob bytes read | 78,747,429 B across 104 opens | 27,612,723 B across 38 |
    /// | bytes decompressed | 70,010,206 B | 39,559,611 B |
    /// | peak resident | — | +39,559,611 B of decoded blobs |
    ///
    /// That last row is the price, and it is the reason this is opt-in: it is a
    /// real increase in peak memory in exchange for less than half the I/O.
    /// `verify` already holds every rebuilt file at once by design, so the
    /// addition is in the same order as what it already spends.
    ///
    /// The cells are sized from the index rather than grown on demand, so a
    /// chunk nobody asks for costs a `OnceLock`, not a decode.
    pub fn memoizing(mut self) -> Self {
        if let Inner::Disk { index, cache, .. } = &self.inner
            && cache.is_none()
        {
            let cells = index
                .blobs
                .iter()
                .filter(|b| b.props.stored_path.is_some())
                .map(|b| (b.props.chunk_id.clone(), OnceLock::new()))
                .collect();
            let Inner::Disk {
                root,
                index,
                ceiling,
                digests,
                ..
            } = std::mem::replace(&mut self.inner, Inner::Memory(BTreeMap::new()))
            else {
                unreachable!("just matched on Disk")
            };
            self.inner = Inner::Disk {
                root,
                index,
                ceiling,
                cache: Some(cells),
                digests,
            };
        }
        self
    }

    /// A source backed by already-decoded bytes.
    pub fn from_memory(map: BTreeMap<String, Vec<u8>>) -> ChunkSource<'i> {
        ChunkSource {
            inner: Inner::Memory(map),
        }
    }

    /// The decoded bytes of one chunk.
    ///
    /// Borrowed in memory mode and decompressed on demand from disk otherwise.
    /// Caching is [`ChunkSource::memoizing`]'s business; this says "nothing is
    /// cached across calls", because for capture that is the right default — the
    /// three assemblies of a 22 MB file would otherwise hold three copies of
    /// it.
    ///
    /// The md5 the index claims is checked here and not merely recorded, every
    /// time: a store that read a corrupted blob without noticing would make
    /// `verify` impossible, and the whole point of this milestone is that
    /// `verify` can trust what it reads. A memoised source checks it on the
    /// decode that fills the cell, which is still every blob it ever returns.
    pub fn decoded(&self, chunk_id: &str) -> Result<Cow<'_, [u8]>, ChunkDecodeError> {
        match &self.inner {
            Inner::Memory(m) => m
                .get(chunk_id)
                .map(|v| Cow::Borrowed(v.as_slice()))
                .ok_or_else(|| ChunkDecodeError::NotInSource {
                    chunk_id: chunk_id.to_string(),
                }),
            Inner::Disk {
                root,
                index,
                ceiling,
                cache,
                digests,
            } => {
                let cell = cache.as_ref().and_then(|c| c.get(chunk_id));
                if let Some(held) = cell.and_then(OnceLock::get) {
                    return Ok(Cow::Borrowed(held.as_slice()));
                }
                let b = index
                    .get(chunk_id)
                    .ok_or_else(|| ChunkDecodeError::NotInIndex {
                        chunk_id: chunk_id.to_string(),
                    })?;
                let rel = b.props.stored_path.as_deref().ok_or_else(|| {
                    ChunkDecodeError::NoStoredBlob {
                        chunk_id: chunk_id.to_string(),
                    }
                })?;
                // **The read-side twin of the manifest check.** `stored_path` is
                // a document field inside a bundle someone may have edited, and
                // this is the join that turns it into a file handle. The shape
                // rule stops a bundle from making `verify` or `materialize`
                // read outside its own root, whatever the capture that wrote the
                // index did.
                if let Some(problem) = crate::paths::relative_path_problem(rel) {
                    return Err(ChunkDecodeError::InvalidStoredPath {
                        chunk_id: chunk_id.to_string(),
                        problem,
                    });
                }
                // **A path is not proof of usable bytes.** A partial fetch and a
                // blob whose measurement failed both keep `stored_path`, and
                // assembling from either would mix unverified bytes into a file
                // the bundle claims to reproduce.
                if let Some(why) = b.props.why_unusable() {
                    return Err(ChunkDecodeError::Unusable {
                        chunk_id: chunk_id.to_string(),
                        why,
                    });
                }
                let path = root.join(rel);
                // **Decoded from the file, not from a `Vec` of it.** Reading the
                // whole blob first would keep the compressed bytes alive for the
                // whole decode beside the decompressed ones; decoding straight
                // through a buffered reader drops the compressed copy entirely, so
                // peak is the output plus one read window.
                //
                // The capacity hint comes from the index, which carries the
                // declared decompressed length; it is a hint, not an allocation
                // size. `zstd_decompress_from` also derives its hard output
                // limit from that field (capped absolutely), so a bomb blob or a
                // tiny false declaration is refused rather than materialised.
                let file = std::fs::File::open(&path).map_err(|io| ChunkDecodeError::Open {
                    path: path.display().to_string(),
                    detail: io.to_string(),
                })?;
                // Hash the compressed bytes only when somebody asked for the
                // digests. Capture and `materialize` keep the old decode with
                // no digest pass over their compressed bodies.
                //
                // The decoder can stop at the end of a frame without pulling
                // trailing bytes, so drain the reader afterwards: A6's
                // compressed digests describe every stored byte, not only the
                // frame the rebuild needed.
                let (out, compressed) = if digests.is_some() {
                    let mut hashed = HashingReader::new(file);
                    let out = {
                        let reader = std::io::BufReader::with_capacity(64 * 1024, &mut hashed);
                        hash::zstd_decompress_from(
                            reader,
                            &format!("chunk {chunk_id}"),
                            Some(b.props.uncompressed_size),
                            *ceiling,
                        )
                        .map_err(|error| ChunkDecodeError::Decode { error })?
                    };
                    std::io::copy(&mut hashed, &mut std::io::sink()).map_err(|io| {
                        ChunkDecodeError::ReadFailed {
                            chunk_id: chunk_id.to_string(),
                            rel: rel.to_string(),
                            detail: io.to_string(),
                        }
                    })?;
                    (out, Some(hashed.finish().0))
                } else {
                    (
                        hash::zstd_decompress_from(
                            std::io::BufReader::with_capacity(64 * 1024, file),
                            &format!("chunk {chunk_id}"),
                            Some(b.props.uncompressed_size),
                            *ceiling,
                        )
                        .map_err(|error| ChunkDecodeError::Decode { error })?,
                        None,
                    )
                };
                let got = if !b.props.md5_decompressed.is_empty() || compressed.is_some() {
                    Some(hash::md5_hex(&out))
                } else {
                    None
                };
                if let Some(got) = got.as_deref()
                    && !b.props.md5_decompressed.is_empty()
                    && got != b.props.md5_decompressed
                {
                    return Err(ChunkDecodeError::Md5Mismatch {
                        chunk_id: chunk_id.to_string(),
                        rel: rel.to_string(),
                        got: got.to_string(),
                        expected: b.props.md5_decompressed.clone(),
                    });
                }
                if let (Some(recorder), Some(compressed), Some(got)) =
                    (digests, compressed.as_ref(), got.as_deref())
                {
                    recorder.record(
                        chunk_id,
                        BlobDigests {
                            bytes: compressed.bytes,
                            md5: compressed.md5.clone(),
                            sha256: compressed.sha256.clone(),
                            decoded_len: out.len() as u64,
                            decoded_md5: got.to_string(),
                        },
                    );
                }
                match cell {
                    // `set` either stores the value or finds the cell already
                    // full, and both leave it populated, so handing back a
                    // borrow is sound either way - and saves copying the decode
                    // a second time into the caller's buffer.
                    Some(cell) => {
                        let _ = cell.set(out);
                        cell.get()
                            .map(|held| Cow::Borrowed(held.as_slice()))
                            .ok_or_else(|| ChunkDecodeError::MemoCellNotFilled {
                                chunk_id: chunk_id.to_string(),
                            })
                    }
                    None => Ok(Cow::Owned(out)),
                }
            }
        }
    }

    /// How many chunks this source can serve.
    pub fn len(&self) -> usize {
        match &self.inner {
            Inner::Memory(m) => m.len(),
            Inner::Disk { index, .. } => index
                .blobs
                .iter()
                .filter(|b| b.props.stored_path.is_some())
                .count(),
        }
    }

    /// Whether it can serve anything at all.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
