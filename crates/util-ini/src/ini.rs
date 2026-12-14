use std::collections::HashSet;
use std::fmt::Write as FmtWrite;
use std::path::Path;

use anyhow::{Context, Result};
use ini::Ini;

use girpr_line_reader::{BomPolicy, non_blank_lines};
use girpr_util_path::atomic::write_atomic;
use girpr_util_path::clean_rel;
use girpr_util_path::{BoundedReadError, read_capped_to_string};

/// Hard ceiling on a config text file, enforced as the pieces arrive.
///
/// These files are launcher bookkeeping — hundreds of bytes for
/// `config.ini`, a short JSON line per entry for the lists — so one
/// mebibyte sits orders of magnitude above any of them while keeping what
/// a replaced or planted file can force a reader to hold bounded. A file
/// past the line is the unreadable error these readers already return,
/// never a truncated parse.
const MAX_CONFIG_BYTES: usize = 1 << 20;

/// Read a config text file whole, up to [`MAX_CONFIG_BYTES`] — the one
/// bounded reader every site below shares, so absence stays `NotFound`
/// inside the error and the cap is the same line everywhere.
fn read_bounded_text(path: &Path) -> Result<String, BoundedReadError> {
    read_capped_to_string(path, MAX_CONFIG_BYTES)
}

/// Which matching `game_version` line wins.
///
/// The repair binary takes the **last** match across the whole file; the
/// capture tool takes the **first** match inside `[General]`. The choice is a
/// parameter because the two programs deliberately disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    First,
    Last,
}

/// Whether a `[General]` header must precede a `game_version` match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionRequirement {
    /// Scan the whole file, including headerless keys.
    Any,
    /// Only lines after a `[General]` header count. The header spelling is
    /// lenient (leading whitespace and unbalanced/multiple brackets), matching
    /// the launcher's own reader.
    GeneralOnly,
}

/// Scan `game_version` lines in pure text: no file I/O, no key-shape rule and
/// no error wording.
///
/// `value_of` receives each non-blank line with its line terminator removed
/// but otherwise raw, so a caller that anchors the key at column zero can
/// still tell an indented line from an unindented one. It returns the version
/// when the line has the caller's key shape. That keeps validation at the call
/// site: this crate
/// requires the key at column zero and ignores an empty value, while the
/// capture tool trims the key and reports an empty value as a failure. The
/// `Selection` / `SectionRequirement` pair is the only policy shared here.
pub fn game_version_from_text(
    text: &str,
    selection: Selection,
    section: SectionRequirement,
    mut value_of: impl FnMut(&str) -> Option<String>,
) -> Option<String> {
    let mut in_general = false;
    let mut last = None;
    // One leading BOM is stripped, as in the config-list readers: U+FEFF is
    // not whitespace, so a BOM'd first `game_version=` line (or a BOM'd
    // `[General]` header) would otherwise be invisible to this scan.
    for (_, line) in non_blank_lines(text, BomPolicy::Strip) {
        if section == SectionRequirement::GeneralOnly {
            let header = line.trim();
            if header.starts_with('[') {
                // A trailing `;`/`#` comment after the closing bracket does
                // not change which section the header names.
                let header = header.split([';', '#']).next().unwrap_or(header);
                in_general =
                    header.trim().trim_matches(|c| c == '[' || c == ']').trim() == "General";
                continue;
            }
            if !in_general {
                continue;
            }
        }
        if let Some(value) = value_of(line) {
            match selection {
                Selection::First => return Some(value),
                Selection::Last => last = Some(value),
            }
        }
    }
    last
}

/// Parse `config.ini` last `game_version=` match.
/// NOTE(starward-parity): last-match-wins mirrors upstream's dict parse;
/// missing file means fresh install. Do not "fix" to first-match.
///
/// `Ok(None)` is the documented fresh-install/absent case (and a file with no
/// match). A read error other than `NotFound` is `Err`: an unreadable
/// `config.ini` must not silently look like a fresh install and overwrite the
/// version on the next bump.
/// Starward parity at `reference-projects/Starward-next`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`:
/// `GameConfigService.GetGameConfigIniAsync` (lines 29-71 of
/// `src/Starward.GameInstall/GameConfigService.cs`) matches line-start
/// `key=value` pairs (regex, line 70), trims key and value, and overwrites
/// in a case-insensitive dict (lines 37-45) — last wins, including an empty
/// value. Girpr's stricter read below (exact line-start key, last
/// *non-empty* wins) is a deliberate deviation, kept so an empty trailing
/// value cannot shadow a real one.
/// `docs/girpr/repair-findings-and-verdict.md` §1 owns that version-read claim.
pub fn read_game_version(game_dir: &Path) -> anyhow::Result<Option<String>> {
    let p = game_dir.join("config.ini");
    let text = match read_bounded_text(&p) {
        Ok(text) => text,
        Err(BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(e) => return Err(e).with_context(|| format!("read {}", p.display())),
    };
    Ok(game_version_from_text(
        &text,
        Selection::Last,
        SectionRequirement::Any,
        game_version_line,
    ))
}

/// The value of one `game_version` line, if it has the documented shape.
///
/// The key must start the line exactly (no leading whitespace) and be exactly
/// `game_version`; optional whitespace may surround the first `=`, and the
/// value is everything after it, trimmed of surrounding whitespace. A later
/// `=` stays in the value. A line with nothing after `=` — or only whitespace
/// after it — is not a match; the caller keeps the **last** match, so a
/// whitespace-only value must not shadow an earlier real one with an empty
/// string.
fn game_version_line(line: &str) -> Option<String> {
    let (key, rest) = split_first_eq(line)?;
    if key.trim_end() != "game_version" {
        return None;
    }
    let value = rest.trim();
    if value.is_empty() {
        return None;
    }
    Some(value.to_string())
}

/// Split an INI line at its **first** `=`.
///
/// This is the `game_version` scan's spelling of the shared boundary rule;
/// the config loader applies the same first-`=` rule in its own pre-pass
/// before handing the line to the INI library. Both treat a later `=` as part
/// of the value. Only that boundary is shared; the callers keep their own key
/// anchoring, trimming and empty-value rules, which deliberately differ.
fn split_first_eq(line: &str) -> Option<(&str, &str)> {
    line.split_once('=')
}

/// Read res_category ignore file: JSON-lines {"category":"...","is_delete":true}.
///
/// `Ok(None)` means the file is not there (the launcher did not configure
/// it); `Err` means it is there but could not be read **or** its text could
/// not be parsed into any entry, which must not become an empty ignore set
/// without a trace. One leading UTF-8 BOM is stripped; a mixed file warns per
/// bad line and keeps the well-formed entries (see `parse_config_list`).
///
/// A line is an entry only when `is_delete` is `true`; an absent or `false`
/// `is_delete` is the launcher's explicit no-op. A wrong-typed `is_delete`,
/// or `is_delete: true` without a string `category`, is a malformed entry —
/// not a silent skip: ignoring it would leave a category the user excluded
/// repaired.
pub fn read_ignore_categories(path: &Path) -> anyhow::Result<Option<HashSet<String>>> {
    let Some(text) = read_config_list(path, "ignore categories")? else {
        return Ok(None);
    };
    let set = parse_config_list(path, "ignore categories", &text, |v| {
        let Some(is_delete) = v.get("is_delete") else {
            // `{}` and an absent `is_delete` are the launcher's no-op.
            return Ok(None);
        };
        let is_delete = is_delete.as_bool().ok_or_else(|| {
            anyhow::anyhow!(
                "`is_delete` must be a boolean, found {}",
                json_kind(is_delete)
            )
        })?;
        if !is_delete {
            return Ok(None);
        }
        let category = v.get("category").and_then(|c| c.as_str()).ok_or_else(|| {
            anyhow::anyhow!("`category` must be a string when `is_delete` is true")
        })?;
        Ok(Some(category.to_string()))
    })?;
    Ok(Some(set))
}

/// Read blacklist file: JSON-lines {"fileName":"..."}.
///
/// Entries are normalised once, here at the boundary, through
/// [`clean_rel`]: the plan compares them against the cleaned manifest rel, so
/// a `./`- or `//`-spelled entry must become the same string or it protects
/// nothing. An entry that cannot be a contained rel is a broken explicit
/// configuration and is refused with the entry in the error, not dropped
/// (silently ignoring it is the fail-open this normalisation closes).
///
/// The absent/unreadable/parse split is the same as
/// [`read_ignore_categories`]: a missing file is an empty blacklist; a file
/// that cannot be read, or whose only text is unparseable or malformed, is an
/// error. A line without a string `fileName` is a malformed entry, not a
/// silent no-op (the case where an explicit exclusion protects nothing).
pub fn read_blacklist(path: &Path) -> anyhow::Result<Option<HashSet<String>>> {
    let Some(text) = read_config_list(path, "blacklist")? else {
        return Ok(None);
    };
    let raw = parse_config_list(path, "blacklist", &text, |v| {
        let name = v.get("fileName").and_then(|n| n.as_str()).ok_or_else(|| {
            anyhow::anyhow!(
                "`fileName` must be a string, found {}",
                v.get("fileName").map_or("nothing", json_kind)
            )
        })?;
        Ok(Some(name.to_string()))
    })?;
    raw.into_iter()
        .map(|entry| clean_rel(&entry).with_context(|| format!("blacklist entry {entry:?}")))
        .collect::<anyhow::Result<HashSet<_>>>()
        .map(Some)
}

/// Parse one of the launcher's JSON-lines lists.
///
/// One leading UTF-8 BOM is stripped first, as in
/// the product's `repair::audio::read_scan_file`: the launcher may write one, and
/// U+FEFF is not whitespace, so `trim` would leave it glued to the first `{`
/// and make that line unparseable.
///
/// A line that is not JSON is warned with its 1-based line number and skipped.
/// So is a parseable line that is not a JSON object or whose required fields
/// are missing or wrong-typed: the reader's closure returns `Err`, which is
/// the same malformed-entry state (a `{"fileName":123}` must not silently
/// disable an explicit exclusion). Skipping bad lines keeps the well-formed
/// entries usable when the launcher wrote a crash-truncated or corrupt tail.
/// But a file whose non-blank text produced no entry **and** had at least one
/// bad line is refused: degrading an explicit configuration to "delete
/// nothing" (ignore categories) or "no blacklist" would silently change what
/// the run repairs and keeps, which is what R-6 fixed for the read errors. A
/// valid but entryless line (`{}`) and a genuinely blank file stay empty
/// selections.
fn parse_config_list(
    path: &Path,
    what: &str,
    text: &str,
    mut entry: impl FnMut(&serde_json::Value) -> anyhow::Result<Option<String>>,
) -> anyhow::Result<HashSet<String>> {
    let mut set = HashSet::new();
    let mut first_failure: Option<(usize, String)> = None;
    for (i, line) in non_blank_lines(text, BomPolicy::Strip) {
        let line = line.trim();
        let failure = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) if !v.is_object() => Some(anyhow::anyhow!("the line is not a JSON object")),
            Ok(v) => match entry(&v) {
                Ok(Some(entry)) => {
                    set.insert(entry);
                    None
                }
                Ok(None) => None,
                Err(e) => Some(e),
            },
            Err(e) => Some(e.into()),
        };
        if let Some(e) = failure {
            tracing::warn!(
                path = %path.display(),
                line = i,
                error = %e,
                "invalid entry in the {what} list; ignored"
            );
            first_failure.get_or_insert((i, e.to_string()));
        }
    }
    if set.is_empty()
        && let Some((line, e)) = first_failure
    {
        return Err(anyhow::anyhow!(
            "{what} file {} has no usable entry: line {line}: {e}",
            path.display()
        ));
    }
    Ok(set)
}

