//! The audio scan file (`audio_pkg_scan_dir`) — the game's own list of which
//! audio languages it should load.
//!
//! The file holds display names (`Chinese`, `English(US)`, `Japanese`,
//! `Korean`); `girpr` speaks the Sophon `matching_field` codes
//! (`zh-cn` / `en-us` / `ja-jp` / `ko-kr`) and converts at this boundary only.
//!
//! Who decides what ends up in the file (and whether it is written at all) is
//! [`resolve_effective_audio`], which needs the server-side `GameConfig`; this
//! crate owns only the file format and the read/write policy, not that decision.
//!
//! This is an acyclic leaf: its only dependencies are other shared leaves
//! ([`girpr_audio_language`] for the code/display-name table and
//! [`girpr_util_path`] for path containment and atomic publish) plus
//! `anyhow`/`tracing`. Nothing
//! here names a product data model, and the repair facade depends on the crate
//! directly under a module alias. Narrow consumers — this crate's own tests and
//! its integration tests — link it without the facade, so an edit to the
//! repair, report or CLI modules leaves them cached.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result};
// The code/display-name table, its reverse lookup and the canonical join are
// shared with the capture tool. The trailing newline is passed explicitly:
// capture ends every line with `\n`, this scan file writes no final newline.
// The file's read/write policy stays here.
use girpr_audio_language::{AudioCode, code_from_display_name_with_aliases, render_scan_file};
use girpr_line_reader::{BomPolicy, non_blank_lines};

/// Hard ceiling on the scan file, enforced as the pieces arrive.
///
/// The writer produces at most the four display names — tens of bytes — so
/// one mebibyte sits orders of magnitude above any file this tool or the
/// game writes, while keeping what a replaced or planted scan file can
/// force the reader to hold bounded. A file past the line is the unreadable
/// error this reader already returns, never a truncated selection.
const MAX_SCAN_FILE_BYTES: usize = 1 << 20;

/// Decide the effective audio set for this run.
///
/// Explicit `--audio` (including `none` = game-only) wins and overwrites the
/// scan file; an omitted flag keeps the detected scan-file set. An **absent**
/// scan file (or an unconfigured scan dir) defaults to `en-us` so automation
/// gets a launchable game; an **unreadable** one is an error, never a silent
/// default. An empty but readable file is a real selection (game-only).
///
/// `explicit` is `Some(langs)` when `--audio` was passed; the caller is then
/// responsible for writing the selection back (subject to read-only gating).
pub fn resolve_effective_audio(
    game_dir: &Path,
    scan_dir: &str,
    explicit: Option<&HashSet<AudioCode>>,
) -> Result<HashSet<AudioCode>> {
    match explicit {
        Some(langs) => {
            if langs.is_empty() {
                tracing::info!("explicit game-only audio selection (--audio none)");
            } else {
                tracing::info!("explicit audio langs: {langs:?}");
            }
            Ok(langs.clone())
        }
        None => match read_scan_file(game_dir, scan_dir)? {
            Some(langs) => {
                tracing::info!("keeping current audio langs: {langs:?}");
                Ok(langs)
            }
            None => {
                // No file is the documented "not configured" case. An empty
                // file is *not* this case: it is the game-only selection
                // `--audio none` writes, and substituting `en-us` would undo
                // the user's choice and re-plan that language's manifests.
                let langs = HashSet::from([AudioCode::EN_US]);
                tracing::info!("no audio scan file; defaulting to {langs:?}");
                Ok(langs)
            }
        },
    }
}

/// Read the game's audio scan file into canonical codes.
///
/// The three outcomes the caller must be able to tell apart:
/// - `Ok(None)` — no scan dir configured, or the file is not there. The
///   caller applies the documented `en-us` default.
/// - `Ok(Some(set))` — the file was read. An empty set is a real selection
///   (game-only), not "unreadable".
/// - `Err` — the file exists but could not be read, or it contains text but
///   none of it names a language. Treating either as absence would silently
///   replace the user's selection with `en-us`; treating the second as
///   game-only would drop the selected language from the purge keep set.
pub fn read_scan_file(game_dir: &Path, scan_dir: &str) -> Result<Option<HashSet<AudioCode>>> {
    read_scan_file_capped(game_dir, scan_dir, MAX_SCAN_FILE_BYTES)
}

