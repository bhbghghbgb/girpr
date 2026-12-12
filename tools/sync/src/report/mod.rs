//! The stdout data plane: one structured record per line, rendered as text or
//! JSON.
//!
//! Everything this tool *reports* — a difference, a plan action, a summary — is a
//! [`Record`]: an event name plus named fields, held once and rendered twice.
//! `--output text` prints the human line and `--output json` prints the same
//! record as a JSON object, so the two modes cannot drift apart. That is the
//! whole reason the printer is here rather than a `println!` at each call site:
//! there is one definition of what a `MISSING` line means, and both the user-facing
//! text and the machine-readable form are read out of it.
//!
//! Diagnostics are a different channel and do not come through here. They are
//! `tracing` events on stderr (and optionally a JSON log file) — see
//! [`crate::logging`]. A record is logged *as well as* printed, as one structured
//! event carrying the same `event` name and fields, so the log file carries
//! the same data plane a caller parsing stdout would see. Non-terminal records
//! are logged at `debug`; the terminal record of a run — a `SUMMARY`, or
//! `update`'s sole record — is logged at `info`, because the shared default
//! file level is `debug` only in a debug build and `info` in a release build,
//! and a release file log would otherwise filter the run's last record out.
//! The default console is `info` too, so that terminal event also appears on
//! stderr; `--log-level warn` suppresses the console copy while the file
//! keeps it.
//!
//! ## The two renderings
//!
//! | record | `--output text` | `--output json` |
//! | --- | --- | --- |
//! | `missing` | `MISSING a.txt` | `{"event":"missing","path":"a.txt"}` |
//! | `case-mismatch` | `CASE-MISMATCH a.txt <=> A.txt` | `{"event":"case-mismatch","src":"a.txt","dst":"A.txt"}` |
//! | `rename` | `RENAME data.txt -> Data.txt` | `{"event":"rename","from":"data.txt","to":"Data.txt"}` |
//! | `copy` | `COPY a.txt` | `{"event":"copy","path":"a.txt"}` |
//! | `update` | `update C:/w files=3 dirs=2 algos=[md5]` | `{"event":"update","dir":"C:/w","files":3,...}` |
//! | `summary` (diff) | `SUMMARY missing=0 ... total_diff=0` | `{"event":"summary","missing":0,...,"total_diff":0}` |
//!
//! The event name is the text label lowercased, so `MISSING`/`missing` and
//! `FIX-DIR`/`fix-dir` cannot be spelled two ways. `SUMMARY` is `summary` in both
//! the diff report and the sync report: a run emits exactly one, so a consumer
//! reads "the last line is the summary" without knowing which command it ran.
//!
//! The fold is over the **label** and over nothing else: it answers *what is
//! this record's machine-readable name?*, and a path the record carries is
//! rendered exactly as it was recorded. It is not one of the crate's path
//! folds — those live in `crate::util` and answer questions about paths — and
//! it is the only case fold in this module.
//!
//! JSON is newline-delimited — one object per line, no enclosing array — so a
//! caller can stream it and still recover the exact ordering the plan applies in.
//! Within one object the keys are *names*: read them by name, never by position.

mod record;

pub use record::Record;

use std::sync::{Arc, Mutex};

use tracing::Level;
use tracing::debug;
use tracing::info;
use tracing::level_filters::STATIC_MAX_LEVEL;

use crate::diff::Diff;
use crate::hash::HashAlg;

/// How stdout records are rendered. Selected by the global `--output` flag.
///
/// The value set and spelling are shared; the possible-value descriptions this
/// binary publishes in `--help` are its own and are handed to the shared CLI
/// flag as data.
pub use girpr_report_core::OutputFormat;
use girpr_report_core::write_record_line;