/// A short name for a JSON value's type, for a malformed-entry message.
fn json_kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

/// The shared absent/error split for the launcher's JSON-lines config files.
fn read_config_list(path: &Path, what: &str) -> anyhow::Result<Option<String>> {
    match read_bounded_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {what} file {}", path.display())),
    }
}

/// Whether the test-only `GIRPR_TEST_NO_FSYNC` hook is on.
///
/// Default **off**: an unset variable, or any value other than an unambiguous
/// truthy one (`1`, `true`, `yes`, `on`), leaves the `config.ini` `sync_all` in
/// place, so production still flushes the temp file before the rename. Tests
/// opt in through `.config/nextest.toml` to stop paying an HDD flush per real
/// repair; the value is read once per process, not once per write. The temp-file
/// write and the rename are unchanged, so the file contents and any reopen
/// assertion are unaffected — only the durable write-back is skipped.
fn test_no_fsync() -> bool {
    static NO_FSYNC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NO_FSYNC.get_or_init(|| {
        matches!(
            std::env::var("GIRPR_TEST_NO_FSYNC").as_deref(),
            Ok("1") | Ok("true") | Ok("yes") | Ok("on")
        )
    })
}

/// The refusal for a game dir that cannot hold `config.ini`.
///
/// A missing path, a path that exists as something other than a directory, and
/// a link whose target is missing are different mistakes: the message must
/// name the one that happened instead of calling every case "does not exist".
///
/// `Ok(Some(_))` is that refusal. `Ok(None)` means the path could not be
/// classified without swallowing a different error (for example the target of
/// an existing link could not be resolved); the caller then surfaces the
/// original I/O error rather than inventing a refusal. `Err` is a failure to
/// inspect the path itself: the `NotFound` caller surfaces it, with the path
/// named, because calling an unreadable path "missing" would be a guess. The
/// `NotADirectory` caller keeps its own error instead: that kind already names
/// the real condition, so nothing is being guessed there.
///
/// A Windows junction is a reparse point, but Rust's `FileType::is_symlink`
/// reports name-surrogate reparse tags (symlinks and mount points/junctions)
/// as links, so a dangling junction is classified here too. Other reparse
/// points (cloud placeholders, for example) are not name surrogates and stable
/// `std` does not expose them as links; a dangling one therefore reads as "is
/// not a directory". Detecting those needs the Windows reparse-point APIs,
/// which this crate deliberately does not take on.
fn game_dir_refusal(game_dir: &Path) -> std::io::Result<Option<anyhow::Error>> {
    // `Path::exists()` follows links, so it reads a dangling link as absent.
    // `symlink_metadata` inspects the link itself and tells the two apart.
    let state = match std::fs::symlink_metadata(game_dir) {
        Ok(md) if md.file_type().is_symlink() => match std::fs::metadata(game_dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "is a dangling symlink",
            Ok(_) => "is not a directory",
            Err(_) => return Ok(None),
        },
        Ok(_) => "is not a directory",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "does not exist",
        // A path component is not a directory, so the game dir cannot be one
        // either (the `ENOTDIR` answer some platforms give for
        // `<non-directory>/config.ini`).
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => "is not a directory",
        Err(e) => return Err(e),
    };
    Ok(Some(anyhow::anyhow!(
        "game dir {} {state}",
        game_dir.display()
    )))
}

/// The `NotFound` caller's error for a game dir that could not be inspected.
///
/// The inspection error keeps its kind (a caller can still tell the failure
/// apart) but gains the path context the call site adds, so the caller is not
/// left with a bare OS error.
fn inspect_game_dir_error(game_dir: &Path, inspection: std::io::Error) -> anyhow::Error {
    anyhow::Error::from(inspection).context(format!("inspect game dir {}", game_dir.display()))
}

/// Bump (or create) game-dir `config.ini` with latest version + channel fields.
///
/// The game directory must already exist as a directory; only `config.ini`
/// itself may be missing (the fresh-install input). A missing directory, or a
/// path that exists but is not a directory, is an error and is not created,
/// even though the shared atomic writer would create a parent: this writer
/// repairs an existing install, so a wrong path must be reported rather than
/// turned into a stray file tree.
///
/// Collapse parity (`GameVersionBase.UpdateGameVersion` /
/// `UpdateGameChannels` and `Hi3Helper.Data.IniFile` load/save;
/// `reference-projects/Collapse/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs`
/// and `reference-projects/Collapse/Hi3Helper.Core/Data/IniFile.cs`):
/// section-preserving surgical update.
/// Every `[section]` survives (duplicate sections merged, names matched
/// case-insensitively); only keys inside `[General]` (matched
/// case-insensitively) are forced; everything else passes through untouched.
/// Comment (`;` / `#`, no-`=` lines) and blank lines are dropped on load and a
/// single blank separator is re-emitted after each section, because neither
/// launcher's INI layer round-trips them.
///
/// Forced in `[General]`: `game_version=<latest>`, `channel` / `sub_channel`
/// per biz (cn `1/1`, global `1/0`, bili `14/0`) and `game_biz` — the
/// `game_biz` force is a deliberate Starward carryover
/// (`SetGameConfigIniAsync` writes it, Collapse never does; game/launcher
/// interop expects it, so it stays forced).
/// Passthrough, never created: `cps`, `sdk_version`, `uapc`, `wpf_version`,
/// `predownload`, `plugin_*_version`. An existing `cps=` line (any biz or
/// spelling the section collection preserves) or `sdk_version=` line —
/// including an existing empty `sdk_version=` — survives a bump as parsed;
/// a missing one stays missing. That is not byte-verbatim beyond
/// `collect_sections`: the library trims and unquotes values on load. The
/// real SDK version lives in `plugin_sdk_version`, which girpr never touches.
/// Starward-next parity at
/// `reference-projects/Starward-next` @
/// `ae5fcf9759289d86950ec486cf0daeb9a73616cc`:
/// `GameInstallRunner.PrepareContextAsync` (lines 170-173 of
/// `src/Starward.GameInstall/GameInstallRunner.cs`) reads the existing
/// config and overwrites only `Channel` / `SubChannel` / `GameBiz`, and
/// `GameConfigService.SetGameConfigIniAsync` (lines 75-94 of
/// `src/Starward.GameInstall/GameConfigService.cs`) writes the passthrough
/// settings and then each modelled key only when not empty
/// (`AppendIfNotEmpty`), so upstream likewise never invents a missing
/// `cps` / `sdk_version`. The existing-empty exception is the passthrough
/// above (upstream drops a canonical empty `sdk_version=`).
///
/// Save shape matches Collapse `IniFile.SaveInner`: sections in first-seen
/// order (`[General]` appended last when missing), keys within a section
/// sorted alphabetically (case-insensitive), UTF-8, blank line after each
/// section. Header-less keys (no preceding `[section]`) are treated as
/// `[General]` — a deliberate deviation from Collapse's generic `[default]`
/// bucket, since game-dir files are `[General]`-scoped.
///
/// See Collapse
/// `reference-projects/Collapse/CollapseLauncher/Classes/GameManagement/Versioning/GameVersionBase.IniConfig.cs`
/// (`UpdateGameVersion`, `UpdateGameChannels`) and
/// `reference-projects/Collapse/Hi3Helper.Core/Data/IniFile.cs` (`LoadInner`,
/// `SaveInner`, `TryAddOrOverrideSectionValue`); Starward `game_biz` force in
/// `GameConfigService.SetGameConfigIniAsync`
/// (`reference-projects/Starward-next/src/Starward.GameInstall/GameConfigService.cs`
/// @ `ae5fcf9759289d86950ec486cf0daeb9a73616cc`).
pub fn write_config_ini(
    game_dir: &Path,
    latest: &str,
    biz: &str,
    channel: (&str, &str),
) -> Result<()> {
    let path = game_dir.join("config.ini");
    // One read: `exists()` then a read would stat twice and leave a TOCTOU
    // window. Absent is the documented fresh-install input; any other read
    // error is refused rather than silently treated as an empty config.
    let text = match read_bounded_text(&path) {
        Ok(text) => text,
        Err(BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            // `NotFound` covers both "no config.ini yet" (fresh install, a
            // supported input) and a game dir that is missing or not a
            // directory. This writer only updates an existing install, so the
            // latter stays an error: the post phase runs after the game dir was
            // scanned, and creating a tree for a wrong path would hide the
            // mistake instead of reporting it.
            if !game_dir.is_dir() {
                return match game_dir_refusal(game_dir) {
                    Ok(Some(refusal)) => Err(refusal),
                    Ok(None) => Err(e.into()),
                    // The original error was `NotFound`, so an inspection
                    // failure (a permission denial on the way to the path, for
                    // example) is the honest answer; reporting the path as
                    // missing would be a guess.
                    Err(inspection) => Err(inspect_game_dir_error(game_dir, inspection)),
                };
            }
            String::new()
        }
        Err(BoundedReadError::Io(e)) => {
            // Some platforms answer `ENOTDIR` for `<non-directory>/config.ini`
            // instead of `NotFound`; name the real condition there too rather
            // than passing the nested read through as an unreadable file.
            // Only that kind means the path is not a directory: any other
            // error (a permission failure on a parent, say) keeps its own kind
            // and message instead of being relabelled.
            // An inspection failure falls through to the original
            // `NotADirectory`, which already names the real condition; unlike
            // the `NotFound` arm, nothing is being guessed.
            if e.kind() == std::io::ErrorKind::NotADirectory
                && let Ok(Some(refusal)) = game_dir_refusal(game_dir)
            {
                return Err(refusal);
            }
            return Err(e.into());
        }
        // Past the ceiling the file is refused unreadable, naming the path
        // and the line — the existing config.ini on disk is left untouched,
        // because a truncated parse must never be rewritten as the config.
        Err(e) => {
            return Err(anyhow::anyhow!("read {}: {e}", path.display()));
        }
    };
    let mut sections = collect_sections(&parse_ini(&text)?);
    merge_ini(&mut sections, latest, biz, channel);
    let out = render_ini(&mut sections);
    publish_ini(&path, out.as_bytes())
}

