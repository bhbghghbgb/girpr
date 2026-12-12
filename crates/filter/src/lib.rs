//! The `--include` / `--exclude` glob-filtering rules shared by girpr and
//! girsync.
//!
//! Both programs filter `/`-separated paths with [`globset`] under the same
//! matching rules: `*` crosses `/`, and a leading dot is not special. They
//! differ in only two places, both kept as arguments here rather than guessed
//! at:
//!
//! - the case mode — girpr hardcodes case-insensitive, girsync takes it from
//!   its run-wide `--case-sensitive` setting;
//! - what `\` means in a user-written glob — girpr treats it as a path
//!   separator (normalizing to `/`), girsync leaves it to globset as an escape.
//!
//! This crate owns those rules so the two filters cannot drift. Each filter
//! keeps only its own policy on top: girpr's `PathScope` and girsync's
//! subtree rule, `Filter` and `ExcludeMemo`. Compile-time case mode is a
//! globset constraint, so a [`Compiled`] holds a matcher for each mode and the
//! caller selects one when it asks a question.

pub use globset;

use anyhow::{Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::borrow::Cow;
use std::fmt;

/// How a `\` in a user-written glob is interpreted.
#[derive(Clone, Copy, Debug)]
pub enum Backslash {
    /// A path separator: normalize `\` to `/` before compiling (girpr).
    Separator,
    /// A glob escape: leave the string for globset to consume (girsync).
    Escape,
}

/// One user-written glob, compiled into globset matchers.
///
/// globset fixes the case mode when it builds a matcher, while the case mode
/// here is a run-wide setting that girsync can change after compilation. A
/// `Compiled` therefore keeps both modes, and two questions per mode:
///
/// - `direct` matches the path itself (girpr's includes, girsync's includes);
/// - `subtree` matches the path itself or one of its ancestor directories,
///   implemented by adding `glob/**` alongside `glob` — no prefix walker.
#[derive(Clone)]
pub struct Compiled {
    written: String,
    direct: [GlobSet; 2],
    subtree: [GlobSet; 2],
}

impl fmt::Debug for Compiled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Compiled").field(&self.written).finish()
    }
}

impl Compiled {
    /// The glob exactly as the user wrote it, for diagnostics.
    pub fn written(&self) -> &str {
        &self.written
    }

    /// True when the glob matches `rel` itself.
    pub fn matches(&self, rel: &str, case_sensitive: bool) -> bool {
        self.direct[usize::from(case_sensitive)].is_match(rel)
    }

    /// True when the glob matches `rel` itself or an ancestor directory.
    pub fn matches_or_ancestor(&self, rel: &str, case_sensitive: bool) -> bool {
        self.subtree[usize::from(case_sensitive)].is_match(rel)
    }
}

/// Compile glob strings, naming the offending pattern on failure.
///
/// `backslash` selects whether `\` is normalized to `/` first. The error
/// always quotes the string as the user wrote it.
///
/// Patterns are matched against canonical relative paths (`/`-separated, no
/// leading separator, no `.` or empty components, no trailing separator),
/// so spellings that can never match one are dealt with here rather than
/// failing open — which is what a mistyped exclude does. Empty and `.`
/// components are dropped, so `./game/*.dat`, `/game/*.dat` and
/// `game//*.dat` mean what they look like they mean. A pattern that is
/// empty once those components are dropped is refused, and so is a pattern
/// ending in `/`: the trailing spelling is ambiguous between the directory
/// itself and everything under it, and the callers document that
/// distinction (`game` hides the directory, `game/**` its contents), so the
/// refusal names both spellings. The one trailing-separator spelling kept
/// is a pattern made only of `**` components: it matches everything today
/// and the stripped spelling matches everything too.
///
/// A `..` component is refused instead of dropped: no canonical relative
/// path has one, and resolving it against the components before it is path
/// arithmetic, not glob matching. The same refusal applies inside a
/// `{...}` alternate, and so does a standalone empty or `.` component
/// there: `{./a,b}` and `{a//b,c}` name alternates the matcher could only
/// ever match against a non-canonical string, so the whole pattern is
/// refused rather than silently narrowed to its surviving alternates. An
/// alternate whose first or last component merges into the surrounding
/// text is not standalone — `x{./a,b}` names `x./a` — and keeps matching.
///
/// Only separators outside `[...]` and `{...}` separate components, so a
/// `/` or `.` inside a character class is a class member and the class is
/// preserved exactly as written (`x[a/./b]z` still matches `x.z`); the
/// contents of a class or a brace group are never rewritten. The one
/// class judged by what it matches is a class matching only `.` (`[.]`,
/// `[..]`): as a whole component it is the `.` component those rules
/// name — dropped at the top level, refused inside a brace alternate —
/// while embedded in other text (`x[.]z`) it is preserved like any
/// other class.
pub fn compile(list: &[String], backslash: Backslash) -> Result<Vec<Compiled>> {
    let escape = matches!(backslash, Backslash::Escape);
    list.iter()
        .map(|s| {
            let separated: Cow<'_, str> = match backslash {
                Backslash::Separator => Cow::Owned(girpr_fs_names::forward_slash(s, true)),
                Backslash::Escape => Cow::Borrowed(s.as_str()),
            };
            let normalized = normalize_pattern(&separated, s, escape)?;
            let build = |case_sensitive: bool, subtree: bool| -> Result<GlobSet> {
                let mut builder = GlobSetBuilder::new();
                let globs = if subtree {
                    vec![normalized.clone(), format!("{normalized}/**")]
                } else {
                    vec![normalized.clone()]
                };
                for glob in globs {
                    let built = GlobBuilder::new(&glob)
                        .case_insensitive(!case_sensitive)
                        .literal_separator(false)
                        .backslash_escape(escape)
                        .build()
                        .with_context(|| format!("bad glob '{s}'"))?;
                    builder.add(built);
                }
                builder.build().with_context(|| format!("bad glob '{s}'"))
            };
            Ok(Compiled {
                written: s.clone(),
                direct: [build(false, false)?, build(true, false)?],
                subtree: [build(false, true)?, build(true, true)?],
            })
        })
        .collect()
}