/// Where a [`Report`] sends each record it emits.
///
/// [`ReportSink::Stdout`] is the production default and prints each rendered
/// line exactly as before. [`ReportSink::Capture`] pushes each [`Record`] into a
/// shared buffer instead, so an in-process caller can assert on the same values
/// a downstream parser would read from stdout. The buffer is an
/// `Arc<Mutex<Vec<_>>>` because `COPY` records are emitted from rayon workers
/// under a separate emit lock — a thread-local would silently drop them. A
/// clone of a capturing `Report` shares the same buffer.
#[derive(Clone, Debug, Default)]
pub enum ReportSink {
    /// Print every record to stdout (production behaviour).
    #[default]
    Stdout,
    /// Collect every record into a shared buffer instead of printing it.
    Capture(Arc<Mutex<Vec<Record>>>),
}

/// Emits stdout records in the run's chosen [`OutputFormat`].
///
/// Cheap to construct; `&Report` threads through the commands, and where a
/// capturing sink is used a clone shares the same buffer. This is the only
/// writer of stdout in the crate: a command reaches the data plane only by
/// handing a `Record` to [`Report::emit`].
#[derive(Clone, Debug)]
pub struct Report {
    format: OutputFormat,
    sink: ReportSink,
}

impl Report {
    /// A report that prints to stdout (the production path).
    pub fn new(format: OutputFormat) -> Self {
        Self {
            format,
            sink: ReportSink::Stdout,
        }
    }

    /// A report that sends records to `sink` instead of stdout.
    pub(crate) fn with_sink(format: OutputFormat, sink: ReportSink) -> Self {
        Self { format, sink }
    }

    /// Print one record, and log it.
    ///
    /// The `tracing` event is emitted here rather than beside each call site so
    /// that "what was printed" and "what was logged" are the same event, and a
    /// record whose payload has no natural fields of its own still lands in the
    /// log file. Non-terminal records are `debug`: the data plane is the answer,
    /// the log is the narration around it. The terminal record of a run is
    /// `info` instead — see below — under the same `"report"` message and with
    /// the same `event` and `fields` payload, so only the level differs.
    ///
    /// ## Why the terminal record is `info`
    ///
    /// The shared default file level is build-dependent: `debug` in a debug
    /// build, `info` in a release build. A run's last record is the one a log
    /// reader most needs — the `SUMMARY` every command ends with, or `update`'s
    /// sole record — and a release file log at its default level would filter
    /// a `debug` terminal record out entirely, losing the record mirror of the
    /// run's outcome even though the commands' own info `"end"` events (which
    /// carry the outcome counters and are kept) survive. So the terminal
    /// records — label `SUMMARY`, plus `update`, whose label is constructed only
    /// by [`update_summary`] and emitted only by `update`, where it is the one
    /// record of the run — are emitted at `info`, which a release default file
    /// level admits. The same event is then also visible on the default `info`
    /// console as one stderr line per run; `--log-level warn` suppresses the
    /// console copy while the file record is retained.
    ///
    /// ## Why the payload is built conditionally
    ///
    /// `event()` lowercases a string and `fields_json()` builds and serialises a
    /// whole JSON object, and `tracing` evaluates both *before* deciding whether
    /// the event is enabled. At the default `--log-level info` that is a JSON
    /// serialisation per non-terminal record, built and thrown away — on a
    /// `--show-identical` run over 200k files, 200k of them.
    ///
    /// `enabled!` consults the installed subscriber, so the check is against what
    /// *this run* actually logs — which is not the same as the console level. With
    /// `--log-file` the console layer may discard a debug event while the file
    /// layer still wants it (its level is `--log-file-level`, or the shared
    /// build-dependent default above — `debug` in a debug build, `info` in a
    /// release build), and a check against `--log-level` would drop those records
    /// from the log file. A compile-time constant cannot express that either.
    ///
    /// `STATIC_MAX_LEVEL` is checked first so the branch folds away entirely in a
    /// build that has the level compiled out. **Today it never does**: `tracing`
    /// is depended on without a `release_max_level_*` feature, so the ceiling is
    /// `TRACE` in every profile and this term is currently just a cheaper test
    /// ahead of the call. It is kept because it is the term that starts doing the
    /// work the day someone adds such a feature, and because `enabled!` must not
    /// be the only thing standing between a release build and a file log.
    ///
    /// The gate is on *construction*, not on *emission*: whenever the record's
    /// level is enabled the log event is emitted exactly as before, carrying the
    /// same event name and the same fields. `tests/output.rs` pins that at both
    /// ends — the console at `debug` with the file level pinned to `debug`, and
    /// the default levels, where only the terminal record mirrors at `info` in a
    /// release build — so this cannot later be read as "logging was dropped".
    pub fn emit(&self, rec: Record) {
        // girsync logs the structured record, not the rendered line, and the
        // event name is derived here. The sink takes the line; the hook keeps
        // this plane's payload and runs for both sinks.
        let log = || {
            // The terminal record of a run mirrors at `info` so a release
            // build's default file level keeps it; every other record keeps the
            // `debug` gate exactly. `update` is here because it is that
            // command's sole record (see `emit`'s docs).
            if rec.label() == "SUMMARY" || rec.label() == "update" {
                if Level::INFO <= STATIC_MAX_LEVEL && tracing::enabled!(Level::INFO) {
                    info!(event = %rec.event(), fields = %rec.fields_json(), "report");
                }
            } else if Level::DEBUG <= STATIC_MAX_LEVEL && tracing::enabled!(Level::DEBUG) {
                debug!(event = %rec.event(), fields = %rec.fields_json(), "report");
            }
        };
        match &self.sink {
            ReportSink::Stdout => {
                let line = self.render(&rec);
                // Keep `println!`'s broken-pipe policy here: a failed stdout
                // write panics. The shared sink does not choose a policy.
                if let Err(e) = write_record_line(&mut std::io::stdout(), &line, |_| log()) {
                    panic!("failed printing to stdout: {e}");
                }
            }
            ReportSink::Capture(records) => {
                log();
                records.lock().unwrap_or_else(|e| e.into_inner()).push(rec);
            }
        }
    }

