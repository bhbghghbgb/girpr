//! `--include` / `--exclude` glob filtering.
//!
//! **Filtered-out paths are treated as nonexistent on both sides**: skipped in
//! walks, dropped from the plan, left untouched by the cleanup. The matching
//! rules are girsync's, and live in the shared `girpr-filter` crate so the two
//! filters cannot drift. This module keeps only girpr's own policy: a
//! `PathScope` that admits a path when an include matches and no exclude does.
//!
//! Matched against the `/`-separated, game-dir-rooted rel path — the same
//! string `plan::build_plan` stores and `util::path::contained_rel` validates at
//! the filesystem boundary.
//!
//! The globs are compiled by `girpr-filter` into `globset` matchers; the case
//! mode is fixed at compile time there, so this scope keeps the one girpr
//! always uses (case-insensitive).
//!
//! Three semantics are inherited deliberately and must not be "fixed" here:
//!
//! - **`*` crosses `/`.** With globset's `literal_separator(false)`,
//!   `--include "*.blk"` matches
//!   `GenshinImpact_Data/StreamingAssets/.../00/09801749.blk`. A user expecting
//!   `*.blk` to mean "in the current directory" is surprised; the flag help says
//!   so. (`**/` also works and additionally matches at the root.)
//! - **Case-insensitive, with no flag.** Game paths are Windows and the live
//!   manifests are lowercase anyway; `girsync` defaults `--case-sensitive` to
//!   `false` and this port hardcodes that. This folding is **not**
//!   `girpr_util_path`'s `path_key`: both fold ASCII case only and leave
//!   non-ASCII bytes exact, but globset applies its per-character fold
//!   on every host as a containment predicate over a user-written pattern,
//!   while `path_key` is the map key for path identity and folds only on
//!   Windows. The rules differ deliberately. A glob is a containment predicate
//!   over a user-written pattern, so matching broadly is the point; `path_key`
//!   over-merges at its peril, because two keys that collapse there silently
//!   drop or keep the wrong file.
//! - **`--exclude` beats `--include`.** Last-writer-wins would be the
//!   alternative; exclusion wins so a narrow `--include` can always be widened
//!   down without reordering anything.

use anyhow::Result;
use girpr_filter::{Backslash, Compiled, compile, matches_any};

/// girpr's case mode, hardcoded (see the module docs): never case-sensitive.
const CASE_SENSITIVE: bool = false;

/// The set of globs narrowing one run, compiled once at startup.
///
/// An empty `includes` admits **everything** — that is what makes
/// `--exclude`-only and unflagged runs identical.
#[derive(Debug, Default, Clone)]
pub struct PathScope {
    includes: Vec<Compiled>,
    excludes: Vec<Compiled>,
}

impl PathScope {
    /// Compile the raw `--include` / `--exclude` lists. Both may be empty.
    pub fn new(includes: &[String], excludes: &[String]) -> Result<Self> {
        Ok(Self {
            includes: compile_patterns(includes)?,
            excludes: compile_patterns(excludes)?,
        })
    }

    /// `true` when this scope admits everything — no `--include` was given.
    /// An `--exclude`-only scope is *not* open: it still hides paths, so it
    /// still counts as an active scope for the `config.ini` decision.
    pub fn is_open(&self) -> bool {
        self.includes.is_empty() && self.excludes.is_empty()
    }

    /// `true` when at least one path is hidden — i.e. the run is scoped.
    pub fn is_active(&self) -> bool {
        !self.is_open()
    }

    /// `true` when `--include` was given. A non-empty `--include` that matches
    /// nothing is a usage error (a typo), while a non-matching `--exclude` is
    /// unremarkable — see [`Self::has_includes`].
    pub fn has_includes(&self) -> bool {
        !self.includes.is_empty()
    }

    /// `true` when `rel` is inside the scope. `--exclude` beats `--include`.
    pub fn is_visible(&self, rel: &str) -> bool {
        if !self.includes.is_empty() && !matches_any(&self.includes, rel, CASE_SENSITIVE) {
            return false;
        }
        !matches_any(&self.excludes, rel, CASE_SENSITIVE)
    }

    /// The `--include` globs as written, for the "matched nothing" usage
    /// error — an error that names its own typo is the point.
    pub fn describe_includes(&self) -> String {
        join_patterns(&self.includes)
    }

    /// The `--exclude` globs as written, for log/diagnostic lines.
    pub fn describe_excludes(&self) -> String {
        join_patterns(&self.excludes)
    }