/// Reduce one separator-normalized pattern to the canonical spelling the
/// matcher sees, or refuse it. `written` is the pattern as the user wrote
/// it, and is what every refusal names.
///
/// Splitting is construct-aware: only a separator outside every `[...]`
/// class and `{...}` group separates components here, so the contents of a
/// class or a group pass through exactly as written. In particular a `/`
/// or `.` inside `[...]` is a class member, not a component: `[a/./b]` is
/// one component and is kept whole, never rewritten to `[a/b]`. Outside
/// those constructs empty and `.` components are dropped; a standalone
/// `..` component is refused (see [`validate_brace_alternates`] for the
/// same check inside a group).
fn normalize_pattern(pattern: &str, written: &str, escape: bool) -> Result<String> {
    validate_brace_alternates(pattern, escape, Boundary::Edge, Boundary::Edge, written, 0)?;
    let (components, trailing) = split_components(pattern, escape);
    for component in &components {
        if literal_text(component, escape).as_deref() == Some("..") {
            anyhow::bail!(
                "bad glob '{written}': a '..' component can never match a \
                 relative path"
            );
        }
    }
    let kept: Vec<&str> = components
        .iter()
        .filter(|component| {
            !matches!(
                literal_text(component, escape).as_deref(),
                Some("") | Some(".")
            )
        })
        .map(String::as_str)
        .collect();
    if kept.is_empty() {
        anyhow::bail!(
            "bad glob '{written}': matches nothing (nothing is left once leading \
             separators and '.' components are removed)"
        );
    }
    let joined = kept.join("/");
    if trailing && !kept.iter().all(|component| *component == "**") {
        let hint = if joined.ends_with("**") {
            format!("write '{joined}' instead")
        } else {
            format!(
                "write '{joined}' for the directory itself or '{joined}/**' for \
                 everything under it"
            )
        };
        anyhow::bail!(
            "bad glob '{written}': a trailing '/' matches neither the directory \
             nor everything under it; {hint}"
        );
    }
    Ok(joined)
}

/// What sits next to a fragment in the string it expands into: the edge of
/// the pattern, a `/` separator, or other text a first/last component
/// would merge into.
#[derive(Clone, Copy, PartialEq)]
enum Boundary {
    Edge,
    Slash,
    Other,
}

fn byte_at(chars: &[(usize, char)], text_len: usize, index: usize) -> usize {
    chars.get(index).map_or(text_len, |(byte, _)| *byte)
}

/// The index just past the `]` closing the class that starts at `start`
/// (the `[`), or the end of the pattern when it never closes — globset
/// reports that, so scanning simply stops there. A `]` right after `[`
/// (optionally after the `!`/`^` negation) is a member, not the close, and
/// in escape mode `\x` never closes or opens anything. A POSIX class
/// inside the class (`[:alpha:]`, optionally negated as `[:^alpha:]`) is
/// skipped whole: its `]` does not close the outer class, so a `/` or `.`
/// after it is still a class member, not a component boundary.
fn class_end(chars: &[(usize, char)], start: usize, escape: bool) -> usize {
    let mut i = start + 1;
    if i < chars.len() && matches!(chars[i].1, '!' | '^') {
        i += 1;
    }
    if i < chars.len() && chars[i].1 == ']' {
        i += 1;
    }
    while i < chars.len() {
        match chars[i].1 {
            '\\' if escape => i += 2,
            '[' => {
                i = posix_end(chars, i).unwrap_or(i + 1);
            }
            ']' => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

/// If a POSIX class (`[:name:]` or `[:^name:]`, the name a run of ASCII
/// letters) starts at `start` (its inner `[`), the index just past its
/// closing `:]`; `None` otherwise, so an ordinary `[` member is scanned
/// one character at a time as globset reads it.
fn posix_end(chars: &[(usize, char)], start: usize) -> Option<usize> {
    let mut i = start + 1;
    if chars.get(i).is_some_and(|(_, c)| *c == '^') {
        i += 1;
    }
    if !chars.get(i).is_some_and(|(_, c)| *c == ':') {
        return None;
    }
    i += 1;
    let name_start = i;
    while chars.get(i).is_some_and(|(_, c)| c.is_ascii_alphabetic()) {
        i += 1;
    }
    if i == name_start {
        return None;
    }
    if chars.get(i).is_some_and(|(_, c)| *c == ':')
        && chars.get(i + 1).is_some_and(|(_, c)| *c == ']')
    {
        Some(i + 2)
    } else {
        None
    }
}

/// The group that starts at `start` (the `{`): the index just past its
/// closing `}`, and the char ranges of its alternates. `None` when the
/// group never closes — globset reports that. Commas inside a nested
/// group or a class do not split alternates.
fn group_scan(
    chars: &[(usize, char)],
    start: usize,
    escape: bool,
) -> Option<(usize, Vec<(usize, usize)>)> {
    let mut depth = 0usize;
    let mut alternate_start = start + 1;
    let mut alternates = Vec::new();
    let mut i = start;
    while i < chars.len() {
        match chars[i].1 {
            '\\' if escape => i += 2,
            '[' => i = class_end(chars, i, escape),
            '{' => {
                depth += 1;
                i += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    alternates.push((alternate_start, i));
                    return Some((i + 1, alternates));
                }
                i += 1;
            }
            ',' if depth == 1 => {
                alternates.push((alternate_start, i));
                alternate_start = i + 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Split `text` into components on the separators that sit outside every
/// class and group directly in `text`, plus whether the last separator is
/// the final character (a trailing separator). In escape mode `\/` also
/// separates: the character it matches is `/`, so it separates components
/// of the matched path too.
fn split_components(text: &str, escape: bool) -> (Vec<String>, bool) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut components = Vec::new();
    let mut start = 0usize;
    let mut trailing = false;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i].1;
        let separator = match c {
            '/' => Some(1),
            '\\' if escape && chars.get(i + 1).is_some_and(|(_, next)| *next == '/') => Some(2),
            _ => None,
        };
        if let Some(width) = separator {
            components.push(text[start..chars[i].0].to_string());
            i += width;
            start = byte_at(&chars, text.len(), i);
            trailing = i >= chars.len();
            continue;
        }
        match c {
            '\\' if escape => i += 2,
            '[' => i = class_end(&chars, i, escape),
            '{' => {
                i = group_scan(&chars, i, escape).map_or(chars.len(), |(end, _)| end);
            }
            _ => i += 1,
        }
        trailing = false;
    }
    components.push(text[start..].to_string());
    (components, trailing)
}

/// The literal string a component matches when it contains no glob
/// construct, with escapes in escape mode resolved (`\.` is a literal
/// `.`). `None` for a component holding a `*`, `?`, `{`, or a character
/// class that can match anything but `.`: such a component is kept
/// exactly as written and is never an empty, `.` or `..` component,
/// whatever a construct inside it could match. The one class judged by
/// what it matches is a class matching only `.` (`[.]`, `[..]`, `[.-.]`):
/// it contributes the literal `.`, so `[.]` is the `.` component and
/// `[.][.]` is the `..` component, while a class embedded in other text
/// (`x[.]z`, matching `x.z`) simply contributes its `.` to a literal no
/// caller mistakes for a dot component.
fn literal_text(component: &str, escape: bool) -> Option<String> {
    let chars: Vec<(usize, char)> = component.char_indices().collect();
    let mut literal = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i].1;
        if escape && c == '\\' {
            literal.push(chars.get(i + 1).map_or('\\', |(_, next)| *next));
            i += 2;
        } else if c == '[' {
            let end = class_end(&chars, i, escape);
            let class = &component[chars[i].0..byte_at(&chars, component.len(), end)];
            if !dot_only_class(class, escape) {
                return None;
            }
            literal.push('.');
            i = end;
        } else if matches!(c, '*' | '?' | '{') {
            return None;
        } else {
            literal.push(c);
            i += 1;
        }
    }
    Some(literal)
}

/// True when `class` — one whole `[...]` — matches the single character
/// `.` and nothing else: a positive class whose every member is `.` or a
/// `.`-to-`.` range. A negated class, a POSIX class, a member that is
/// not `.`, or text that is not exactly one closed class is false, so
/// the component is kept exactly as written.
fn dot_only_class(class: &str, escape: bool) -> bool {
    let chars: Vec<(usize, char)> = class.char_indices().collect();
    if chars.len() < 2 || chars[0].1 != '[' || class_end(&chars, 0, escape) != chars.len() {
        return false;
    }
    // A negated class also matches characters other than `.`.
    if matches!(chars[1].1, '!' | '^') {
        return false;
    }
    let raw: Vec<char> = chars[1..chars.len() - 1].iter().map(|(_, c)| *c).collect();
    // Members as (character, was-escaped); an unescaped `-` between two
    // members is a range operator, a leading or trailing one is a member.
    let mut tokens: Vec<(char, bool)> = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        if escape && raw[i] == '\\' && i + 1 < raw.len() {
            tokens.push((raw[i + 1], true));
            i += 2;
        } else {
            tokens.push((raw[i], false));
            i += 1;
        }
    }
    let mut any = false;
    let mut i = 0usize;
    while i < tokens.len() {
        if i + 2 < tokens.len() && tokens[i + 1] == ('-', false) {
            if tokens[i].0 != '.' || tokens[i + 2].0 != '.' {
                return false;
            }
            i += 3;
        } else {
            if tokens[i].0 != '.' {
                return false;
            }
            i += 1;
        }
        any = true;
    }
    any
}