    /// The line this record prints in the run's format, without the newline.
    pub fn render(&self, rec: &Record) -> String {
        match self.format {
            OutputFormat::Text => rec.text(),
            OutputFormat::Json => {
                let mut out = String::new();
                rec.write_json(&mut out);
                out
            }
        }
    }
}

/// Emit every record `compare` and `compare-self` report for a [`Diff`], in
/// report order, ending with the summary.
///
/// Each record is handed to `emit` as it is built rather than collected first,
/// so a large `--show-identical` run holds one record at a time. [`Report`]
/// renders them as text or JSON, and printing and asserting go through the same
/// definitions, so what a test states and what a user sees cannot drift apart —
/// there is one definition of a `CHANGED` line, not one in the printer and
/// another in each test.
///
/// ## `why`
///
/// `why` adds a `why=<tag>` field to the `CHANGED` records and changes nothing
/// else — not the record count, not the order, not the summary, and not the exit
/// code, which is computed from [`Diff`] before this function is called.
///
/// It is a parameter rather than a second list of records because the two would
/// have to agree, and two definitions of the same document is the thing this
/// module exists to prevent. `MISSING`, `EXTRA`, `TYPE-CONFLICT` and
/// `CASE-MISMATCH` never carry one: the bucket name is already the explanation,
/// and a tag there would be an invention.
///
/// A `CHANGED` path with no recorded reason prints without the field rather than
/// with an empty one, so `why=` is never a value a parser has to special-case.
///
/// ## `show_identical`
///
/// `show_identical` adds one `IDENTICAL` record per pair that came out equal,
/// each with its own reason, and an `identical=N` field on the `SUMMARY`. It
/// reports what is already in [`Diff::identical`] and computes nothing: the bucket
/// is filled by [`crate::diff::diff_maps`] only when asked, so an unflagged caller
/// has no equal set to print and this flag changes no verdict.
///
/// The field is conditional rather than always present so that an unflagged run
/// stays byte-identical to a run that never passes it. A consumer reading
/// `SUMMARY` must therefore treat `identical` as optional, which is the same
/// treatment `output`-format-dependent fields already get.
pub fn visit_verdict(diff: &Diff, why: bool, show_identical: bool, mut emit: impl FnMut(Record)) {
    for r in &diff.missing {
        emit(Record::path("MISSING", r));
    }
    for r in &diff.extra {
        emit(Record::path("EXTRA", r));
    }
    for r in &diff.changed {
        let mut rec = Record::path("CHANGED", r);
        if why && let Some(tag) = diff.why_tag(r) {
            rec = rec.put("why", tag);
        }
        emit(rec);
    }
    for r in &diff.type_conflict {
        emit(Record::path("TYPE-CONFLICT", r));
    }
    for (a, b) in &diff.case_mismatch {
        emit(Record::pair("CASE-MISMATCH", "<=>", "src", a, "dst", b));
    }
    // The equal set, between the differences and the summary. A directory on both
    // sides is in here too: leaving it out would make the flag's output look
    // arbitrarily partial, and "presence only" is a real answer to "are these in
    // step".
    //
    // Gated on `show_identical` rather than on the bucket being non-empty. The
    // bucket is empty whenever the diff was not asked for it, so the two usually
    // agree — but a caller that fills `Diff::identical` by hand and passes the flag
    // off must get the flag's answer, and a caller that passes the flag on against an
    // empty bucket must get `identical=0` rather than a missing field.
    if show_identical {
        for r in &diff.identical {
            let mut rec = Record::path("IDENTICAL", r);
            if why && let Some(tag) = diff.why_tag(r) {
                rec = rec.put("why", tag);
            }
            emit(rec);
        }
    }
    let mut summary = Record::keyed("SUMMARY")
        .put("missing", diff.missing.len())
        .put("extra", diff.extra.len())
        .put("changed", diff.changed.len())
        .put("type_conflict", diff.type_conflict.len())
        .put("case_mismatch", diff.case_mismatch.len());
    if show_identical {
        summary = summary.put("identical", diff.identical.len());
    }
    // `total_diff` last and last-but-one in the meaning too: it counts differences
    // only, so `identical` never reaches it.
    emit(summary.put("total_diff", diff.total()));
}