/// One `[section]` in the launcher's save shape, in first-seen order.
struct SectionOut {
    /// First-seen spelling (`General` for headerless keys and `[General]`).
    name: String,
    /// (first-seen key spelling, value). Duplicate keys are collapsed
    /// last-wins when the library's storage is folded into this shape.
    keys: Vec<(String, String)>,
}

impl SectionOut {
    /// Last-wins upsert that keeps the first-seen key spelling.
    fn insert(&mut self, key: &str, value: &str) {
        if let Some(slot) = self
            .keys
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            slot.1 = value.to_string();
        } else {
            self.keys.push((key.to_string(), value.to_string()));
        }
    }
}

/// The index of the first section with this name, case-insensitively.
fn find_section(sections: &[SectionOut], name: &str) -> Option<usize> {
    sections
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(name))
}

/// The `[General]` index, created when it is not there yet.
fn ensure_general(sections: &mut Vec<SectionOut>) -> usize {
    match find_section(sections, "General") {
        Some(i) => i,
        None => {
            sections.push(SectionOut {
                name: "General".to_string(),
                keys: Vec::new(),
            });
            sections.len() - 1
        }
    }
}

/// Drop the lines the launcher's INI layer ignores but that `rust-ini` would
/// otherwise fold into the following key: blank lines, `;`/`#` comments at
/// any indentation, and lines with no usable `key=` boundary. The library
/// only recognises column-zero comments and treats a keyless line as the
/// start of a multi-line key, so this keeps the old fail-closed shape while
/// leaving section/key/value tokenisation to the library.
///
/// One kept line needs more than filtering: a value ending in an unpaired
/// backslash would make the library treat the newline as a continuation and
/// swallow the next kept line — a key, or even a whole section header —
/// into the value, dropping the backslash. A trailing space after the
/// backslash keeps it ordinary value text (the library trims it back off a
/// standard value), so the backslash survives verbatim and the next kept
/// line parses on its own. The last kept line is left alone: with nothing
/// after it, the library's end-of-stream handling of a trailing backslash
/// is the behaviour to keep.
fn strip_ignored_lines(text: &str) -> String {
    // A leading BOM is an encoding marker, not part of the first line:
    // U+FEFF is not whitespace, so without this a BOM'd `[section]` header
    // is not recognised as one and its keys land in the previous section
    // (and a BOM'd first key keeps the BOM glued to its name).
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut kept_lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            // An empty `[]` header is ignored by the launcher's loader too.
            if trimmed.len() > 2 {
                kept_lines.push(line);
            }
            continue;
        }
        if trimmed.starts_with('[') {
            // A header with a trailing comment (`[Launcher] ; note`) names
            // the same section as the bare header. Emit only the header
            // part, so the comment is dropped like every other comment and
            // the following keys stay in this section instead of migrating
            // to the previous one.
            if let Some(comment) = trimmed.find([';', '#']) {
                let header = trimmed[..comment].trim_end();
                if header.len() > 2 && header.ends_with(']') {
                    kept_lines.push(header);
                    continue;
                }
            }
        }
        let Some((key, _)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim_end().is_empty() {
            continue;
        }
        kept_lines.push(line);
    }
    let mut kept = String::with_capacity(text.len());
    let last = kept_lines.len().saturating_sub(1);
    for (index, line) in kept_lines.iter().enumerate() {
        kept.push_str(line);
        if index < last && ends_with_unpaired_backslash(line) {
            kept.push(' ');
        }
        kept.push('\n');
    }
    kept
}

/// Whether the line ends in an odd number of backslashes. In the library's
/// no-escape value scan, backslashes pair up as ordinary text and only an
/// unpaired final one — odd trailing count — escapes the newline into a
/// line continuation; an even count already ends the value cleanly.
fn ends_with_unpaired_backslash(line: &str) -> bool {
    line.bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1
}

/// Load the existing text with `rust-ini` owning tokenisation and duplicate
/// folding. The no-escape loader is deliberate: `rust-ini`'s default escape
/// mode would turn a Windows path such as `C:\games` into `C:games`.
///
/// With the `case-insensitive` feature, section names and keys keep their
/// first-seen spelling while matching case-insensitively. Headerless keys
/// land in `[General]` (a deliberate deviation from Collapse's generic
/// `[default]` bucket, since game-dir files are `[General]`-scoped).
fn parse_ini(text: &str) -> Result<Ini> {
    let kept = strip_ignored_lines(text);
    Ini::load_from_str_noescape(&kept).context("parse config.ini")
}

/// Fold the library's storage into the launcher's save shape: one entry per
/// section in first-seen order, headerless keys merged into `[General]`,
/// duplicate sections merged into the first-seen spelling and duplicate keys
/// collapsed last-wins. `rust-ini` stores every parsed occurrence and `get`
/// returns the *first*, which would otherwise keep a stale channel/version.
fn collect_sections(ini: &Ini) -> Vec<SectionOut> {
    let names: Vec<Option<String>> = ini.sections().map(|s| s.map(str::to_string)).collect();
    let mut sections: Vec<SectionOut> = Vec::new();
    for name in names {
        // Headerless keys are the `General` created by `ensure_general`; a
        // spelled `[General]` (in any case) keeps its first-seen spelling.
        let spelling = name.as_deref().unwrap_or("General");
        let idx = match find_section(&sections, spelling) {
            Some(i) => i,
            None => {
                sections.push(SectionOut {
                    name: spelling.to_string(),
                    keys: Vec::new(),
                });
                sections.len() - 1
            }
        };
        // Duplicate `[section]` headers are separate `Properties` in the
        // library; fold them in file order so a later key wins.
        for props in ini.section_all(name.as_deref()) {
            for (key, value) in props.iter() {
                sections[idx].insert(key, value);
            }
        }
    }
    sections
}

/// Force the version and channel keys in `[General]`.
///
/// Forced: `game_version=<latest>`, `channel` / `sub_channel` (the pair) and
/// `game_biz` — the `game_biz` force is a deliberate Starward carryover
/// (`SetGameConfigIniAsync` writes it, Collapse never does; game/launcher
/// interop expects it, so it stays forced).
/// Passthrough, never created: `cps`, `sdk_version`, `uapc`, `wpf_version`,
/// `predownload`, `plugin_*_version`. An existing `cps=` or `sdk_version=`
/// line — including an existing empty `sdk_version=` — survives as parsed by
/// the section collection (not byte-verbatim beyond that collection, which
/// trims and unquotes values on load); a missing one stays missing. See
/// `write_config_ini` for the Starward-next parity passage:
/// `GameInstallRunner.PrepareContextAsync` overwrites only
/// channel/sub_channel/game_biz on the read-back config, and
/// `GameConfigService.SetGameConfigIniAsync` appends modelled keys only when
/// not empty, in `reference-projects/Starward-next` @
/// `ae5fcf9759289d86950ec486cf0daeb9a73616cc`.
fn merge_ini(sections: &mut Vec<SectionOut>, latest: &str, biz: &str, channel: (&str, &str)) {
    let g = ensure_general(sections);
    sections[g].insert("game_version", latest);
    sections[g].insert("channel", channel.0);
    sections[g].insert("sub_channel", channel.1);
    sections[g].insert("game_biz", biz);
}

/// Render the loaded and merged sections in Collapse `SaveInner`'s save shape:
/// sections in first-seen order, keys sorted alphabetically
/// (case-insensitive), and a blank line after each section. Values are
/// written verbatim rather than through the library's writer so the launcher
/// sees the same spelling it wrote (and so non-ASCII stays unescaped).
fn render_ini(sections: &mut [SectionOut]) -> String {
    let mut out = String::new();
    for s in sections.iter_mut() {
        s.keys.sort_by_key(|a| a.0.to_ascii_lowercase());
    }
    // Writing to a `String` is infallible, so the `fmt::Result` is ignored;
    // the blank line after each section is still pushed by hand.
    for s in sections.iter() {
        let _ = writeln!(out, "[{}]", s.name);
        for (key, value) in &s.keys {
            let _ = writeln!(out, "{key}={value}");
        }
        out.push('\n');
    }
    out
}