/// [`read_scan_file`] with its byte cap named, for tests that pin the
/// refusal at a cap a fixture can reach.
fn read_scan_file_capped(
    game_dir: &Path,
    scan_dir: &str,
    cap: usize,
) -> Result<Option<HashSet<AudioCode>>> {
    if scan_dir.is_empty() {
        return Ok(None);
    }
    let p = girpr_util_path::contained_join(game_dir, scan_dir).context("audio scan file path")?;
    let text = match girpr_util_path::read_capped_to_string(&p, cap) {
        Ok(text) => text,
        Err(girpr_util_path::BoundedReadError::Io(e))
            if e.kind() == std::io::ErrorKind::NotFound =>
        {
            return Ok(None);
        }
        Err(e) => {
            return Err(e).with_context(|| format!("read audio scan file {}", p.display()));
        }
    };
    let (set, unrecognized) = parse_scan_text(&text);
    // The raw text, not the BOM-stripped view: U+FEFF is not whitespace, so a
    // file that contains only a BOM is not a blank file and must not become
    // the game-only selection. Genuinely blank lines and an empty file stay
    // game-only, which is what `--audio none` writes.
    let has_non_blank_text = !text.trim().is_empty();
    if set.is_empty() && has_non_blank_text {
        // Non-empty text with no recognized language is a malformed selection,
        // not `--audio none`. The empty set would make `select_manifests` drop
        // every audio manifest and hide the selected language from the purge
        // keep set, so `--purge-after` would delete its packages.
        let detail = match unrecognized.first() {
            Some(line) => format!("first unrecognized line: {line:?}"),
            None => "the file contains only a byte-order mark".to_string(),
        };
        return Err(anyhow::anyhow!(
            "audio scan file {} contains no recognized language ({detail}); \
             expected one of Chinese, English(US), Japanese, Korean, or an empty file for game-only",
            p.display(),
        ));
    }
    for line in unrecognized {
        tracing::warn!(
            path = %p.display(),
            line = %line,
            "unrecognized line in the audio scan file; ignored"
        );
    }
    Ok(Some(set))
}

/// Parse the scan file's text into canonical codes plus the non-blank lines
/// that named none of the four display names (in file order).
///
/// Blank lines carry no selection and are not reported: an empty file is the
/// game-only choice `--audio none` writes. A single leading UTF-8 BOM is
/// stripped first, because `char::is_whitespace` does not treat U+FEFF as
/// whitespace and it would hide the first display name.
fn parse_scan_text(text: &str) -> (HashSet<AudioCode>, Vec<&str>) {
    // This reader's two alias spellings belong here, not in the leaf: the leaf
    // owns no alias map and accepts only exact canonical names on its own.
    const ALIASES: &[(&str, &str)] = &[("English(US)", "en-us"), ("English", "en-us")];
    let mut set = HashSet::new();
    let mut unrecognized: Vec<&str> = Vec::new();
    for (_, line) in non_blank_lines(text, BomPolicy::Strip) {
        let line = line.trim();
        // The lookup returns a canonical spelling by construction (the
        // table's, or this reader's `en-us` aliases above); constructing the
        // code through the table is what lets the set carry that fact, and
        // a spelling that is not canonical is unrecognized like any other.
        match code_from_display_name_with_aliases(line, ALIASES.iter().copied())
            .and_then(AudioCode::from_canonical_str)
        {
            Some(code) => {
                set.insert(code);
            }
            None => unrecognized.push(line),
        }
    }
    (set, unrecognized)
}