/// The records [`visit_verdict`] emits, collected into a `Vec`.
///
/// The collecting adapter for callers that read the document as a list — the
/// tests and library users — while the commands stream it record by record.
/// Both forms come from [`visit_verdict`], so they cannot disagree.
pub fn verdict(diff: &Diff, why: bool, show_identical: bool) -> Vec<Record> {
    let mut out = Vec::new();
    visit_verdict(diff, why, show_identical, |rec| out.push(rec));
    out
}

/// The one record `update` reports: what the folder holds now, under the
/// algorithms this run computed.
///
/// `dir` leads the text line and is a named field in JSON, so a caller reading
/// either can attribute the counts.
pub fn update_summary(
    dir: &std::path::Path,
    files: usize,
    dirs: usize,
    algos: &[HashAlg],
) -> Record {
    // Rendered by name, so the reported field is the spellings the user typed and
    // not whatever a `HashAlg` happens to serialise as.
    Record::positional("update", "dir", &dir.display().to_string())
        .put("files", files)
        .put("dirs", dirs)
        .put(
            "algos",
            algos.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// The leading field is named for what it is. `update` reports a directory,
    /// and `dir` in JSON is worth a constructor rather than reusing `path` for a
    /// path that is not one.
    #[test]
    fn a_leading_field_is_named_for_what_it_holds() {
        let rec = update_summary(&PathBuf::from("C:/w"), 3, 2, &[HashAlg::Md5]);
        assert_eq!(
            rec.json(),
            json!({"event": "update", "dir": r"C:/w", "files": 3, "dirs": 2,
                   "algos": ["md5"]})
        );
    }

    /// A path with a quote or a backslash must not break the JSON. It is escaped
    /// by the encoder, and the text form is unaffected because it never quotes.
    #[test]
    fn json_escapes_what_text_leaves_bare() {
        let rec = Record::path("COPY", r#"a"b\c.txt"#);
        assert_eq!(rec.text(), r#"COPY a"b\c.txt"#);
        assert_eq!(rec.json(), json!({"event": "copy", "path": r#"a"b\c.txt"#}));
    }
}
