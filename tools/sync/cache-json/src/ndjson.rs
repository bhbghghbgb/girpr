//! The text form: one JSON object per line, in two shapes.
//!
//! A stream is a [`Line::Meta`] first — the schema version and the case mode
//! the cache was written under — followed by one [`Line::Entry`] per cached
//! path. Nothing spans lines, so a consumer can parse a line at a time and an
//! import can write a row at a time without holding the whole cache in memory.
//!
//! ```text
//! {"type":"meta","version":<CACHE_VERSION>,"case_sensitive":true}
//! {"type":"entry","path":"a.txt","kind":"file","size":42,"mtime_ns":123,"hashes":[["md5","d41d8cd98f00b204e9800998ecf8427e"]]}
//! ```
//!
//! Digests are spelled as lowercase hex, under the algorithm name the row
//! actually carries. The pairs are a **list**, not a map: the cache's wire
//! format keeps unknown names verbatim, and a known name with a wrong-length
//! digest lives in the same set under that name, so a map could not always
//! spell a row this build can read. Ordering is the wire format's — known
//! algorithms first, then foreign names — so export is deterministic.
//!
//! The path grammar is the cache's own: a `/`-separated relative path, with
//! no empty path, no absolute or drive-prefixed spelling, no backslash (a
//! separator on some platforms and a filename character on others, so never
//! a portable key), and no `.` or `..` component. A row's digest list names
//! each algorithm at most once: a repeat would silently shadow the earlier
//! digest on the way into the cache. Import refuses both shapes rather than
//! writing a row no walk could have produced.
//!
//! Only the current schema is supported. A foreign `version` is refused at
//! import rather than reinterpreted; see [`MetaLine`].

use anyhow::{Context, Result, bail};
use girpr_digest::{decode_hex, encode_hex};
use girsync_cache::{
    CACHE_VERSION, FileRec, Meta,
    hash::{DigestSet, HashAlg},
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;

/// One line of a cache stream.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line {
    /// The stream's first line: the cache's `meta` row.
    Meta(MetaLine),
    /// One cached path and its record.
    Entry(EntryLine),
}

/// The `meta` row in text form.
///
/// `version` must be exactly [`CACHE_VERSION`]. This tool is current-schema
/// only: there is no conversion of older rows, so a stream that claims another
/// version is refused instead of being written under the wrong codec.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetaLine {
    pub version: u32,
    pub case_sensitive: bool,
}

impl MetaLine {
    /// Build the text row from a cache's decoded `meta`.
    pub fn from_meta(meta: &Meta) -> Self {
        Self {
            version: meta.version,
            case_sensitive: meta.case_sensitive,
        }
    }

    /// Check the version and return the case mode for the new cache.
    pub fn case_sensitive(&self) -> Result<bool> {
        if self.version != CACHE_VERSION {
            bail!(
                "unsupported cache version {} in NDJSON (want {CACHE_VERSION}; only the current schema is supported)",
                self.version
            );
        }
        Ok(self.case_sensitive)
    }
}

/// One cached path in text form.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryLine {
    /// The `/`-separated relative path that keys the row.
    pub path: String,
    /// `"file"` or `"dir"`, the cache's closed kind registry.
    pub kind: String,
    pub size: u64,
    /// Nanoseconds since the epoch.
    pub mtime_ns: i64,
    /// `(algorithm name, lowercase hex digest)` pairs.
    pub hashes: Vec<(String, String)>,
}

impl EntryLine {
    /// Spell a decoded row as text.
    ///
    /// The order is the wire format's: known digests in canonical order, then
    /// names this build does not know (including a known name whose digest has
    /// an unexpected length). That keeps export byte-for-byte reproducible for
    /// the same cache content.
    pub fn from_rec(path: &str, rec: &FileRec) -> Self {
        let mut hashes = Vec::with_capacity(rec.hashes.len());
        for (algo, digest) in rec.hashes.iter() {
            hashes.push((algo.as_str().to_string(), encode_hex(digest)));
        }
        for (name, digest) in rec.hashes.foreign_iter() {
            hashes.push((name.to_string(), encode_hex(digest)));
        }
        Self {
            path: path.to_string(),
            kind: rec.kind.clone(),
            size: rec.size,
            mtime_ns: rec.mtime_ns,
            hashes,
        }
    }