    /// The `--include` globs as written, one row per user-supplied pattern.
    ///
    /// Unlike [`Self::describe_includes`] this never joins with `", "`, so a
    /// glob that itself contains `", "` stays one row. The fingerprint is built
    /// from these rows: splitting the joined description would silently invent
    /// two patterns for one glob.
    pub fn written_includes(&self) -> Vec<String> {
        self.includes
            .iter()
            .map(|p| p.written().to_owned())
            .collect()
    }

    /// The `--exclude` globs as written, one row per user-supplied pattern.
    /// See [`Self::written_includes`] for why the exact rows are exposed.
    pub fn written_excludes(&self) -> Vec<String> {
        self.excludes
            .iter()
            .map(|p| p.written().to_owned())
            .collect()
    }
}

fn join_patterns(patterns: &[Compiled]) -> String {
    patterns
        .iter()
        .map(|p| p.written().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Compile glob strings, reporting the offending pattern on failure (exit 1).
///
/// `\` is normalized to `/` first: the paths being matched are `/`-separated
/// game-dir-rooted rel paths, and a Windows user writing
/// `--include "game\*.dat"` means a path separator, not a glob escape. The cost
/// is that `\` cannot escape a metacharacter, which is not a thing anyone types
/// at a game install. The shared compiler also refuses the spellings that can
/// never match a canonical rel (an empty pattern, one ending in `/`, a `..`
/// component — including inside a `{...}` alternate — and a brace alternate
/// with a standalone empty or `.` component) and reads redundant separators
/// (`./`, a leading `/`, `//`) as the rel they name — on both sides alike,
/// so a mistyped `--exclude` cannot fail open in silence the way a mistyped
/// `--include` never could (the matched-nothing usage error caught that
/// one).
pub fn compile_patterns(list: &[String]) -> Result<Vec<Compiled>> {
    compile(list, Backslash::Separator)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn scope(includes: &[&str], excludes: &[&str]) -> PathScope {
        PathScope::new(&owned(includes), &owned(excludes)).unwrap()
    }

    #[test]
    fn empty_scope_admits_everything() {
        let s = PathScope::default();
        assert!(s.is_open());
        assert!(!s.is_active());
        assert!(!s.has_includes());
        assert!(s.is_visible("a/b.dat"));
    }

    #[test]
    fn include_only_admits_exactly_what_it_matches() {
        let s = scope(&["game/foo.dat"], &[]);
        assert!(s.is_active());
        assert!(s.has_includes());
        assert!(s.is_visible("game/foo.dat"));
        assert!(!s.is_visible("game/bar.dat"));
    }

    #[test]
    fn exclude_only_hides_what_it_matches() {
        let s = scope(&[], &["**/*.blk"]);
        assert!(s.is_active());
        assert!(!s.has_includes());
        assert!(!s.is_visible("a/b/x.blk"));
        assert!(s.is_visible("game/foo.dat"));
    }

    #[test]
    fn exclude_beats_include() {
        let s = scope(&["game/*.dat"], &["game/bar.dat"]);
        assert!(s.is_visible("game/foo.dat"));
        assert!(!s.is_visible("game/bar.dat"));
    }

    #[test]
    fn star_crosses_slashes_and_double_star_is_recursive() {
        // Inherited from girsync: `*` is not "in the current directory", so the
        // two spellings below agree — `**/` adds nothing this use case needs,
        // but is the habit people reach for, so it must keep working.
        for glob in ["*.blk", "**/*.blk"] {
            let s = scope(&[glob], &[]);
            assert!(
                s.is_visible("GenshinImpact_Data/StreamingAssets/xx/00/09801749.blk"),
                "{glob} must match at any depth"
            );
            assert!(
                s.is_visible("09801749.blk"),
                "{glob} must match at the root"
            );
            assert!(!s.is_visible("09801749.blk.tmp"), "{glob}");
        }
    }

    #[test]
    fn matching_is_case_insensitive() {
        let s = scope(&["GAMESHARED/X.dat"], &["**/*.TMP"]);
        assert!(s.is_visible("GameShared/x.DAT"));
        assert!(!s.is_visible("GameShared/x.tmp"));
    }

    #[test]
    fn several_patterns_of_each_kind_are_ored() {
        let s = scope(&["a/*.dat", "b/*.dat"], &["b/skip.dat"]);
        assert!(s.is_visible("a/one.dat"));
        assert!(s.is_visible("b/two.dat"));
        assert!(!s.is_visible("b/skip.dat"));
        assert!(!s.is_visible("c/three.dat"));
    }

    #[test]
    fn written_rows_keep_a_glob_containing_comma_space_intact() {
        let s = scope(&["a, b/*.dat", "plain.dat"], &["skip, me.dat"]);
        assert_eq!(s.written_includes(), vec!["a, b/*.dat", "plain.dat"]);
        assert_eq!(s.written_excludes(), vec!["skip, me.dat"]);
        // The joined description is only for diagnostics and is lossy: it
        // cannot tell one `a, b/*.dat` glob from two separate rows.
        assert_eq!(s.describe_includes(), "a, b/*.dat, plain.dat");
    }

    #[test]
    fn backslashes_are_normalized_before_matching() {
        // The rel path is `/`-separated everywhere in girpr; a Windows-style
        // glob from a user must not silently match nothing.
        let s = scope(&["game\\foo.dat"], &[]);
        assert!(s.is_visible("game/foo.dat"));
    }

    /// The shapes that can never match a canonical relative path are
    /// refused on both sides with the same wording. The exclude side is
    /// the one that matters: a never-matching exclude used to fail open in
    /// silence, while the include side was only caught later by the
    /// matched-nothing usage error.
    #[test]
    fn never_matching_shapes_are_refused_on_both_sides() {
        for bad in [
            "",
            "game/",
            "game/**/",
            ".",
            "./",
            "..",
            "../game",
            "game/../game",
            "{./game,other}",
            "{../game,other}",
        ] {
            let err = PathScope::new(&owned(&[bad]), &[]).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("bad glob"), "include {bad:?}: {msg}");
            let err = PathScope::new(&[], &owned(&[bad])).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("bad glob"), "exclude {bad:?}: {msg}");
        }
        let err = PathScope::new(&[], &owned(&["game/"])).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("bad glob 'game/'"), "{msg}");
        assert!(msg.contains("'game/**'"), "{msg}");
    }

    /// `./`-prefixed, leading-`/` and doubled-separator spellings read as
    /// the canonical relative path they name — on the include side they
    /// admit, on the exclude side they hide, which is the side a silent
    /// never-match used to leave open.
    #[test]
    fn redundant_separator_spellings_are_normalized_on_both_sides() {
        for glob in ["./game/*.dat", "/game/*.dat", "game//*.dat"] {
            let included = scope(&[glob], &[]);
            assert!(included.is_visible("game/foo.dat"), "include {glob}");
            assert!(!included.is_visible("game/foo.bin"), "include {glob}");
            let excluded = scope(&[], &[glob]);
            assert!(!excluded.is_visible("game/foo.dat"), "exclude {glob}");
            assert!(excluded.is_visible("game/foo.bin"), "exclude {glob}");
        }
        let backslashed = scope(&[".\\game\\*.dat"], &[]);
        assert!(backslashed.is_visible("game/foo.dat"));
        let err = PathScope::new(&[], &owned(&["game\\"])).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob"), "{err:#}");
    }

    /// Brace alternates and character classes keep matching what they
    /// name on both sides: an alternate list admits either spelling, and
    /// a `/` or `.` inside `[...]` is a class member, so `x[a/./b]z`
    /// hides `x.z` rather than being rewritten to a class without it.
    #[test]
    fn brace_and_character_class_spellings_match_on_both_sides() {
        for (glob, hit, miss) in [
            ("{game,other}/foo.dat", "game/foo.dat", "secret/foo.dat"),
            ("x[a/./b]z", "x.z", "xez"),
        ] {
            let included = scope(&[glob], &[]);
            assert!(included.is_visible(hit), "include {glob}");
            assert!(!included.is_visible(miss), "include {glob}");
            let excluded = scope(&[], &[glob]);
            assert!(!excluded.is_visible(hit), "exclude {glob}");
            assert!(excluded.is_visible(miss), "exclude {glob}");
        }
        let s = scope(&["{game,other}/foo.dat"], &["x[a/./b]z"]);
        assert_eq!(s.written_includes(), vec!["{game,other}/foo.dat"]);
        assert_eq!(s.written_excludes(), vec!["x[a/./b]z"]);
    }

    #[test]
    fn a_bad_pattern_is_an_error_naming_the_glob() {
        let err = PathScope::new(&owned(&["game/*.dat", "["]), &[]).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("bad glob '['"), "{msg}");
        // ...and the exclude side too.
        let err = PathScope::new(&[], &owned(&["a["])).unwrap_err();
        assert!(format!("{err:#}").contains("bad glob"), "{err}");
    }
}