fn boundary_before(text: &str, byte_start: usize, fallback: Boundary) -> Boundary {
    if byte_start == 0 {
        fallback
    } else if text[..byte_start].ends_with('/') {
        Boundary::Slash
    } else {
        Boundary::Other
    }
}

fn boundary_after(text: &str, byte_end: usize, fallback: Boundary, escape: bool) -> Boundary {
    if byte_end == text.len() {
        fallback
    } else if text[byte_end..].starts_with('/') || (escape && text[byte_end..].starts_with("\\/")) {
        Boundary::Slash
    } else {
        Boundary::Other
    }
}

/// Refuse every brace alternate that can never match a canonical relative
/// path: one holding a standalone `..` component, or a standalone empty
/// or `.` component (a leading, trailing or doubled separator, a `./`
/// component, or an empty alternate between separators). "Standalone"
/// means the component is a whole component of the expanded path: the
/// first component merges into the preceding text when that text does not
/// end at a separator, and the last merges likewise, so `x{./a,b}` (which
/// names `x./a`) and `x{..,a}` (which names `x..`) are kept. Nested groups
/// are checked with the boundaries of the alternate holding them, so
/// `{{./a,b},c}` is refused for the same reason `{./a,b}` is.
fn validate_brace_alternates(
    text: &str,
    escape: bool,
    left: Boundary,
    right: Boundary,
    written: &str,
    depth: usize,
) -> Result<()> {
    // Absurd nesting is left to globset rather than recursed into without
    // bound; realistic patterns never approach this.
    if depth > 64 {
        return Ok(());
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i].1 {
            '\\' if escape => i += 2,
            '[' => i = class_end(&chars, i, escape),
            '{' => {
                let Some((end, alternates)) = group_scan(&chars, i, escape) else {
                    // Unclosed: globset names the pattern when it builds it.
                    return Ok(());
                };
                let group_left = boundary_before(text, chars[i].0, left);
                let group_right =
                    boundary_after(text, byte_at(&chars, text.len(), end), right, escape);
                for (start, stop) in alternates {
                    let alternate = &text
                        [byte_at(&chars, text.len(), start)..byte_at(&chars, text.len(), stop)];
                    validate_alternate(alternate, escape, group_left, group_right, written, depth)?;
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    Ok(())
}

fn validate_alternate(
    alternate: &str,
    escape: bool,
    left: Boundary,
    right: Boundary,
    written: &str,
    depth: usize,
) -> Result<()> {
    let (components, _) = split_components(alternate, escape);
    let last = components.len() - 1;
    for (index, component) in components.iter().enumerate() {
        let Some(literal) = literal_text(component, escape) else {
            continue;
        };
        let standalone_left = index > 0 || left != Boundary::Other;
        let standalone_right = index < last || right != Boundary::Other;
        if !standalone_left || !standalone_right {
            continue;
        }
        if literal == ".." {
            anyhow::bail!(
                "bad glob '{written}': brace alternate '{alternate}' has a '..' \
                 component, which can never match a relative path"
            );
        }
        if literal.is_empty() || literal == "." {
            anyhow::bail!(
                "bad glob '{written}': brace alternate '{alternate}' has an empty \
                 or '.' component, which can never match a relative path"
            );
        }
    }
    validate_brace_alternates(alternate, escape, left, right, written, depth + 1)
}

/// True when any of `patterns` matches `rel` itself.
pub fn matches_any(patterns: &[Compiled], rel: &str, case_sensitive: bool) -> bool {
    patterns.iter().any(|p| p.matches(rel, case_sensitive))
}

/// True when `pattern` matches `rel` itself or one of its ancestors.
///
/// The subtree rule is what makes an excluded directory cover its contents.
pub fn matches_or_ancestor(pattern: &Compiled, rel: &str, case_sensitive: bool) -> bool {
    pattern.matches_or_ancestor(rel, case_sensitive)
}

/// True when any of `patterns` matches `rel` or one of its ancestors.
pub fn any_matches_or_ancestor(patterns: &[Compiled], rel: &str, case_sensitive: bool) -> bool {
    patterns
        .iter()
        .any(|p| p.matches_or_ancestor(rel, case_sensitive))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compiled(list: &[&str], backslash: Backslash) -> Vec<Compiled> {
        let owned: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        compile(&owned, backslash).unwrap()
    }

    #[test]
    fn separators_and_leading_dots_are_not_special() {
        let patterns = compiled(&["*.blk", "*", "**/*.blk"], Backslash::Escape);
        assert!(matches_any(&patterns[..1], "a/b/00.dat.blk", false));
        assert!(matches_any(&patterns[1..2], ".hidden", false));
        assert!(matches_any(&patterns[2..], "09801749.blk", false));
    }

    #[test]
    fn backslash_mode_controls_normalization() {
        let as_separator = compiled(&["game\\foo.dat"], Backslash::Separator);
        let as_escape = compiled(&["game\\foo.dat"], Backslash::Escape);
        // The normalized form matches a `/`-separated path on every host.
        assert!(matches_any(&as_separator, "game/foo.dat", true));
        // The escape form is a different glob: `\` is consumed by globset.
        assert!(matches_any(&as_escape, "gamefoo.dat", true));
        assert!(!matches_any(&as_escape, "game/foo.dat", true));
    }

    #[test]
    fn ancestor_matching_respects_the_separator_boundary() {
        let patterns = compiled(&["link"], Backslash::Escape);
        assert!(any_matches_or_ancestor(&patterns, "link/x.txt", true));
        assert!(any_matches_or_ancestor(&patterns, "link/sub/y.txt", true));
        assert!(!any_matches_or_ancestor(&patterns, "linkage/x.txt", true));
    }

    #[test]
    fn a_double_star_glob_is_a_valid_subtree_rule() {
        let patterns = compiled(&["a/**", "b"], Backslash::Escape);
        assert!(any_matches_or_ancestor(&patterns, "a/x/y.txt", true));
        assert!(any_matches_or_ancestor(&patterns, "b/c/d.txt", true));
        assert!(!any_matches_or_ancestor(&patterns, "c/d.txt", true));
    }

    #[test]
    fn a_bad_glob_is_named_as_written() {
        let owned = vec!["[".to_string()];
        let err = compile(&owned, Backslash::Escape).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob '['"));
    }

    /// Spellings with a leading `./` or `/`, a doubled separator or a `.`
    /// component can never match a canonical relative path, so they are
    /// read as the spelling they visibly mean instead of matching nothing.
    /// The rule is the same in both backslash modes: it is about `/`
    /// components, not about how `\` was read.
    #[test]
    fn redundant_separator_spellings_match_the_canonical_path() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for glob in [
                "./game/*.dat",
                "/game/*.dat",
                "//game/*.dat",
                "game//*.dat",
                "game/./*.dat",
                "/./game/*.dat",
            ] {
                let patterns = compiled(&[glob], backslash);
                assert!(
                    matches_any(&patterns, "game/foo.dat", true),
                    "{glob:?} ({backslash:?}) must match game/foo.dat"
                );
                assert!(
                    !matches_any(&patterns, "game/foo.bin", true),
                    "{glob:?} ({backslash:?})"
                );
                assert!(
                    !matches_any(&patterns, "other/foo.dat", true),
                    "{glob:?} ({backslash:?})"
                );
            }
        }
    }

    /// Under the separator reading a Windows spelling goes through the same
    /// normalization after its `\` becomes `/`: `.\game\*.dat` is the
    /// `./game/*.dat` spelling, and a trailing `\` is a trailing separator.
    #[test]
    fn separator_mode_normalizes_backslash_spellings_the_same_way() {
        let patterns = compiled(&[".\\game\\*.dat"], Backslash::Separator);
        assert!(matches_any(&patterns, "game/foo.dat", true));

        let err = compile(&["game\\".to_string()], Backslash::Separator).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("bad glob 'game\\'"), "{msg}");
        assert!(msg.contains("trailing '/'"), "{msg}");
    }

    /// A pattern with nothing left once empty and `.` components are
    /// dropped matched nothing at all — the empty string matched only the
    /// empty path — so every such spelling is a refusal naming the pattern
    /// as written, in both backslash modes.
    #[test]
    fn patterns_with_no_path_left_are_refused() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for glob in ["", ".", "./", "/", "//", "/.", "./."] {
                let err = compile(&[glob.to_string()], backslash).unwrap_err();
                let msg = format!("{err:#}");
                assert!(msg.contains("bad glob"), "{glob:?} ({backslash:?}): {msg}");
            }
        }
        let err = compile(&["./".to_string()], Backslash::Separator).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob './'"), "{err:#}");
        let err = compile(&[String::new()], Backslash::Separator).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob ''"), "{err:#}");
    }

    /// A trailing separator matched neither the directory nor its contents,
    /// so it is refused on every shape — and the refusal names what to
    /// write instead, keeping the directory/contents distinction.
    #[test]
    fn a_trailing_separator_is_refused_with_the_spellings_to_write() {
        for (glob, instead, under) in [
            ("game/", "'game'", "'game/**'"),
            ("game//", "'game'", "'game/**'"),
            ("*.dat/", "'*.dat'", "'*.dat/**'"),
            ("./game/", "'game'", "'game/**'"),
        ] {
            let err = compile(&[glob.to_string()], Backslash::Separator).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains(&format!("bad glob '{glob}'")), "{glob}: {msg}");
            assert!(msg.contains("trailing '/'"), "{glob}: {msg}");
            assert!(msg.contains(instead), "{glob}: {msg}");
            assert!(msg.contains(under), "{glob}: {msg}");
        }
        // A recursive spelling keeps a single hint: there is no second one.
        let err = compile(&["a/**/".to_string()], Backslash::Separator).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("bad glob 'a/**/'"), "{msg}");
        assert!(msg.contains("write 'a/**' instead"), "{msg}");
    }

    /// The one trailing-separator spelling that did match something — a
    /// pattern of only `**` components, which matches everything — keeps
    /// matching everything, now through its stripped spelling.
    #[test]
    fn a_recursive_only_glob_with_a_trailing_separator_matches_everything() {
        for glob in ["**/", "**/**/", "**//"] {
            let patterns = compiled(&[glob], Backslash::Separator);
            assert!(matches_any(&patterns, "foo.dat", true), "{glob}");
            assert!(matches_any(&patterns, "a/b.dat", true), "{glob}");
            assert!(
                any_matches_or_ancestor(&patterns, "a/b.dat", true),
                "{glob}"
            );
        }
    }

    /// Normalization changes what the matcher sees, not what the pattern
    /// is: the written spelling is preserved for diagnostics and for the
    /// fingerprint a caller records, so a resumed run sees the same rows.
    #[test]
    fn the_written_spelling_survives_normalization() {
        let patterns = compiled(
            &["./game/*.dat", "game\\foo.dat", "{a,b}", "[a/./b]"],
            Backslash::Separator,
        );
        assert_eq!(patterns[0].written(), "./game/*.dat");
        assert_eq!(patterns[1].written(), "game\\foo.dat");
        assert_eq!(patterns[2].written(), "{a,b}");
        assert_eq!(patterns[3].written(), "[a/./b]");
    }

    /// A `..` component can never match a canonical relative path — it
    /// only ever matched the non-canonical spelling itself — so it is
    /// refused in both backslash modes, wherever it sits. Names that
    /// merely start or end with dots are ordinary components and keep
    /// matching.
    #[test]
    fn dotdot_components_are_refused_in_both_backslash_modes() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for glob in [
                "..",
                "../a",
                "a/../b",
                "a/..",
                "./../a",
                "a/../../b",
                "../",
                "a/../",
            ] {
                let err = compile(&[glob.to_string()], backslash).unwrap_err();
                let msg = format!("{err:#}");
                assert!(msg.contains(&format!("bad glob '{glob}'")), "{glob}: {msg}");
                assert!(msg.contains("'..' component"), "{glob}: {msg}");
            }
            for (glob, path) in [
                ("...", "..."),
                ("..hidden", "..hidden"),
                ("a/...", "a/..."),
                ("a/..b", "a/..b"),
                ("a/b..", "a/b.."),
                (".hidden", ".hidden"),
            ] {
                let patterns = compiled(&[glob], backslash);
                assert!(
                    matches_any(&patterns, path, true),
                    "{glob:?} ({backslash:?}) must match {path:?}"
                );
            }
        }
    }

    /// A brace alternate holding a standalone empty, `.` or `..`
    /// component can only match a non-canonical string, so the whole
    /// pattern is refused instead of silently narrowing to the surviving
    /// alternates — at any nesting depth, and in both backslash modes.
    #[test]
    fn brace_alternates_that_can_never_match_are_refused_in_both_backslash_modes() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for glob in [
                "{./a,b}",
                "{a,./b}",
                "{../a,b}",
                "{a/../b,c}",
                "{.,a}",
                "{..,a}",
                "{a,..}",
                "{,a}",
                "{a,}",
                "{a//b,c}",
                "{/a,b}",
                "{a/,b}",
                "x/{./a,b}",
                "{./a,./b}",
                "{a/./b,c}",
                "{{./a,b},c}",
                "{a,{../b,c}}",
                "{..}",
                "{.}",
                "{/a}",
                "{a/}",
                "{./a}",
                "{}",
                "a/{x/,y}",
                "a/{,b}",
                "a/{,b}/c",
                "x{a/,b}",
            ] {
                let err = compile(&[glob.to_string()], backslash).unwrap_err();
                let msg = format!("{err:#}");
                assert!(msg.contains(&format!("bad glob '{glob}'")), "{glob}: {msg}");
                assert!(msg.contains("brace alternate"), "{glob}: {msg}");
            }
        }
    }

    /// Alternates whose edge components merge into the surrounding text
    /// are not standalone: `x{./a,b}` names `x./a`, `x{..,a}` names
    /// `x..`, and `{a/,b}x` names `a/x`. Those keep matching exactly as
    /// written.
    #[test]
    fn brace_alternates_merging_with_surrounding_text_match() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for (glob, paths) in [
                ("{a,b}", &["a", "b"][..]),
                ("{a/b,c/d}", &["a/b", "c/d"][..]),
                ("{a,b}/c", &["a/c", "b/c"][..]),
                ("{{a,b},c}", &["a", "b", "c"][..]),
                ("{a,{b,c}}", &["a", "b", "c"][..]),
                ("{.hidden,b}", &[".hidden", "b"][..]),
                ("{a,...}", &["a", "..."][..]),
                ("{[a/b],c}", &["a", "b", "c"][..]),
                ("x{/b,a}", &["x/b", "xa"][..]),
                ("x{./a,b}", &["x./a", "xb"][..]),
                ("x{..,a}", &["x..", "xa"][..]),
                ("x{.,a}", &["x.", "xa"][..]),
                ("{a/,b}x", &["a/x", "bx"][..]),
                ("{café,thé}", &["café", "thé"][..]),
            ] {
                let patterns = compiled(&[glob], backslash);
                for path in paths {
                    assert!(
                        matches_any(&patterns, path, true),
                        "{glob:?} ({backslash:?}) must match {path:?}"
                    );
                }
                assert!(
                    !matches_any(&patterns, "zzz", true),
                    "{glob:?} ({backslash:?})"
                );
            }
        }
    }

    /// A `/` or `.` inside a character class is a class member, not a
    /// component separator, so normalization preserves the class exactly:
    /// `x[a/./b]z` keeps its `.` member instead of being rewritten to
    /// `x[a/b]z`. A class may also match the separator itself.
    #[test]
    fn character_class_contents_are_preserved_exactly() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            let patterns = compiled(&["x[a/./b]z"], backslash);
            for path in ["x.z", "x/z", "xaz", "xbz"] {
                assert!(
                    matches_any(&patterns, path, true),
                    "x[a/./b]z ({backslash:?}) must match {path:?}"
                );
            }
            assert!(!matches_any(&patterns, "xez", true), "{backslash:?}");

            let patterns = compiled(&["x[./]y"], backslash);
            assert!(matches_any(&patterns, "x.y", true), "{backslash:?}");
            assert!(matches_any(&patterns, "x/y", true), "{backslash:?}");

            let patterns = compiled(&["a/[b/c]/d"], backslash);
            assert!(matches_any(&patterns, "a/b/d", true), "{backslash:?}");
            assert!(matches_any(&patterns, "a/c/d", true), "{backslash:?}");

            // A `]` immediately after `[` is a member of the class.
            let patterns = compiled(&["[]a]"], backslash);
            assert!(matches_any(&patterns, "a", true), "{backslash:?}");
            assert!(matches_any(&patterns, "]", true), "{backslash:?}");
        }
        // In escape mode an escaped `/` inside a class still has `/` as a
        // member, and an escaped `[` is a member rather than a new class.
        let patterns = compiled(&["[\\[]"], Backslash::Escape);
        assert!(matches_any(&patterns, "[", true));
        let patterns = compiled(&["x[\\/]y"], Backslash::Escape);
        assert!(matches_any(&patterns, "x/y", true));
    }

    /// A character class matching only `.` is the `.` component it
    /// matches: dropped at the top level like a written `.`, refused
    /// inside a brace alternate like one, and two of them side by side
    /// are the `..` component. A class that can match anything else —
    /// another member, a negation, a `-` member — is preserved exactly,
    /// as is a dot-only class embedded in other text.
    #[test]
    fn dot_only_classes_are_the_dot_component_they_match() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for glob in ["[.]", "[..]", "[.-.]"] {
                let err = compile(&[glob.to_string()], backslash).unwrap_err();
                assert!(
                    format!("{err:#}").contains(&format!("bad glob '{glob}'")),
                    "{glob:?} ({backslash:?}): {err:#}"
                );
            }
            let err = compile(&["[.][.]".to_string()], backslash).unwrap_err();
            assert!(
                format!("{err:#}").contains("'..' component"),
                "[.][.] ({backslash:?}): {err:#}"
            );
            for (glob, path) in [("[.]/a", "a"), ("a/[.]/b", "a/b"), ("a/[..]/b", "a/b")] {
                let patterns = compiled(&[glob], backslash);
                assert!(
                    matches_any(&patterns, path, true),
                    "{glob:?} ({backslash:?}) must match {path:?}"
                );
            }
            for glob in ["{[.],a}", "{[..],a}", "{a,[.]}", "{[.][.],a}"] {
                let err = compile(&[glob.to_string()], backslash).unwrap_err();
                let msg = format!("{err:#}");
                assert!(
                    msg.contains("brace alternate"),
                    "{glob:?} ({backslash:?}): {msg}"
                );
            }
            for (glob, path) in [
                ("x[.]z", "x.z"),
                ("[a.]", "a"),
                ("[!.]", "a"),
                ("x[-.]z", "x-z"),
            ] {
                let patterns = compiled(&[glob], backslash);
                assert!(
                    matches_any(&patterns, path, true),
                    "{glob:?} ({backslash:?}) must match {path:?}"
                );
            }
        }
        // In escape mode an escaped dot is still the dot member.
        let err = compile(&["[\\.]".to_string()], Backslash::Escape).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob '[\\.]'"), "{err:#}");
        // In separator mode the written backslash is a separator first,
        // so `[\\.]` arrives as the class `[./]` and keeps both members.
        let patterns = compiled(&["[\\.]"], Backslash::Separator);
        assert!(matches_any(&patterns, ".", true));
        assert!(matches_any(&patterns, "/", true));
    }

    /// A POSIX class inside a class is one class when components are
    /// scanned: the `/` and `.` members after `[[:alpha:]]` stay members,
    /// so the pattern is a single class matching a letter, `/`, `.` or
    /// `x` — not a `..` component between separators.
    #[test]
    fn posix_classes_are_one_class_when_scanning() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            let patterns = compiled(&["[[:alpha:]/../x]"], backslash);
            assert!(matches_any(&patterns, "a", true), "{backslash:?}");
            assert!(matches_any(&patterns, "x", true), "{backslash:?}");
            assert!(!matches_any(&patterns, "5", true), "{backslash:?}");
            let patterns = compiled(&["x[[:digit:]]y"], backslash);
            assert!(matches_any(&patterns, "x5y", true), "{backslash:?}");
            assert!(!matches_any(&patterns, "xay", true), "{backslash:?}");
        }
    }

    /// In escape mode a component is judged by the character its escapes
    /// match: `\./b` is the `.` component normalization drops, `\../b` is
    /// the refused `..` component, and `\/` separates components.
    #[test]
    fn escaped_components_are_read_by_the_character_they_match() {
        let patterns = compiled(&["a\\/b", "a/\\./b", "\\./a"], Backslash::Escape);
        assert!(matches_any(&patterns[..1], "a/b", true));
        assert!(matches_any(&patterns[1..2], "a/b", true));
        assert!(matches_any(&patterns[2..], "a", true));

        for glob in ["a/\\../b", "\\../a"] {
            let err = compile(&[glob.to_string()], Backslash::Escape).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("'..' component"), "{glob}: {msg}");
        }
    }

    /// The underlying parser's refusal wording is part of the diagnostic a
    /// user sees for a bad `--include`/`--exclude`, after the `bad glob`
    /// context naming the pattern as written. Pin each refusal shape
    /// exactly, so a change in that wording is a deliberate test change.
    #[test]
    fn syntax_errors_keep_their_wording_after_the_bad_glob_context() {
        for (glob, expected) in [
            (
                "[",
                "bad glob '[': error parsing glob '[': unclosed character \
                 class; missing ']'",
            ),
            (
                "a[",
                "bad glob 'a[': error parsing glob 'a[': unclosed character \
                 class; missing ']'",
            ),
            (
                "[]",
                "bad glob '[]': error parsing glob '[]': unclosed character \
                 class; missing ']'",
            ),
            (
                "{a",
                "bad glob '{a': error parsing glob '{a': unclosed alternate \
                 group; missing '}' (maybe escape '{' with '[{]'?)",
            ),
            (
                "{{a,b}",
                "bad glob '{{a,b}': error parsing glob '{{a,b}': unclosed \
                 alternate group; missing '}' (maybe escape '{' with '[{]'?)",
            ),
            (
                "a}",
                "bad glob 'a}': error parsing glob 'a}': unopened alternate \
                 group; missing '{' (maybe escape '}' with '[}]'?)",
            ),
            (
                "{a,b}}",
                "bad glob '{a,b}}': error parsing glob '{a,b}}': unopened \
                 alternate group; missing '{' (maybe escape '}' with '[}]'?)",
            ),
            (
                "[z-a]",
                "bad glob '[z-a]': error parsing glob '[z-a]': invalid \
                 range; 'z' > 'a'",
            ),
            (
                "[b-a]",
                "bad glob '[b-a]': error parsing glob '[b-a]': invalid \
                 range; 'b' > 'a'",
            ),
            (
                "[a-\\]",
                "bad glob '[a-\\]': error parsing glob '[a-\\]': invalid \
                 range; 'a' > '\\'",
            ),
            (
                "\\",
                "bad glob '\\': error parsing glob '\\': dangling '\\'",
            ),
            (
                "x\\",
                "bad glob 'x\\': error parsing glob 'x\\': dangling '\\'",
            ),
        ] {
            let err = compile(&[glob.to_string()], Backslash::Escape).unwrap_err();
            assert_eq!(format!("{err:#}"), expected, "glob {glob:?}");
        }
        // The context names the pattern as written, while the underlying
        // message names the normalized spelling the matcher was built from.
        let err = compile(&["./game[".to_string()], Backslash::Separator).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            "bad glob './game[': error parsing glob 'game[': unclosed \
             character class; missing ']'"
        );
    }

    /// `?` and a character class each match exactly one byte, and that byte
    /// may be the `/` separator: matching is byte-wise under
    /// `literal_separator(false)`, so a non-ASCII character (more than one
    /// byte in UTF-8) needs one `?` per byte and no class can match it.
    #[test]
    fn a_question_mark_is_one_byte_and_the_separator_is_a_byte_too() {
        let patterns = compiled(&["a?b"], Backslash::Escape);
        assert!(matches_any(&patterns, "a/b", true));
        assert!(matches_any(&patterns, "axb", true));
        assert!(!matches_any(&patterns, "ab", true));

        let one = compiled(&["?"], Backslash::Escape);
        assert!(matches_any(&one, "/", true));
        assert!(matches_any(&one, "a", true));
        assert!(!matches_any(&one, "", true));
        assert!(!matches_any(&one, "é", true), "é is two bytes");

        let two = compiled(&["??"], Backslash::Escape);
        assert!(matches_any(&two, "é", true));
        assert!(!matches_any(&two, "a", true));

        let patterns = compiled(&["a??b"], Backslash::Escape);
        assert!(matches_any(&patterns, "aéb", true));

        let class = compiled(&["[é]"], Backslash::Escape);
        assert!(!matches_any(&class, "é", true), "a class is one byte");
        assert!(!matches_any(&class, "É", true));
    }

    /// Case-insensitive matching folds ASCII letters only: bytes above
    /// ASCII compare exactly, in literals and in classes alike, so `é`
    /// never matches `É` and no multi-byte fold (`ß`/`ss`, `ſ`/`s`, the
    /// Kelvin sign) is applied.
    #[test]
    fn case_insensitive_folding_is_ascii_only() {
        for (glob, hit, misses) in [
            ("k", "K", &["\u{212a}"][..]),
            ("s", "S", &["\u{017f}"][..]),
            ("é", "é", &["É"][..]),
            ("É", "É", &["é"][..]),
            ("σ", "σ", &["Σ", "ς"][..]),
            ("Σ", "Σ", &["σ", "ς"][..]),
            ("ß", "ß", &["\u{1e9e}", "ss"][..]),
            ("ss", "SS", &["ß"][..]),
        ] {
            let patterns = compiled(&[glob], Backslash::Escape);
            assert!(
                matches_any(&patterns, hit, false),
                "{glob:?} must match {hit:?} case-insensitively"
            );
            for miss in misses {
                assert!(
                    !matches_any(&patterns, miss, false),
                    "{glob:?} must not fold onto {miss:?}"
                );
            }
        }
        let lower = compiled(&["[a-z]"], Backslash::Escape);
        assert!(matches_any(&lower, "A", false));
        let upper = compiled(&["[A-Z]"], Backslash::Escape);
        assert!(matches_any(&upper, "a", false));
        // The sensitive mode folds nothing at all.
        let patterns = compiled(&["k"], Backslash::Escape);
        assert!(!matches_any(&patterns, "K", true));
    }

    /// POSIX classes inside `[...]` are class members like any other, and
    /// both `!` and `^` negate a class — including a class holding nothing
    /// but a POSIX class. A POSIX class beside ordinary members unions
    /// with them.
    #[test]
    fn posix_classes_and_both_negation_spellings_match() {
        for backslash in [Backslash::Separator, Backslash::Escape] {
            for (glob, hits, misses) in [
                ("[[:alpha:]]", &["a", "Z"][..], &["5", "."][..]),
                ("[[:digit:]]", &["5"][..], &["a"][..]),
                ("[[:alnum:]]", &["a", "5"][..], &["."][..]),
                ("[[:space:]]", &[" ", "\t"][..], &["a"][..]),
                ("[[:punct:]]", &["."][..], &["a", "5"][..]),
                ("[![:alpha:]]", &["5", ".", "/"][..], &["a"][..]),
                ("[^[:alpha:]]", &["5", ".", "/"][..], &["a"][..]),
                ("[^a-z]", &["A", "5"][..], &["a"][..]),
                ("[a[:digit:]]", &["a", "5"][..], &["b"][..]),
                ("[[:digit:]x]", &["5", "x"][..], &["a"][..]),
            ] {
                let patterns = compiled(&[glob], backslash);
                for hit in hits {
                    assert!(
                        matches_any(&patterns, hit, true),
                        "{glob:?} ({backslash:?}) must match {hit:?}"
                    );
                }
                for miss in misses {
                    assert!(
                        !matches_any(&patterns, miss, true),
                        "{glob:?} ({backslash:?}) must not match {miss:?}"
                    );
                }
            }
        }
        // Inside a class a backslash is a range endpoint, not an escape:
        // `[a\-z]` is the range from `\` to `z`, so `-` itself is not a
        // member but the letters and punctuation in between are.
        let patterns = compiled(&["[a\\-z]"], Backslash::Escape);
        for hit in ["a", "k", "z", "]", "^"] {
            assert!(
                matches_any(&patterns, hit, true),
                "[a\\-z] must match {hit:?}"
            );
        }
        assert!(!matches_any(&patterns, "-", true));
        // A `-` between two ranges is a member of the second range's span
        // spelling: `[a-c-e]` covers a-e without covering `-` or `f`, and
        // `[--/]` is the range from `-` to `/`.
        let patterns = compiled(&["[a-c-e]"], Backslash::Escape);
        for hit in ["a", "b", "c", "d", "e"] {
            assert!(
                matches_any(&patterns, hit, true),
                "[a-c-e] must match {hit:?}"
            );
        }
        assert!(!matches_any(&patterns, "-", true));
        assert!(!matches_any(&patterns, "f", true));
        let patterns = compiled(&["[--/]"], Backslash::Escape);
        for hit in ["-", ".", "/"] {
            assert!(
                matches_any(&patterns, hit, true),
                "[--/] must match {hit:?}"
            );
        }
        assert!(!matches_any(&patterns, "0", true));
    }

    /// In escape mode `\` makes the next metacharacter a literal — except
    /// that an escaped `{` leaves its `}` unopened, which is an error, so
    /// the brace characters are matched through classes instead.
    #[test]
    fn escapes_make_metacharacters_literal() {
        for (glob, hit, miss) in [
            ("\\*", "*", "a"),
            ("\\?", "?", "a"),
            ("a\\?b", "a?b", "axb"),
            ("\\a", "a", "\\a"),
            ("\\}x", "}x", "x"),
        ] {
            let patterns = compiled(&[glob], Backslash::Escape);
            assert!(
                matches_any(&patterns, hit, true),
                "{glob:?} must match {hit:?}"
            );
            assert!(
                !matches_any(&patterns, miss, true),
                "{glob:?} must not match {miss:?}"
            );
        }
        let patterns = compiled(&["*\\**"], Backslash::Escape);
        assert!(matches_any(&patterns, "a*b", true));
        assert!(matches_any(&patterns, "*x*", true));
        assert!(!matches_any(&patterns, "ab", true));
        let patterns = compiled(&["[{]a[}]"], Backslash::Escape);
        assert!(matches_any(&patterns, "{a}", true));

        let err = compile(&["\\{a,b}".to_string()], Backslash::Escape).unwrap_err();
        assert!(
            format!("{err:#}").contains("unopened alternate group"),
            "{err:#}"
        );
    }

    /// Adjacent alternates multiply out, a one-alternate group is the
    /// alternate itself, an escaped comma stays inside its alternate, and
    /// a `**` component may stand for zero directories.
    #[test]
    fn alternates_multiply_out_and_double_star_may_match_no_directory() {
        let patterns = compiled(&["{a,b}{c,d}"], Backslash::Escape);
        for hit in ["ac", "ad", "bc", "bd"] {
            assert!(
                matches_any(&patterns, hit, true),
                "{{a,b}}{{c,d}} must match {hit}"
            );
        }
        assert!(!matches_any(&patterns, "ab", true));

        let patterns = compiled(&["{a}", "{{a}}"], Backslash::Escape);
        assert!(matches_any(&patterns[..1], "a", true));
        assert!(matches_any(&patterns[1..], "a", true));

        let patterns = compiled(&["x{a,b}y"], Backslash::Escape);
        assert!(matches_any(&patterns, "xay", true));
        assert!(matches_any(&patterns, "xby", true));
        assert!(!matches_any(&patterns, "xy", true));

        let patterns = compiled(&["{a\\,b,c}"], Backslash::Escape);
        assert!(matches_any(&patterns, "a,b", true));
        assert!(matches_any(&patterns, "c", true));
        assert!(!matches_any(&patterns, "b", true));

        let patterns = compiled(&["a/**/b"], Backslash::Escape);
        for hit in ["a/b", "a/x/b", "a/x/y/b"] {
            assert!(matches_any(&patterns, hit, true), "a/**/b must match {hit}");
        }
        assert!(!matches_any(&patterns, "a/x", true));
        let patterns = compiled(&["**/b"], Backslash::Escape);
        assert!(matches_any(&patterns, "b", true));
        assert!(matches_any(&patterns, "x/b", true));
    }

    /// A subtree pattern built on `**` covers everything under the
    /// directory but not the directory itself: the added `glob/**`
    /// spelling still needs the separator, unlike a plain directory glob
    /// whose subtree form covers the directory and all under it.
    #[test]
    fn a_double_star_subtree_pattern_does_not_cover_the_directory_itself() {
        let patterns = compiled(&["a/**"], Backslash::Escape);
        assert!(!matches_any(&patterns, "a", true));
        assert!(!any_matches_or_ancestor(&patterns, "a", true));
        assert!(matches_any(&patterns, "a/b", true));
        assert!(any_matches_or_ancestor(&patterns, "a/b/c", true));

        let patterns = compiled(&["a"], Backslash::Escape);
        assert!(any_matches_or_ancestor(&patterns, "a", true));
        assert!(any_matches_or_ancestor(&patterns, "a/b/c", true));
        assert!(!any_matches_or_ancestor(&patterns, "ab", true));
    }
}