    /// Decode back into the row the cache stores.
    ///
    /// Hex is decoded with the shared `decode_hex` wrapper; algorithm names go through
    /// [`DigestSet::insert_named`], which is the cache's own routing rule, so
    /// an unknown name is carried verbatim and a known name with an unexpected
    /// length lands where the wire decoder would put it. `kind` is a closed
    /// registry here just as it is in the wire format.
    ///
    /// The path and the digest list are checked before either is used: a path
    /// no walk could have produced (see [`validate_path`]) and a digest list
    /// naming one algorithm twice — under two spellings of a known name, or
    /// the same foreign spelling — are refused, because both would otherwise
    /// be written into the cache silently: the path as a row nothing can
    /// reach by walking, the second digest over the first.
    pub fn to_rec(&self) -> Result<FileRec> {
        validate_path(&self.path)?;
        if self.kind != "file" && self.kind != "dir" {
            bail!("invalid record kind {:?}", self.kind);
        }
        let mut hashes = DigestSet::default();
        let mut seen_names = HashSet::new();
        for (name, hex) in &self.hashes {
            // A known algorithm answers to any ASCII-case spelling of its
            // name, so `md5` and `MD5` are the same name here; a foreign
            // name matches only its own spelling, which is the cache's rule.
            let key = match name.parse::<HashAlg>() {
                Ok(algo) => algo.as_str().to_string(),
                Err(_) => name.clone(),
            };
            if !seen_names.insert(key) {
                bail!("duplicate digest for algorithm {name:?}");
            }
            let digest = decode_hex(hex)
                .with_context(|| format!("decode hex digest for algorithm {name:?}"))?;
            hashes.insert_named(name, &digest);
        }
        Ok(FileRec {
            kind: self.kind.clone(),
            size: self.size,
            mtime_ns: self.mtime_ns,
            hashes,
        })
    }
}

/// Check that `path` is a cache key a walk could have produced: a
/// `/`-separated relative path.
///
/// The cache keys its rows by exactly that shape, so anything else is not a
/// row with an unusual name but a row nothing can reach: an empty path keys
/// no entry, an absolute or drive-prefixed path points outside the folder
/// the cache describes, a backslash is a separator on one platform and a
/// filename character on another (so the same key would name two places, or
/// none), and a `.` or `..` component — or an empty one, from a doubled or
/// trailing separator — is a spelling no walk emits. Dotted *names* are
/// fine: only a whole component that is `.` or `..` is refused.
fn validate_path(path: &str) -> Result<()> {
    if path.is_empty() {
        bail!("empty cache path");
    }
    if path.contains('\\') {
        bail!("cache path {path:?} contains a backslash; cache paths are `/`-separated");
    }
    // A drive prefix (`C:...`, absolute or drive-relative) is absolute
    // wherever a cache path is read.
    let drive_prefixed =
        path.len() >= 2 && path.as_bytes()[0].is_ascii_alphabetic() && path.as_bytes()[1] == b':';
    if path.starts_with('/') || drive_prefixed {
        bail!("absolute cache path {path:?}; cache paths are relative");
    }
    for component in path.split('/') {
        match component {
            "" => bail!("cache path {path:?} contains an empty component"),
            "." => bail!("cache path {path:?} contains a `.` component"),
            ".." => bail!("cache path {path:?} contains a parent component `..`"),
            _ => {}
        }
    }
    Ok(())
}

/// Write one line, including its newline.
///
/// The caller owns the buffered writer; this only keeps the object-then-newline
/// shape in one place so export cannot accidentally emit pretty JSON or omit
/// the separator.
pub fn write_line<W: Write>(out: &mut W, line: &Line) -> Result<()> {
    serde_json::to_writer(&mut *out, line).context("render NDJSON line")?;
    out.write_all(b"\n").context("write NDJSON newline")
}