/// Write the rendered INI through the shared atomic writer.
///
/// The version bump must survive a power loss, so the temp is synced before
/// the rename; the test hook skips only that sync, never the write or rename.
fn publish_ini(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic(path, bytes, !test_no_fsync())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use girpr_util_path::junction_support::{
        junction_fixture_decision, require_junction, try_junction_dir,
    };
    use girpr_util_path::symlink_support::{
        require_symlink, symlink_fixture_decision, try_symlink_dir,
    };
    use girpr_util_path::test_support::FixtureRefusal;
    use std::collections::HashSet;

    /// The names left in a directory, so a test can assert that no temp file
    /// outlives a config write without knowing the temp name the crate picked.
    fn entries(path: &std::path::Path) -> Vec<String> {
        girpr_tempdir::test_support::entry_names_with(path, |_| true)
    }

    #[test]
    fn version_last_match_wins() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "version_last_match_wins");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\ngame_version=4.0.0\ngame_version=5.1.0\n",
        )
        .unwrap();
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "5.1.0");
    }

    /// Exactly at the ceiling a config still reads (and a writer still
    /// rewrites it); one byte past it every reader refuses with the
    /// ceiling named, and the writer leaves the oversized file untouched
    /// rather than rewriting a truncated parse over it. The oversized
    /// fixtures are sparse: the read, not the write, is what is capped.
    #[test]
    fn a_config_past_the_cap_is_unreadable_not_truncated() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "config_cap");
        let head = "[General]\ngame_version=9.9.0\n;";
        let pad = MAX_CONFIG_BYTES - head.len() - 1;
        let at_cap = format!("{head}{}\n", "x".repeat(pad));
        assert_eq!(at_cap.len(), MAX_CONFIG_BYTES);
        std::fs::write(dir.join("config.ini"), &at_cap).unwrap();
        assert_eq!(
            read_game_version(&dir).unwrap().unwrap(),
            "9.9.0",
            "exactly at the cap is read whole"
        );
        write_config_ini(&dir, "9.10.0", "hk4e_global", ("1", "0")).unwrap();
        let rewritten = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(
            rewritten.contains("game_version=9.10.0"),
            "a config at the cap is still rewritten: {rewritten:.80}"
        );

        let sparse = |path: &std::path::Path| {
            let f = std::fs::File::create(path).unwrap();
            f.set_len(MAX_CONFIG_BYTES as u64 + 1).unwrap();
        };
        sparse(&dir.join("config.ini"));
        let err = read_game_version(&dir).expect_err("one byte past the cap is refused");
        let text = format!("{err:#}");
        assert!(
            text.contains(&format!("exceeds {MAX_CONFIG_BYTES} bytes")),
            "{text}"
        );

        let err = write_config_ini(&dir, "9.11.0", "hk4e_global", ("1", "0"))
            .expect_err("the writer refuses the oversized config too");
        let text = format!("{err:#}");
        assert!(
            text.contains(&format!("exceeds {MAX_CONFIG_BYTES} bytes")),
            "{text}"
        );
        assert_eq!(
            std::fs::metadata(dir.join("config.ini")).unwrap().len(),
            MAX_CONFIG_BYTES as u64 + 1,
            "the oversized config is left untouched, not rewritten truncated"
        );

        let list = dir.join("blacklist.json");
        sparse(&list);
        let err = read_blacklist(&list).expect_err("the shared reader caps the lists too");
        let text = format!("{err:#}");
        assert!(
            text.contains(&format!("exceeds {MAX_CONFIG_BYTES} bytes")),
            "{text}"
        );
        assert_eq!(
            read_blacklist(&dir.join("missing.json")).unwrap(),
            None,
            "absence is still absence, not over-cap"
        );
    }

    /// The line scan keeps the documented shape: no leading whitespace
    /// before the key, whitespace allowed around `=`, a value of at least one
    /// character, trailing whitespace trimmed, and the last match wins.
    #[test]
    fn version_pattern_keeps_its_anchored_shape() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "version_shape");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\n game_version=9.9.9\ngame_version=4.0.0\ngame_version = 5.1.0  \ngame_version=\n",
        )
        .unwrap();
        assert_eq!(
            read_game_version(&dir).unwrap().unwrap(),
            "5.1.0",
            "the indented and the empty-value lines must not match"
        );
    }

    #[test]
    fn version_line_shapes() {
        let cases = [
            ("game_version=1.0.0", Some("1.0.0")),
            (" game_version=1.0.0", None),
            ("\tgame_version=1.0.0", None),
            ("game_version=", None),
            ("game_version", None),
            ("game_version_extra=1.0.0", None),
            ("Game_version=1.0.0", None),
            ("game_version\t=\t1.0.0\t", Some("1.0.0")),
            ("game_version = 1.0.0   ", Some("1.0.0")),
            ("game_version=1=2=3", Some("1=2=3")),
            ("game_version=   ", None),
            ("game_version=\t ", None),
        ];
        for (line, expected) in cases {
            assert_eq!(
                game_version_line(line).as_deref(),
                expected,
                "line {line:?}"
            );
        }
    }

    /// A trailing whitespace-only `game_version` line is absent, not an
    /// empty version: with last-match-wins it must not shadow an earlier
    /// real version, and on its own it reads as no version at all.
    #[test]
    fn a_whitespace_only_version_does_not_shadow_a_real_one() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "whitespace_version");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\ngame_version=4.0.0\ngame_version=   \n",
        )
        .unwrap();
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "4.0.0");

        std::fs::write(
            dir.join("config.ini"),
            "[General]\ngame_version=4.0.0\ngame_version = \t \n",
        )
        .unwrap();
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "4.0.0");

        std::fs::write(dir.join("config.ini"), "[General]\ngame_version=   \n").unwrap();
        assert!(
            read_game_version(&dir).unwrap().is_none(),
            "a whitespace-only value is absent, not an empty version"
        );
    }

    /// The helper owns only selection and section tracking. Both callers'
    /// key shapes are supplied as closures so their validation stays local.
    #[test]
    fn version_reader_parameters_keep_first_last_and_section_distinct() {
        let text = "[Other]\ngame_version=9.9.9\n[General]\n game_version=8.8.8\ngame_version=7.0.0\ngame_version=6.0.0\n";
        let trimmed_key = |line: &str| {
            let (key, value) = line.split_once('=')?;
            if key.trim() != "game_version" {
                return None;
            }
            Some(value.trim().to_string())
        };
        assert_eq!(
            game_version_from_text(
                text,
                Selection::Last,
                SectionRequirement::Any,
                game_version_line
            ),
            Some("6.0.0".to_string()),
            "the repair reader takes the last match across the whole file"
        );
        assert_eq!(
            game_version_from_text(
                text,
                Selection::First,
                SectionRequirement::GeneralOnly,
                trimmed_key
            ),
            Some("8.8.8".to_string()),
            "the capture reader takes the first match in [General] and trims the key"
        );
        // A lenient header still opens the section; a malformed one still closes it.
        assert_eq!(
            game_version_from_text(
                "[[General]]\ngame_version=7.0.0\n[Other]\ngame_version=8.8.8\n",
                Selection::First,
                SectionRequirement::GeneralOnly,
                trimmed_key
            ),
            Some("7.0.0".to_string())
        );
        assert_eq!(
            game_version_from_text(
                "[Other]\ngame_version=7.0.0\n",
                Selection::Last,
                SectionRequirement::GeneralOnly,
                trimmed_key
            ),
            None
        );
        // Empty values are the caller's policy: a closure that accepts them
        // yields an empty string; the repair line shape rejects the line.
        assert_eq!(
            game_version_from_text(
                "game_version=\n",
                Selection::Last,
                SectionRequirement::Any,
                trimmed_key
            ),
            Some(String::new())
        );
        assert_eq!(
            game_version_from_text(
                "game_version=\n",
                Selection::Last,
                SectionRequirement::Any,
                game_version_line
            ),
            None
        );
    }

    /// A BOM is not whitespace: a BOM'd first `game_version=` line is a
    /// match for the whole-file reader, and a BOM'd `[General]` header
    /// opens the section for the `[General]`-only reader.
    #[test]
    fn a_bomd_first_version_line_and_header_are_seen() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "bom_version");
        std::fs::write(dir.join("config.ini"), "\u{feff}game_version=4.0.0\n").unwrap();
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "4.0.0");

        let trimmed_key = |line: &str| {
            let (key, value) = line.split_once('=')?;
            if key.trim() != "game_version" {
                return None;
            }
            Some(value.trim().to_string())
        };
        assert_eq!(
            game_version_from_text(
                "\u{feff}[General]\ngame_version=7.0.0\n",
                Selection::First,
                SectionRequirement::GeneralOnly,
                trimmed_key,
            ),
            Some("7.0.0".to_string()),
            "a BOM'd [General] header still opens the section"
        );
        // A comment after the closing bracket names the same section, and
        // a comment-suffixed non-General header still closes it.
        assert_eq!(
            game_version_from_text(
                "[General] ; main section\ngame_version=7.0.0\n[Other] # note\ngame_version=8.8.8\n",
                Selection::Last,
                SectionRequirement::GeneralOnly,
                trimmed_key,
            ),
            Some("7.0.0".to_string()),
            "a trailing comment does not change the section a header names"
        );
    }

    /// A BOM'd `[General]` header carrying a trailing comment opens the
    /// section for the `[General]`-only reader, for either comment marker.
    #[test]
    fn a_bomd_comment_suffixed_general_header_opens_the_section() {
        let trimmed_key = |line: &str| {
            let (key, value) = line.split_once('=')?;
            if key.trim() != "game_version" {
                return None;
            }
            Some(value.trim().to_string())
        };
        for comment in [';', '#'] {
            let text = format!(
                "\u{feff}[General] {comment} main section\ngame_version=7.0.0\n\
                 [Other] {comment} note\ngame_version=8.8.8\n"
            );
            assert_eq!(
                game_version_from_text(
                    &text,
                    Selection::Last,
                    SectionRequirement::GeneralOnly,
                    trimmed_key,
                ),
                Some("7.0.0".to_string()),
                "a BOM'd comment-suffixed [General] header ({comment}) still opens the section"
            );
        }
    }

    /// Rewriting a BOM'd or comment-suffixed config keeps every section
    /// where it was: the header is recognised, the marker/comment is gone,
    /// and no key migrates into the previous section.
    #[test]
    fn config_bump_preserves_bomd_and_comment_suffixed_sections() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "bom_sections");
        std::fs::write(
            dir.join("config.ini"),
            "\u{feff}[General]\ngame_version=4.0.0\n\
             [Launcher] ; launcher section\nlog_level=3\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(
            !text.contains('\u{feff}'),
            "the BOM is not rewritten: {text:?}"
        );
        assert_eq!(text.matches("[General]").count(), 1, "{text}");
        assert_eq!(text.matches("[Launcher]").count(), 1, "{text}");
        assert!(
            !text.contains("launcher section"),
            "the trailing comment is dropped: {text}"
        );
        let launcher_at = text.find("[Launcher]").unwrap();
        let log_at = text.find("log_level=3").unwrap();
        assert!(
            log_at > launcher_at,
            "log_level stays in [Launcher], after its header: {text}"
        );
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "5.1.0");

        // A BOM'd header-less first key keeps its name (no BOM glued to it)
        // and lands in [General] like any header-less key.
        std::fs::write(
            dir.join("config.ini"),
            "\u{feff}fps=60\ngame_version=1.0.0\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(!text.contains('\u{feff}'), "{text:?}");
        assert!(text.contains("fps=60"), "{text}");
        assert!(text.contains("game_version=5.1.0"), "{text}");
    }

    /// Rewriting a config whose `[General]` header is both BOM'd and
    /// comment-suffixed keeps every section and key where it was: the
    /// header is recognised, the BOM and the comment are gone, and no key
    /// migrates into another section.
    #[test]
    fn config_bump_preserves_a_bomd_comment_suffixed_general_header() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "bom_comment_general");
        std::fs::write(
            dir.join("config.ini"),
            "\u{feff}[General] ; main section\ngame_version=4.0.0\ncustom_key=keepme\n\
             [Launcher] ; launcher section\nlog_level=3\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(
            !text.contains('\u{feff}'),
            "the BOM is not rewritten: {text:?}"
        );
        assert_eq!(text.matches("[General]").count(), 1, "{text}");
        assert_eq!(text.matches("[Launcher]").count(), 1, "{text}");
        assert!(
            !text.contains("main section"),
            "the trailing comment on [General] is dropped: {text}"
        );
        assert!(
            !text.contains("launcher section"),
            "the trailing comment on [Launcher] is dropped: {text}"
        );
        let general_at = text.find("[General]").unwrap();
        let custom_at = text.find("custom_key=keepme").unwrap();
        let launcher_at = text.find("[Launcher]").unwrap();
        let log_at = text.find("log_level=3").unwrap();
        assert!(
            general_at < custom_at && custom_at < launcher_at,
            "custom_key stays in [General], before [Launcher]: {text}"
        );
        assert!(
            log_at > launcher_at,
            "log_level stays in [Launcher], after its header: {text}"
        );
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "5.1.0");
    }

    #[test]
    fn ignore_and_blacklist_parse() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "ignore_and_blacklist_parse");
        std::fs::write(
            dir.join("rc"),
            "{\"category\":\"10302\",\"is_delete\":true}\n{}\n",
        )
        .unwrap();
        assert!(
            read_ignore_categories(&dir.join("rc"))
                .unwrap()
                .unwrap()
                .contains("10302")
        );
        std::fs::write(dir.join("bl"), "{\"fileName\":\"a/b.dat\"}\n").unwrap();
        assert!(
            read_blacklist(&dir.join("bl"))
                .unwrap()
                .unwrap()
                .contains("a/b.dat")
        );
    }

    /// V-2: the plan compares the blacklist against the **cleaned** manifest
    /// rel, so the reader must hand it cleaned entries too. A `./`- or
    /// `//`-spelled entry from the launcher is the same file; normalising only
    /// at the plan would make those spellings protect nothing (fail-open). An
    /// entry that cannot be a contained rel is a broken explicit
    /// configuration, not a line to drop silently: the error names it.
    #[test]
    fn blacklist_entries_are_cleaned_and_bad_ones_are_refused() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "blacklist_clean");
        std::fs::write(
            dir.join("bl"),
            "{\"fileName\":\"./game/foo.dat\"}\n\
             {\"fileName\":\"game//bar.dat\"}\n\
             {\"fileName\":\"game\\\\baz.dat\"}\n",
        )
        .unwrap();
        assert_eq!(
            read_blacklist(&dir.join("bl")).unwrap().unwrap(),
            HashSet::from([
                "game/foo.dat".to_string(),
                "game/bar.dat".to_string(),
                "game/baz.dat".to_string(),
            ])
        );

        std::fs::write(dir.join("bl"), "{\"fileName\":\"../outside.dat\"}\n").unwrap();
        let err = read_blacklist(&dir.join("bl")).expect_err("an escape must be refused");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("blacklist entry") && msg.contains("../outside.dat"),
            "the refusal names the entry: {msg}"
        );
    }

    /// R-6: absent is a documented default (`None`); an unreadable file is an
    /// error that names the file, never an empty set that silently changes
    /// what the run repairs or ignores. A directory at the path is the
    /// portable way to force something other than `NotFound`.
    #[test]
    fn unreadable_config_lists_are_errors_and_absent_ones_are_none() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "unreadable");
        for name in ["rc", "bl", "config.ini"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }

        let err = read_game_version(&dir).expect_err("a directory is not config.ini");
        assert!(format!("{err:#}").contains("config.ini"), "{err:#}");
        let err = read_ignore_categories(&dir.join("rc")).expect_err("a directory is not a list");
        assert!(format!("{err:#}").contains("rc"), "{err:#}");
        let err = read_blacklist(&dir.join("bl")).expect_err("a directory is not a list");
        assert!(format!("{err:#}").contains("bl"), "{err:#}");

        let empty = girpr_tempdir::TempDir::new("girpr_test_lists", "absent");
        assert!(read_game_version(&empty).unwrap().is_none());
        assert!(read_ignore_categories(&empty.join("rc")).unwrap().is_none());
        assert!(read_blacklist(&empty.join("bl")).unwrap().is_none());
    }

    /// A BOM is not whitespace: one leading BOM is stripped; a mixed file
    /// warns with the path and line number and keeps the well-formed entry.
    #[test]
    fn config_lists_strip_a_bom_and_warn_per_unparseable_line() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "bom_mixed");
        std::fs::write(
            dir.join("bl"),
            "\u{feff}{\"fileName\":\"a/b.dat\"}\n{\"fileName\":\"c/d",
        )
        .unwrap();

        let mut blacklist = HashSet::new();
        let logs = girpr_log::test_support::logs_of(|| {
            blacklist = read_blacklist(&dir.join("bl")).unwrap().unwrap();
        });
        assert_eq!(blacklist, HashSet::from(["a/b.dat".to_string()]));
        assert!(
            logs.contains("invalid entry in the blacklist list"),
            "the dropped line must be logged: {logs}"
        );
        assert!(logs.contains("line=2"), "the log names the line: {logs}");
        assert!(
            logs.contains(&dir.join("bl").display().to_string()),
            "the log names the file: {logs}"
        );

        std::fs::write(
            dir.join("rc"),
            "\u{feff}{\"category\":\"10302\",\"is_delete\":true}\n{\"category\":",
        )
        .unwrap();
        let mut ignore = HashSet::new();
        let logs = girpr_log::test_support::logs_of(|| {
            ignore = read_ignore_categories(&dir.join("rc")).unwrap().unwrap();
        });
        assert_eq!(ignore, HashSet::from(["10302".to_string()]));
        assert!(
            logs.contains("invalid entry in the ignore categories list") && logs.contains("line=2"),
            "the dropped line must be logged with its line: {logs}"
        );
    }

    /// E-1: a line that is valid JSON but whose entry field is missing or
    /// wrong-typed is a malformed entry, not a silent no-op. The two shapes
    /// from the review are pinned here; a mixed file keeps the well-formed
    /// entries and warns per bad line, and an all-malformed file is refused
    /// instead of reading as an empty selection.
    #[test]
    fn malformed_config_list_entries_are_refused_not_dropped() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "malformed_entries");

        // The first review shape: `{"fileName":123}` protects nothing. Alone
        // it is a refused file, naming the path, the line and the field.
        std::fs::write(dir.join("bl"), "{\"fileName\":123}\n").unwrap();
        let mut err = None;
        let logs = girpr_log::test_support::logs_of(|| {
            err = Some(read_blacklist(&dir.join("bl")).expect_err("no usable entry"));
        });
        let msg = format!("{:#}", err.expect("the probe ran"));
        assert!(
            msg.contains("blacklist")
                && msg.contains(&dir.join("bl").display().to_string())
                && msg.contains("line 1")
                && msg.contains("fileName"),
            "the refusal names the file, line and field: {msg}"
        );
        assert!(
            logs.contains("invalid entry in the blacklist list")
                && logs.contains("line=1")
                && logs.contains("a number"),
            "the malformed entry is warned with its line and type: {logs}"
        );

        // Mixed: the well-formed entry survives, the bad line is warned.
        std::fs::write(
            dir.join("bl"),
            "{\"fileName\":\"a/b.dat\"}\n{\"fileName\":null}\n",
        )
        .unwrap();
        let mut got = None;
        let logs = girpr_log::test_support::logs_of(|| {
            got = Some(read_blacklist(&dir.join("bl")).unwrap().unwrap());
        });
        assert_eq!(got.unwrap(), HashSet::from(["a/b.dat".to_string()]));
        assert!(
            logs.contains("invalid entry in the blacklist list")
                && logs.contains("line=2")
                && logs.contains("null"),
            "the bad line is warned, the good one kept: {logs}"
        );

        // The second review shape: `is_delete` as the string `"true"` is not
        // a boolean and must not silently ignore a category.
        std::fs::write(
            dir.join("rc"),
            "{\"category\":\"10302\",\"is_delete\":\"true\"}\n",
        )
        .unwrap();
        let mut err = None;
        let logs = girpr_log::test_support::logs_of(|| {
            err = Some(read_ignore_categories(&dir.join("rc")).expect_err("no usable entry"));
        });
        let msg = format!("{:#}", err.expect("the probe ran"));
        assert!(
            msg.contains("ignore categories")
                && msg.contains(&dir.join("rc").display().to_string())
                && msg.contains("line 1")
                && msg.contains("is_delete"),
            "the refusal names the file, line and field: {msg}"
        );
        assert!(
            logs.contains("invalid entry in the ignore categories list") && logs.contains("line=1"),
            "the malformed entry is warned with its line: {logs}"
        );

        // `is_delete: true` without a string `category` is malformed too.
        std::fs::write(dir.join("rc"), "{\"is_delete\":true}\n").unwrap();
        let err = read_ignore_categories(&dir.join("rc")).expect_err("missing category");
        assert!(
            format!("{err:#}").contains("category"),
            "the refusal names the missing field: {err:#}"
        );

        // A no-op entry (`is_delete` absent or false) stays a valid empty
        // selection, as does the entryless `{}`.
        std::fs::write(dir.join("rc"), "{\"category\":\"10302\"}\n{}\n").unwrap();
        assert!(
            read_ignore_categories(&dir.join("rc"))
                .unwrap()
                .unwrap()
                .is_empty()
        );

        // All-malformed: a parseable but wrong-typed line is refused even
        // though every line was valid JSON.
        std::fs::write(
            dir.join("bl"),
            "{\"fileName\":123}\n{\"FileName\":\"x/y.dat\"}\n",
        )
        .unwrap();
        let err = read_blacklist(&dir.join("bl")).expect_err("no usable entry");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("blacklist")
                && msg.contains(&dir.join("bl").display().to_string())
                && msg.contains("line 1"),
            "the refusal names the file and first bad line: {msg}"
        );
    }

    /// T-1: a list whose only text is unparseable is an error naming the path
    /// and line, not an empty set that silently disables the configuration.
    /// A valid but entryless `{}` and a blank file keep their old meaning.
    #[test]
    fn an_all_malformed_config_list_is_refused() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_lists", "all_malformed");
        std::fs::write(dir.join("rc"), "not json\n{\"category\":\n").unwrap();
        // Keep a subscriber installed while the warning callsite is hit: the
        // mixed-file test asserts the log, and tracing's callsite interest is
        // global, so a concurrent subjective hit from a thread without one
        // must not cache the callsite as disabled.
        let mut rc_err = None;
        girpr_log::test_support::logs_of(|| {
            rc_err = Some(read_ignore_categories(&dir.join("rc")).expect_err("no usable entry"));
        });
        let msg = format!("{:#}", rc_err.expect("the probe ran"));
        assert!(
            msg.contains("ignore categories")
                && msg.contains(&dir.join("rc").display().to_string())
                && msg.contains("line 1"),
            "the refusal names the file and first bad line: {msg}"
        );

        std::fs::write(dir.join("bl"), "{\"fileName\":\n").unwrap();
        let mut bl_err = None;
        girpr_log::test_support::logs_of(|| {
            bl_err = Some(read_blacklist(&dir.join("bl")).expect_err("no usable entry"));
        });
        let msg = format!("{:#}", bl_err.expect("the probe ran"));
        assert!(
            msg.contains("blacklist")
                && msg.contains(&dir.join("bl").display().to_string())
                && msg.contains("line 1"),
            "the refusal names the file and line: {msg}"
        );

        std::fs::write(dir.join("rc"), "{}\n\n").unwrap();
        assert!(
            read_ignore_categories(&dir.join("rc"))
                .unwrap()
                .unwrap()
                .is_empty(),
            "a valid but entryless line stays an empty selection"
        );
        std::fs::write(dir.join("rc"), "\u{feff}").unwrap();
        assert!(
            read_ignore_categories(&dir.join("rc"))
                .unwrap()
                .unwrap()
                .is_empty(),
            "a BOM-only file is blank after the BOM is stripped"
        );
        std::fs::write(dir.join("bl"), "").unwrap();
        assert!(read_blacklist(&dir.join("bl")).unwrap().unwrap().is_empty());
    }

    #[test]
    fn config_bump_forces_target_keys_preserves_rest_and_is_idempotent() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "bump_idempotent");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\ngame_version=4.0.0\nfps=120\nsdk_version=9.9.9\nchannel=5\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.starts_with("[General]\n"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.contains(&"game_version=5.1.0"));
        assert!(!lines.contains(&"game_version=4.0.0"));
        assert!(lines.contains(&"fps=120"));
        // Passthrough: an existing sdk_version is preserved, never clobbered.
        assert!(lines.contains(&"sdk_version=9.9.9"));
        // game_biz stays forced (deliberate Starward carryover).
        assert!(lines.contains(&"game_biz=hk4e_global"));
        assert!(lines.contains(&"channel=1"));
        assert!(lines.contains(&"sub_channel=0"));
        // `cps` is passthrough-never-created: a missing line stays missing.
        assert!(
            !lines
                .iter()
                .any(|l| l.to_ascii_lowercase().starts_with("cps=")),
            "no cps line is invented: {text}"
        );
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "5.1.0");
        // Keys within the section are sorted (Collapse SaveInner parity).
        let sorted = lines
            .iter()
            .filter(|l| l.contains('='))
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        let mut expected = sorted.clone();
        expected.sort_by_key(|a| a.to_ascii_lowercase());
        assert_eq!(sorted, expected, "{text}");
        // Rerun is byte-identical (no duplicate keys, stable order).
        let snapshot = text.clone();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text2 = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert_eq!(text2, snapshot, "rerun must be byte-identical");
        for key in [
            "game_version",
            "fps",
            "sdk_version",
            "sub_channel",
            "game_biz",
            "channel",
        ] {
            let count = text2
                .lines()
                .filter(|l| l.to_ascii_lowercase().starts_with(&format!("{key}=")))
                .count();
            assert_eq!(count, 1, "{key} must appear exactly once");
        }
    }

    /// Collapse parity: other `[sections]` survive in place (never flattened
    /// into `[General]`), duplicate sections merge, forced keys match
    /// case-insensitively, comments are dropped, passthrough keys
    /// (`uapc`/`wpf_version`/`predownload`/`plugin_*`) are preserved.
    #[test]
    fn config_bump_preserves_sections_and_merges_duplicates() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "sections");
        std::fs::write(
            dir.join("config.ini"),
            "; leading comment\n\
             [General]\n\
             game_version=4.0.0\n\
             FPS=120\n\
             Channel=5\n\
             uapc={\"x\":1}\n\
             wpf_version=1.2\n\
             predownload=a,b,c\n\
             plugin_sdk_version=9.0\n\
             # hash comment\n\
             \n\
             [Launcher]\n\
             log_level=3\n\
             ; inner comment\n\
             [launcher]\n\
             game_install_path=C:/games\n\
             [General]\n\
             cps=old\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        // Sections survive: [General] + [Launcher], nothing flattened.
        assert!(
            !text.contains("Launcher:"),
            "must not flatten sections:\n{text}"
        );
        assert!(
            !text.contains("comment"),
            "comments must be dropped:\n{text}"
        );
        assert_eq!(text.matches("[General]").count(), 1, "{text}");
        assert_eq!(text.matches("[Launcher]").count(), 1, "{text}");
        // Duplicate [launcher] merged into first-seen [Launcher].
        assert!(text.contains("log_level=3"), "{text}");
        assert!(text.contains("game_install_path=C:/games"), "{text}");
        // Forced keys (case-insensitive match, value forced).
        let lower = text.to_ascii_lowercase();
        assert!(lower.contains("\ngame_version=5.1.0\n"), "{text}");
        assert!(!lower.contains("game_version=4.0.0"), "{text}");
        assert!(lower.contains("\nchannel=1\n"), "{text}");
        assert!(!lower.contains("\nchannel=5\n"), "{text}");
        // `cps` is passthrough: an existing value survives a bump untouched,
        // whatever biz the bump is for.
        assert!(lower.contains("\ncps=old\n"), "{text}");
        assert!(!lower.contains("\ncps=hyp_hoyoverse\n"), "{text}");
        assert!(lower.contains("\nsub_channel=0\n"), "{text}");
        assert!(lower.contains("\ngame_biz=hk4e_global\n"), "{text}");
        // Passthrough keys untouched (incl. distinct-case FPS).
        assert!(lower.contains("\nfps=120\n"), "{text}");
        assert!(text.contains("uapc={\"x\":1}"), "{text}");
        assert!(lower.contains("\nwpf_version=1.2\n"), "{text}");
        assert!(lower.contains("\npredownload=a,b,c\n"), "{text}");
        assert!(lower.contains("\nplugin_sdk_version=9.0\n"), "{text}");
        // `sdk_version` is passthrough-never-created: missing stays missing
        // (`plugin_sdk_version` above is a different key and survives).
        assert!(!lower.contains("\nsdk_version="), "{text}");
        assert_eq!(read_game_version(&dir).unwrap().unwrap(), "5.1.0");
        // Rerun byte-identical.
        let snapshot = text.clone();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("config.ini")).unwrap(),
            snapshot
        );
    }

    /// Missing file is created; header-less keys land in `[General]`;
    /// neither `cps` nor `sdk_version` is created when missing.
    #[test]
    fn config_bump_creates_missing_and_handles_headerless() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "headerless");
        write_config_ini(&dir, "5.1.0", "hk4e_cn", ("1", "1")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.starts_with("[General]\n"), "{text}");
        assert!(text.contains("game_version=5.1.0"), "{text}");
        assert!(!text.contains("cps="), "{text}");
        assert!(text.contains("game_biz=hk4e_cn"), "{text}");
        assert!(!text.contains("sdk_version="), "{text}");

        std::fs::write(dir.join("config.ini"), "fps=60\ngame_version=1.0.0\n").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_cn", ("1", "1")).unwrap();
        let text2 = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text2.contains("fps=60"), "{text2}");
        assert!(text2.contains("game_version=5.1.0"), "{text2}");
        assert_eq!(text2.matches("[General]").count(), 1, "{text2}");
    }

    /// Passthrough keys that are already there survive a bump as parsed,
    /// including a custom `cps=` value and an existing empty `sdk_version=`.
    #[test]
    fn config_bump_preserves_an_existing_cps_and_an_empty_sdk_version() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "cps_sdk_passthrough");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\ngame_version=4.0.0\ncps=custom-cps\nsdk_version=\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("cps=custom-cps\n"), "{text}");
        assert!(text.contains("sdk_version=\n"), "{text}");
        assert!(text.contains("game_version=5.1.0"), "{text}");
    }

    /// `rust-ini`'s default escape mode would eat backslashes in a Windows
    /// path (`C:\games` becomes `C:games`), and its writer would render
    /// non-ASCII as `\x…`. The loader must keep values verbatim so a bump
    /// leaves a launcher-written path and a non-ASCII value untouched.
    #[test]
    fn config_bump_keeps_backslashes_and_non_ascii_verbatim() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "verbatim_values");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\n\
             game_install_path=C:\\games\\Genshin\n\
             game_version=1.0.0\n\
             remark=café\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(
            text.contains("game_install_path=C:\\games\\Genshin"),
            "{text}"
        );
        assert!(text.contains("remark=café"), "{text}");
        assert!(text.contains("game_version=5.1.0"), "{text}");
    }

    /// The writer updates an existing install: an absent `config.ini` inside an
    /// existing game dir is the fresh-install input and is created, but an
    /// absent game dir is an error and must not be created by the shared atomic
    /// writer's parent creation.
    #[test]
    fn config_bump_requires_an_existing_game_dir() {
        let root = girpr_tempdir::TempDir::new("girpr_test_cfg", "missing_game_dir");
        let missing = root.join("not-installed");
        let err = write_config_ini(&missing, "5.1.0", "hk4e_cn", ("1", "1"))
            .expect_err("a missing game dir must be reported, not created");
        assert!(
            format!("{err:#}").contains("does not exist"),
            "the refusal names the missing game dir: {err:#}"
        );
        assert!(!missing.exists(), "the writer must not create the game dir");
    }

    /// An inspection failure other than `NotFound`/`NotADirectory` is returned
    /// to the caller rather than being discarded in favour of a missing-path
    /// answer, and the `NotFound` caller surfaces it with the path's name and
    /// the I/O error's kind intact so a caller can still tell a permission
    /// failure from a malformed path. An embedded NUL makes `symlink_metadata`
    /// fail with `InvalidInput` on every supported platform, so the failure
    /// comes from the real syscall boundary. A NUL read fails with
    /// `InvalidInput` before `write_config_ini` reaches that arm, so the
    /// private helpers are driven directly here: there is no call-site path
    /// that can reach it with an unreadable path. The context below is applied
    /// exactly as the caller applies it.
    #[test]
    fn a_failed_game_dir_inspection_keeps_its_kind_and_names_the_path() {
        let game_dir = Path::new("uninspected\0game-dir");
        let inspection = game_dir_refusal(game_dir).expect_err("a NUL path cannot be inspected");
        assert_eq!(
            inspection.kind(),
            std::io::ErrorKind::InvalidInput,
            "inspection errors are not reported as missing: {inspection}"
        );

        let err = inspect_game_dir_error(game_dir, inspection);
        let msg = format!("{err:#}");
        assert!(
            msg.contains("inspect game dir uninspected"),
            "the call site names the path: {msg}"
        );
        let io = err
            .downcast_ref::<std::io::Error>()
            .expect("the inspection error survives the context");
        assert_eq!(io.kind(), std::io::ErrorKind::InvalidInput, "{err:#}");
    }

    /// A path that exists as a file is a different mistake from a missing
    /// game dir, and the refusal says which one happened; it still does not
    /// touch the path.
    #[test]
    fn config_bump_refuses_a_game_path_that_is_not_a_directory() {
        let root = girpr_tempdir::TempDir::new("girpr_test_cfg", "game_path_is_file");
        let path = root.join("not-a-dir");
        std::fs::write(&path, b"not a game dir").unwrap();

        let err = write_config_ini(&path, "5.1.0", "hk4e_cn", ("1", "1"))
            .expect_err("a non-directory game path must be reported, not written through");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("is not a directory") && msg.contains("not-a-dir"),
            "the refusal names the real condition: {msg}"
        );
        assert!(
            !msg.contains("does not exist"),
            "a present path must not be reported as missing: {msg}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"not a game dir",
            "the writer must not replace the path it refused"
        );
    }

    /// A game path that is a symlink to a missing target exists as a link but
    /// not as a directory. `Path::exists()` follows the link and would call it
    /// missing; the refusal must name the dangling link instead. Symlink
    /// creation needs a privilege or developer mode on Windows, so the test
    /// skips where the link cannot be made. A host that provably refuses the
    /// symlink cannot confirm the refusal here, so that case is skipped rather
    /// than failed unless `GIRPR_TEST_REQUIRE_SYMLINK` is present.
    #[test]
    fn config_bump_refuses_a_dangling_symlink_game_dir() {
        let root = girpr_tempdir::TempDir::new("girpr_test_cfg", "dangling_game_dir");
        let target = root.join("missing-target");
        let link = root.join("dangling-game-dir");
        let mut cleanup = LinkGuard::new(&link);
        if let Err(e) = try_symlink_dir(&target, &link) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            symlink_fixture_decision(e, require_symlink(), FixtureRefusal::Host);
            return;
        }

        let err = write_config_ini(&link, "5.1.0", "hk4e_cn", ("1", "1"))
            .expect_err("a dangling symlink must be reported, not written through");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("dangling symlink") && msg.contains("dangling-game-dir"),
            "the refusal names the dangling link: {msg}"
        );
        assert!(
            !msg.contains("does not exist"),
            "an existing link must not be reported as missing: {msg}"
        );
        assert!(
            !target.exists(),
            "the writer must not create the symlink target"
        );
        cleanup.remove().expect("the symlink is removable");
    }

    /// A directory junction whose target does not exist is a name-surrogate
    /// reparse point, so `FileType::is_symlink` reports it as a link and the
    /// refusal must name the dangling link instead of "does not exist".
    /// Junctions need no privilege, so only a proven host refusal (an
    /// unsupported platform or the known privilege denial) skips; any other
    /// failure is a broken test environment and must fail loudly. A host that
    /// provably refuses the junction cannot confirm the refusal here, so that
    /// case is skipped rather than failed unless `GIRPR_TEST_REQUIRE_JUNCTION`
    /// is present.
    #[cfg(windows)]
    #[test]
    fn config_bump_refuses_a_dangling_junction_game_dir() {
        let root = girpr_tempdir::TempDir::new("girpr_test_cfg", "dangling_junction");
        let target = root.join("never-created-target");
        let link = root.join("dangling-game-dir");
        let mut cleanup = LinkGuard::new(&link);
        if let Err(e) = try_junction_dir(&target, &link) {
            // The shared decision: a proven host refusal skips the case, and
            // every other failure fails it loudly.
            junction_fixture_decision(e, require_junction(), FixtureRefusal::Host);
            return;
        }

        let err = write_config_ini(&link, "5.1.0", "hk4e_cn", ("1", "1"))
            .expect_err("a dangling junction must be reported, not written through");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("dangling symlink") && msg.contains("dangling-game-dir"),
            "the refusal names the dangling link: {msg}"
        );
        assert!(
            !msg.contains("does not exist"),
            "an existing junction must not be reported as missing: {msg}"
        );
        assert!(
            !target.exists(),
            "the writer must not create the junction target"
        );
        cleanup.remove().expect("the junction is removable");
    }

    /// Removes a link or junction — never its target — when the guard leaves
    /// scope, so a failed assertion does not leave a dangling reparse point for
    /// the temp-dir cleanup to walk.
    ///
    /// Armed before the link is created: a creation that fails partway leaves
    /// nothing behind, and a host that skips the case is cleaned too.
    struct LinkGuard<'a> {
        link: &'a Path,
        armed: bool,
    }

    impl<'a> LinkGuard<'a> {
        fn new(link: &'a Path) -> Self {
            Self { link, armed: true }
        }

        /// Remove the link now and report a failure. `Drop` stays armed until
        /// the removal succeeds, so a failed success-path removal is retried
        /// there instead of leaving the link behind; a successful removal is
        /// not repeated.
        fn remove(&mut self) -> std::io::Result<()> {
            let result = remove_link(self.link);
            if result.is_ok() {
                self.armed = false;
            }
            result
        }
    }

    impl Drop for LinkGuard<'_> {
        fn drop(&mut self) {
            if self.armed {
                // Best effort: this is the failure path, and a cleanup error
                // must not replace the test's own panic.
                let _ = remove_link(self.link);
            }
        }
    }

    /// Remove the link itself, never its target. On Windows both a directory
    /// symlink and a junction are removed with `remove_dir`; elsewhere the link
    /// is removed with `remove_file`, which also covers a link to a directory.
    fn remove_link(link: &Path) -> std::io::Result<()> {
        match std::fs::symlink_metadata(link) {
            Ok(_) => remove_link_at(link),
            // The creation may have failed before anything was left.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    #[cfg(windows)]
    fn remove_link_at(link: &Path) -> std::io::Result<()> {
        std::fs::remove_dir(link)
    }

    #[cfg(not(windows))]
    fn remove_link_at(link: &Path) -> std::io::Result<()> {
        std::fs::remove_file(link)
    }

    /// A parent that cannot be traversed is a permission failure, not a
    /// missing or non-directory game dir: the refusal must not relabel it.
    /// Hosts that ignore the mode (root, some containers) cannot exercise the
    /// denial, so the test skips there.
    #[cfg(unix)]
    #[test]
    fn config_bump_surfaces_a_parent_permission_error_unchanged() {
        use std::os::unix::fs::PermissionsExt;

        let root = girpr_tempdir::TempDir::new("girpr_test_cfg", "parent_permission");
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let game = locked.join("game");
        // The denial must be observable before the test can exercise it: a
        // host that ignores the mode (root, some containers) can still read
        // the directory, and then the game dir is merely missing rather than
        // unreachable.
        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }

        let err = write_config_ini(&game, "5.1.0", "hk4e_cn", ("1", "1"))
            .expect_err("an unreachable game dir must not be treated as a fresh install");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();

        let io = err
            .downcast_ref::<std::io::Error>()
            .expect("the permission failure keeps its I/O error");
        assert_eq!(io.kind(), std::io::ErrorKind::PermissionDenied, "{err:#}");
        assert!(
            !format!("{err:#}").contains("is not a directory"),
            "a permission failure must not be relabelled: {err:#}"
        );
    }

    /// An accepted config write and a failed one both leave no temp behind:
    /// the crate owns the temp name and removes it on either outcome.
    #[test]
    fn config_writes_leave_no_temp() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "no_temp_sibling");
        let path = dir.join("config.ini");

        write_config_ini(&dir, "5.1.0", "hk4e_cn", ("1", "1")).unwrap();
        assert!(path.is_file(), "the accepted write publishes config.ini");
        assert_eq!(
            entries(&dir),
            ["config.ini"],
            "an accepted write leaves no temp behind"
        );

        // A directory at the target makes the publish fail after the temp was
        // written; the crate removes the temp when the publish fails.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let err = publish_ini(&path, b"[General]\n").unwrap_err();
        assert!(format!("{err:#}").contains("publish"), "{err:#}");
        assert!(
            path.is_dir(),
            "the failed publish leaves the target untouched"
        );
        assert_eq!(
            entries(&dir),
            ["config.ini"],
            "a failed publish leaves no temp behind"
        );
    }

    /// Both readers take the first `=`. `parse_ini` keeps its raw key/value
    /// shape (key trimmed at the end only, value trimmed and unquoted, an
    /// empty value allowed), while the version scan stays anchored.
    #[test]
    fn readers_split_on_the_first_equals() {
        let sections = collect_sections(
            &parse_ini(
                "k e y= raw = value \n\
                 empty=\n\
                 quoted=  \"a=b\"  \n\
                 =value\n\
                    =value\n\
                 spaced   =1\n",
            )
            .unwrap(),
        );
        assert_eq!(sections.len(), 1, "header-less keys land in [General]");
        let general = &sections[0];
        assert_eq!(general.name, "General");
        let keys: Vec<(&str, &str)> = general
            .keys
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                ("k e y", "raw = value"),
                ("empty", ""),
                ("quoted", "a=b"),
                ("spaced", "1"),
            ],
            "keys split at the first '=', only end-trimmed; a leading '=' is not a key"
        );

        for (line, expected) in [
            ("game_version=1=2=3", Some("1=2=3")),
            ("game_version==x", Some("=x")),
            (" game_version=1.0.0", None),
            ("game_version_extra=1.0.0", None),
            ("game_version=   ", None),
        ] {
            assert_eq!(
                game_version_line(line).as_deref(),
                expected,
                "line {line:?}"
            );
        }
    }

    /// The extracted parse / merge / render steps keep the documented section
    /// and key rules: header-less keys go to `[General]`, duplicate sections
    /// merge case-insensitively into the first spelling, comments and blank
    /// lines drop, forced keys are created with their canonical spelling,
    /// `cps` / `sdk_version` are not created, and keys sort per section.
    #[test]
    fn parse_merge_and_render_pin_the_section_rules() {
        let mut sections = collect_sections(
            &parse_ini(
                "; leading comment\n\
                 fps=60\n\
                 [Launcher]\n\
                 log_level=3\n\
                 [launcher]\n\
                 game_install_path=C:/g\n\
                 [General]\n\
                 FPS=120\n\
                 channel=5\n",
            )
            .unwrap(),
        );
        merge_ini(&mut sections, "5.1.0", "hk4e_global", ("1", "0"));
        let text = render_ini(&mut sections);
        assert_eq!(
            text,
            "[General]\n\
             channel=1\n\
             fps=120\n\
             game_biz=hk4e_global\n\
             game_version=5.1.0\n\
             sub_channel=0\n\
             \n\
             [Launcher]\n\
             game_install_path=C:/g\n\
             log_level=3\n\
             \n"
        );
        assert!(
            !text.contains("[launcher]"),
            "the duplicate section merges into the first-seen spelling: {text}"
        );
    }

    /// `rust-ini` keeps every parsed occurrence of a key (its `get` returns
    /// the *first*), so the policy layer must collapse duplicates last-wins
    /// like the launcher's case-insensitive indexer — including across
    /// duplicate sections and differing key case.
    #[test]
    fn duplicate_keys_collapse_last_wins_across_sections() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "duplicate_keys");
        std::fs::write(
            dir.join("config.ini"),
            "[Launcher]\nFps=100\n[launcher]\nfps=130\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert_eq!(
            text.to_ascii_lowercase().matches("fps=").count(),
            1,
            "{text}"
        );
        assert!(
            text.contains("Fps=130"),
            "the last value wins and the first-seen key spelling is kept: {text}"
        );
    }

    /// Only whole-line comments are dropped: a `;` or `#` after a value is
    /// value text and survives a bump verbatim, JSON payload included.
    #[test]
    fn config_bump_keeps_inline_comment_text_in_values() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "inline_comment_values");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\n\
             a=value ; comment\n\
             b=value;comment\n\
             c=value # comment\n\
             semi={\"x\":1;\"y\":2}\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        for line in [
            "a=value ; comment",
            "b=value;comment",
            "c=value # comment",
            "semi={\"x\":1;\"y\":2}",
        ] {
            assert!(text.contains(line), "missing {line:?}: {text}");
        }
    }

    /// A value wrapped in quotes (either kind) is stored without the
    /// wrapping quotes and with the inside verbatim — padding, separators
    /// and backslashes included; text after the closing quote is appended
    /// to the unquoted inside.
    #[test]
    fn config_bump_unquotes_values_and_keeps_the_inside_verbatim() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "quoted_values");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\n\
             path=\"C:\\games\\Genshin\"\n\
             remark='hello world'\n\
             spaced=\"  padded  \"\n\
             semi=\"x;y#z\"\n\
             partial=\"x\"extra\n\
             empty=\"\"\n\
             single=''\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("path=C:\\games\\Genshin\n"), "{text}");
        assert!(text.contains("remark=hello world\n"), "{text}");
        assert!(text.contains("spaced=  padded  \n"), "{text}");
        assert!(text.contains("semi=x;y#z\n"), "{text}");
        assert!(text.contains("partial=xextra\n"), "{text}");
        assert!(text.contains("empty=\n"), "{text}");
        assert!(text.contains("single=\n"), "{text}");
    }

    /// Section names are trimmed, so spaced spellings of `[General]` are
    /// the one section, merged in file order.
    #[test]
    fn config_bump_trims_section_names_and_merges_spaced_spellings() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "spaced_sections");
        std::fs::write(
            dir.join("config.ini"),
            "[ General ]\na=1\n[General ]\nb=2\n[General]\nc=3\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert_eq!(text.matches("[General]").count(), 1, "{text}");
        for line in ["a=1", "b=2", "c=3"] {
            assert!(text.contains(line), "{text}");
        }
        assert!(!text.contains("[ General"), "{text}");
    }

    /// An empty `[]` header is dropped (its keys are header-less), while a
    /// blank-named `[ ]` header survives as the empty-name section.
    #[test]
    fn config_bump_drops_an_empty_bracket_header_but_keeps_a_blank_named_one() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "empty_section_header");
        std::fs::write(dir.join("config.ini"), "[]\nx=1\n[General]\ny=2\n").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert_eq!(text.matches("[General]").count(), 1, "{text}");
        assert!(
            text.find("[General]").unwrap() < text.find("x=1").unwrap(),
            "x under the dropped header is a [General] key: {text}"
        );

        std::fs::write(dir.join("config.ini"), "[ ]\na=1\n[General]\nb=2\n").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("[]\na=1\n"), "{text}");
    }

    /// Keys are trimmed at both ends, however they were indented.
    #[test]
    fn config_bump_trims_keys_at_both_ends() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "key_trim");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\n  indented_key  =  value  \n\t tabbed_key\t=\tv\t\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("indented_key=value\n"), "{text}");
        assert!(text.contains("tabbed_key=v\n"), "{text}");
    }

    /// A line whose only separator is `:` never reaches the loader, but on
    /// a kept line a `:` before the first `=` is the separator, so `a:b=c`
    /// is the key `a` with value `b=c`; a `:` after the `=` stays a value.
    #[test]
    fn config_bump_splits_at_a_colon_that_precedes_the_equals() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "colon_separator");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\nkey:value\na:b=c\nurl=http://x?a=b\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("a=b=c\n"), "{text}");
        assert!(text.contains("url=http://x?a=b\n"), "{text}");
        assert!(!text.contains("key:value"), "{text}");
        assert!(!text.contains("\nkey="), "{text}");
    }

    /// A value ending in a single backslash keeps that backslash verbatim
    /// and does not swallow the next kept line into the value: the next key
    /// stays its own line. A doubled backslash at end of line already kept
    /// both characters and stays that way, and a lone trailing backslash at
    /// end of file is still dropped.
    #[test]
    fn config_bump_keeps_a_value_ending_in_a_single_backslash_intact() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "backslash_continuation");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\npath=C:\\games\\\nkey=v\nother=1\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("path=C:\\games\\\n"), "{text}");
        assert!(text.contains("\nkey=v\n"), "{text}");
        assert!(text.contains("other=1\n"), "{text}");

        // An odd trailing count above one behaves the same way: the paired
        // backslashes stay paired, the unpaired final one is kept verbatim,
        // and the next key is intact.
        std::fs::write(dir.join("config.ini"), "[General]\na=one\\\\\\\nb=two\n").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("a=one\\\\\\\n"), "{text}");
        assert!(text.contains("b=two\n"), "{text}");

        // Lines the pre-pass drops between the value and the next key do not
        // change that: the next kept line is the one that stays intact.
        std::fs::write(
            dir.join("config.ini"),
            "[General]\npath=C:\\games\\\n; a note\n\nkey=v\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("path=C:\\games\\\n"), "{text}");
        assert!(text.contains("\nkey=v\n"), "{text}");

        // CRLF endings are the same case: the rewrite is LF and the value
        // keeps its single trailing backslash.
        std::fs::write(
            dir.join("config.ini"),
            "[General]\r\npath=C:\\games\\\r\nkey=v\r\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("path=C:\\games\\\n"), "{text}");
        assert!(text.contains("\nkey=v\n"), "{text}");
        assert!(!text.contains('\r'), "{text}");

        std::fs::write(dir.join("config.ini"), "[General]\na=one\\\\\nb=two\n").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("a=one\\\\\n"), "{text}");
        assert!(text.contains("b=two\n"), "{text}");

        std::fs::write(dir.join("config.ini"), "[General]\na=one\\").unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("a=one\n"), "{text}");
        assert!(!text.contains("a=one\\"), "{text}");
    }

    /// The line a trailing backslash would swallow can be a section header:
    /// the header still opens its section and its key stays under it.
    #[test]
    fn config_bump_keeps_a_trailing_backslash_from_swallowing_a_section_header() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "backslash_section_header");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\npath=C:\\games\\\n[Launcher]\nlog_level=3\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("path=C:\\games\\\n"), "{text}");
        assert_eq!(text.matches("[Launcher]").count(), 1, "{text}");
        let launcher_at = text.find("[Launcher]").unwrap();
        let log_at = text.find("log_level=3").unwrap();
        assert!(
            log_at > launcher_at,
            "log_level stays in [Launcher], after its header: {text}"
        );
    }

    /// CR-only and CRLF line endings both parse; the rewrite is LF.
    #[test]
    fn config_bump_reads_cr_and_crlf_line_endings() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "cr_line_endings");
        std::fs::write(
            dir.join("config.ini"),
            "[General]\rgame_version=1.0.0\rfps=120\r",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("fps=120\n"), "{text}");
        assert!(text.contains("game_version=5.1.0\n"), "{text}");
        assert!(!text.contains('\r'), "{text}");

        std::fs::write(
            dir.join("config.ini"),
            "[General]\r\ngame_version=1.0.0\r\nfps=60\r\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert!(text.contains("fps=60\n"), "{text}");
        assert!(!text.contains('\r'), "{text}");
    }

    /// Section and key identity folds case beyond ASCII in the loader's
    /// storage: `CAFÉ`/`café` sections merge and keys collapse last-wins
    /// keeping the first-seen spelling, `I`/`i` collapse, while the
    /// Turkish dotted and dotless letters stay distinct keys.
    #[test]
    fn config_bump_merges_non_ascii_case_variants() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "nonascii_case_merge");
        std::fs::write(
            dir.join("config.ini"),
            "[CAFÉ]\na=1\n[café]\nb=2\n[General]\n\
             CAFÉ=first\ncafé=second\nI=first\n\u{130}=keep-dotted\n\
             \u{131}=keep-dotless\ni=second\n",
        )
        .unwrap();
        write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0")).unwrap();
        let text = std::fs::read_to_string(dir.join("config.ini")).unwrap();
        assert_eq!(text.matches("[CAFÉ]").count(), 1, "{text}");
        let section = text.find("[CAFÉ]").unwrap();
        assert!(section < text.find("a=1").unwrap(), "{text}");
        assert!(
            text.find("a=1").unwrap() < text.find("b=2").unwrap(),
            "{text}"
        );
        assert!(text.contains("CAFÉ=second\n"), "{text}");
        assert_eq!(text.matches("CAFÉ=").count(), 1, "{text}");
        assert!(!text.contains("café="), "{text}");
        assert!(text.contains("I=second\n"), "{text}");
        assert!(text.contains("\u{130}=keep-dotted\n"), "{text}");
        assert!(text.contains("\u{131}=keep-dotless\n"), "{text}");
    }

    /// Loader refusals name the position in the kept stream (the lines the
    /// pre-pass passes on, not the file's lines) and keep their wording; a
    /// refused bump leaves the file untouched.
    #[test]
    fn config_bump_surfaces_loader_errors_at_their_kept_stream_position() {
        let dir = girpr_tempdir::TempDir::new("girpr_test_cfg", "ini_loader_errors");
        let input = "; comment\n\n# hash\n[General]\n[a]=1\n";
        std::fs::write(dir.join("config.ini"), input).unwrap();
        let err = write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0"))
            .expect_err("a bracketed key line is refused");
        assert!(
            format!("{err:#}").contains("parse config.ini: 2:5 missing key"),
            "{err:#}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config.ini")).unwrap(),
            input
        );

        std::fs::write(dir.join("config.ini"), "[General]\na=\"\n").unwrap();
        let err = write_config_ini(&dir, "5.1.0", "hk4e_global", ("1", "0"))
            .expect_err("a lone opening quote at end of file is refused");
        let quote = '"';
        assert!(
            format!("{err:#}").contains(&format!(
                "parse config.ini: 3:1 expecting \"[Some('{quote}')]\" but found EOF."
            )),
            "{err:#}"
        );
    }
}