/// Write the selection back as display names. An empty set writes an empty file,
/// which is how the game is told to launch game-only.
///
/// The write is atomic (temp in the same directory, then rename): a crash or a
/// full disk mid-write must not leave a truncated file, because a truncated
/// file reads as an empty selection and would silently turn a configured
/// language set into game-only.
pub fn write_scan_file(game_dir: &Path, scan_dir: &str, langs: &HashSet<AudioCode>) -> Result<()> {
    let rendered = render_scan_file(langs.iter().map(AudioCode::as_str), false);
    let p = girpr_util_path::contained_join(game_dir, scan_dir)?;
    // A partial file reads as an empty selection, so publish only the whole
    // list; the scan file is advisory, so it does not need a durable sync.
    girpr_util_path::atomic::write_atomic(&p, rendered.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use girpr_tempdir::TempDir;

    fn dir(name: &str) -> TempDir {
        TempDir::new("girpr_test_audio", name)
    }

    #[test]
    fn scan_file_roundtrips_all_langs_in_display_order() {
        let d = dir("roundtrip");
        let all: HashSet<AudioCode> = AudioCode::ALL.into_iter().collect();
        write_scan_file(&d, "Audio/scan.txt", &all).unwrap();
        let text = std::fs::read_to_string(d.join("Audio/scan.txt")).unwrap();
        assert_eq!(text, "Chinese\nEnglish(US)\nJapanese\nKorean");
        assert_eq!(
            read_scan_file(&d, "Audio/scan.txt").unwrap(),
            Some(all),
            "a successful read is distinct from absence"
        );
    }

    #[test]
    fn game_only_writes_an_empty_scan_file_and_reads_back_empty() {
        let d = dir("gameonly");
        write_scan_file(&d, "scan.txt", &HashSet::new()).unwrap();
        let text = std::fs::read_to_string(d.join("scan.txt")).unwrap();
        assert!(text.is_empty(), "{text}");
        assert_eq!(
            read_scan_file(&d, "scan.txt").unwrap(),
            Some(HashSet::new()),
            "empty is the game-only selection, not absence"
        );
    }

    #[test]
    fn english_aliases_and_unconfigured_dir_are_tolerated() {
        let d = dir("aliases");
        std::fs::write(d.join("scan.txt"), "English\nChinese\n\nnonsense\n").unwrap();
        let set = read_scan_file(&d, "scan.txt").unwrap().unwrap();
        assert_eq!(set.len(), 2);
        assert!(set.contains(&AudioCode::EN_US) && set.contains(&AudioCode::ZH_CN));
        assert_eq!(
            read_scan_file(&d, "").unwrap(),
            None,
            "no scan dir configured is absence"
        );
        assert_eq!(
            read_scan_file(&d, "missing.txt").unwrap(),
            None,
            "a missing file is absence"
        );
    }

    /// At exactly the cap the scan file reads normally; one byte past it is
    /// the unreadable error this reader already returns — naming the
    /// ceiling — never a truncated selection. Absence is still absence.
    #[test]
    fn a_scan_file_past_the_cap_is_unreadable_not_truncated() {
        let d = dir("scan_cap");
        std::fs::write(d.join("scan.txt"), "English(US)").unwrap();
        let set = read_scan_file_capped(&d, "scan.txt", "English(US)".len())
            .unwrap()
            .unwrap();
        assert_eq!(set, HashSet::from([AudioCode::EN_US]));

        std::fs::write(d.join("scan.txt"), "English(US)\nChinese").unwrap();
        let err = read_scan_file_capped(&d, "scan.txt", "English(US)".len())
            .expect_err("one byte past the cap is refused");
        let text = format!("{err:#}");
        assert!(
            text.contains("read audio scan file") && text.contains("exceeds 11 bytes"),
            "{text}"
        );
        assert_eq!(
            read_scan_file_capped(&d, "missing.txt", 11).unwrap(),
            None,
            "absence is not over-cap"
        );
    }

    /// R-2: `--audio none` writes a deliberately empty file. The next unflagged
    /// run must keep game-only, not substitute `en-us` and re-plan that
    /// language's manifests.
    #[test]
    fn an_empty_file_written_by_audio_none_stays_game_only() {
        let d = dir("none_then_unflagged");
        write_scan_file(&d, "scan.txt", &HashSet::new()).unwrap();
        let resolved = resolve_effective_audio(&d, "scan.txt", None).unwrap();
        assert!(
            resolved.is_empty(),
            "the user's game-only choice must survive an unflagged run: {resolved:?}"
        );
        // Absence still takes the documented automation default.
        let absent = resolve_effective_audio(&d, "missing.txt", None).unwrap();
        assert_eq!(absent, HashSet::from([AudioCode::EN_US]));
    }

    /// R-2: an unreadable scan file is an error, not a silent `en-us`. A
    /// directory at the scan path is the portable way to make the read fail
    /// with something other than `NotFound`.
    #[test]
    fn an_unreadable_scan_file_is_an_error_not_the_default() {
        let d = dir("unreadable");
        std::fs::create_dir_all(d.join("scan.txt")).unwrap();
        let err = read_scan_file(&d, "scan.txt").expect_err("a directory cannot be read as a file");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("scan.txt"),
            "the read error must name the file: {chain}"
        );
        let err = resolve_effective_audio(&d, "scan.txt", None)
            .expect_err("an unreadable file must not default to en-us");
        assert!(format!("{err:#}").contains("scan.txt"), "{err:#}");
    }

    /// R-8: a non-blank file that names no known language is not the game-only
    /// selection. Reading it as an empty set drops the real language from the
    /// purge keep set; name the file and the offending line instead.
    #[test]
    fn an_all_unrecognized_file_is_an_error_that_names_the_line() {
        let d = dir("all_unknown");
        std::fs::write(d.join("scan.txt"), "English (US)\n").unwrap();
        let err = read_scan_file(&d, "scan.txt").expect_err("no line was recognized");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("scan.txt"),
            "the error must name the file: {chain}"
        );
        assert!(
            chain.contains("English (US)"),
            "the error must quote the first unrecognized line: {chain}"
        );
        assert!(
            resolve_effective_audio(&d, "scan.txt", None).is_err(),
            "a malformed file must never resolve to game-only"
        );
    }

    /// A BOM is not whitespace: a file whose only content is a BOM is
    /// non-empty and names no language, so it must be refused too — only a
    /// genuinely blank file is the game-only selection.
    #[test]
    fn a_bom_only_file_is_refused_not_read_as_game_only() {
        let d = dir("bom_only");
        std::fs::write(d.join("scan.txt"), "\u{feff}").unwrap();
        let err = read_scan_file(&d, "scan.txt").expect_err("a BOM is not a selection");
        let chain = format!("{err:#}");
        assert!(
            chain.contains("scan.txt") && chain.contains("byte-order mark"),
            "the error names the file and the only content: {chain}"
        );
        // Blank lines are still the game-only selection.
        std::fs::write(d.join("blank.txt"), "\n  \n\r\n").unwrap();
        assert_eq!(
            read_scan_file(&d, "blank.txt").unwrap(),
            Some(HashSet::new())
        );
    }

    /// A UTF-8 BOM is not whitespace: it is stripped before the line is
    /// parsed, so the first language is not hidden.
    #[test]
    fn a_utf8_bom_does_not_hide_the_first_language() {
        let d = dir("bom");
        std::fs::write(d.join("scan.txt"), "\u{feff}Chinese\n").unwrap();
        let set = read_scan_file(&d, "scan.txt").unwrap().unwrap();
        assert_eq!(
            set,
            HashSet::from([AudioCode::ZH_CN]),
            "the BOM is stripped before the line is parsed"
        );
    }

    /// The tolerant case R-8 keeps: one unknown line beside a known one is
    /// skipped, and `read_scan_file` warns for each unknown line. The warning
    /// is asserted through `girpr_log::test_support::logs_of`: `tracing` caches
    /// a callsite's interest process-globally, so a bare `set_default` could
    /// lose this line to a sibling that reached the same `warn!` without a
    /// subscriber under threaded `cargo test` (the helper's keepers and
    /// interest-cache rebuild prevent that).
    #[test]
    fn an_unrecognized_line_beside_a_known_one_is_skipped() {
        let d = dir("unrecognized");
        std::fs::write(d.join("scan.txt"), "Japanese\nKlingon\n").unwrap();

        let mut set = None;
        let logs = girpr_log::test_support::logs_of(|| {
            set = read_scan_file(&d, "scan.txt").unwrap();
        });
        assert_eq!(set, Some(HashSet::from([AudioCode::JA_JP])));
        assert!(
            logs.contains("unrecognized line in the audio scan file; ignored"),
            "the dropped line must be warned about: {logs}"
        );
        assert!(
            logs.contains("Klingon"),
            "the warning names the line: {logs}"
        );
        assert!(
            logs.contains(&d.join("scan.txt").display().to_string()),
            "the warning names the file: {logs}"
        );
    }

    /// The scan file is written through a temp in the same directory and then
    /// renamed, so a failed write cannot leave a truncated selection behind.
    #[test]
    fn the_scan_file_is_published_atomically() {
        let d = dir("atomic");
        write_scan_file(&d, "scan.txt", &HashSet::new()).unwrap();
        write_scan_file(&d, "scan.txt", &HashSet::from([AudioCode::JA_JP])).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("scan.txt")).unwrap(),
            "Japanese"
        );
        assert!(
            !d.join("scan.txt.girpr_tmp").exists(),
            "the temp is renamed away, not left beside the file"
        );
    }

    /// The scan dir is server data and the write creates its parent. An escape
    /// must not create or write anything outside the game dir; the read path
    /// refuses it instead of calling it "absent".
    #[test]
    fn a_scan_path_that_escapes_the_game_dir_is_not_read_or_written() {
        let d = dir("escape");
        let set: HashSet<AudioCode> = [AudioCode::EN_US].into_iter().collect();
        assert!(write_scan_file(&d, "../outside.txt", &set).is_err());
        assert!(!d.parent().unwrap().join("outside.txt").exists());
        assert!(
            read_scan_file(&d, "../outside.txt").is_err(),
            "an escaping path is an error, not an absent file"
        );
    }
}
