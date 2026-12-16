//! The format-agnostic mechanics of installing a logging subscriber.
//!
//! Each project still owns the guard that keeps the non-blocking file writer
//! alive: the repair binary holds a process-global slot and drains it from
//! `flush_log()`, while the two dev tools keep the guard in a struct that drops
//! (or is finished) at the end of the run. Everything up to that guard is
//! assembled here: [`subscriber_for`] builds the console and file layers,
//! opening the file, the non-blocking writer and the file's filter, and
//! joining the two layers into a registry, and [`install_subscriber`] runs
//! the installation sequence around it — reading the environment,
//! resolving the plan and installing the subscriber — so the three
//! installations cannot drift in those mechanics. Saying where the file
//! went stays the caller's one macro line, because its target must be the
//! caller's own constant.
//!
//! None of this decides a program's policy. The choices that are a program's
//! own arrive as [`InstallSpec`] parameters: the wording prefix, any extra
//! console directives, the file's format, how a failed open is worded, and
//! whether a file that could not be opened is cleared from the plan. Console
//! colouring is not a program choice at all: the formatter always emits ANSI
//! styles and the production console writer — an `anstream` adapting stream
//! built by [`install_subscriber`] — decides what the sink can show, while
//! the file layer never emits. The file's timestamped name stays in
//! [`crate::plan`].

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;

use tracing_subscriber::field::RecordFields;
use tracing_subscriber::fmt::format::{DefaultFields, FormatFields, Writer};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::{EnvFilter, Layer as _, fmt};

use tracing_subscriber::util::SubscriberInitExt as _;

use crate::plan::{EnvOptions, LogOptions, LogPlan};

/// Open `path` for appending, creating missing parent directories.
///
/// The file is append-only so two runs against one path do not erase each
/// other. A plan with no file never calls this; a file that cannot be opened is
/// a warning in the caller, not a failure of the run.
///
/// A bare file name has an empty parent (`Path::parent` returns `Some("")`), so
/// there is no directory to create and `create_dir_all` is skipped rather than
/// being asked to make `""`.
pub fn open_log_file(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// One message from a [`NonBlocking`] writer to its worker thread.
#[derive(Debug)]
enum WorkerMsg {
    Line(Vec<u8>),
    Shutdown,
}

/// How many lines may queue ahead of the writer thread before writers block.
///
/// Recommended to be a power of 2 (the bounded channel takes messages, and a
/// formatted record may arrive as several writes, so this counts queued
/// writes, not rendered lines).
const QUEUED_LINE_LIMIT: usize = 128_000;

/// A lossless off-thread writer for a log file.
///
/// `write` enqueues one message for the worker thread: while the worker is
/// alive a full queue blocks the caller rather than dropping the record.
/// Once the worker has stopped — the [`WorkerGuard`] was dropped, or the
/// writer thread panicked — the receiver is gone and there is nowhere to
/// queue, so writes are discarded and reported as written: teardown events
/// emitted after the exit flush must not surface as write failures.
#[derive(Clone, Debug)]
pub struct NonBlocking {
    channel: SyncSender<WorkerMsg>,
}

/// Keeps a [`NonBlocking`] writer's worker thread alive and drains it.
///
/// Dropping the guard queues shutdown behind every line already queued and
/// then joins the worker thread, so the drop returns only once the whole
/// tail has reached the writer, however long the drain takes. A writer
/// whose `write` never returns blocks the drop for just as long: that is
/// the price of the file keeping its whole tail on a normal exit, and a
/// wedged writer wedges any design that promises it.
#[must_use]
#[derive(Debug)]
pub struct WorkerGuard {
    handle: Option<JoinHandle<()>>,
    sender: SyncSender<WorkerMsg>,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        // If the worker thread is gone (it panicked, or the channel
        // disconnected), the send fails at once and the join below returns
        // the thread's failure, which there is nothing left to drain.
        let _ = self.sender.send(WorkerMsg::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Wrap `writer` in a [`NonBlocking`] sink and its [`WorkerGuard`].
///
/// The worker writes each queued message in FIFO order and flushes the
/// writer after each drained batch and once more on shutdown; a failed
/// write loses that message but never stops the drain of the ones behind
/// it. Panics if the worker thread cannot be spawned: without the thread
/// there is no sink to queue into, and thread exhaustion while installing
/// logging is not a degradation a run can carry on through.
#[allow(clippy::expect_used)] // no thread, no sink: see above
pub fn non_blocking<W>(writer: W) -> (NonBlocking, WorkerGuard)
where
    W: Write + Send + 'static,
{
    let (sender, receiver) = sync_channel(QUEUED_LINE_LIMIT);
    let handle = std::thread::Builder::new()
        .name("girpr-log-file-writer".to_string())
        .spawn(move || writer_thread(writer, receiver))
        .expect("spawn the log file writer thread");
    (
        NonBlocking {
            channel: sender.clone(),
        },
        WorkerGuard {
            handle: Some(handle),
            sender,
        },
    )
}

/// The worker thread behind [`non_blocking`]: FIFO writes, a flush per
/// drained batch, and an exit flush once shutdown is reached or every
/// sender has gone.
fn writer_thread<W>(mut writer: W, receiver: Receiver<WorkerMsg>)
where
    W: Write + Send + 'static,
{
    while let Ok(WorkerMsg::Line(line)) = receiver.recv() {
        let _ = writer.write_all(&line);
        let mut shutdown = false;
        loop {
            match receiver.try_recv() {
                Ok(WorkerMsg::Line(line)) => {
                    let _ = writer.write_all(&line);
                }
                Ok(WorkerMsg::Shutdown) => {
                    shutdown = true;
                    break;
                }
                // Empty: flush this batch and block on the next record.
                // Disconnected: the flush below runs, then the `recv` in
                // the loop head reports the disconnect and ends the thread.
                Err(_) => break,
            }
        }
        let _ = writer.flush();
        if shutdown {
            break;
        }
    }
    let _ = writer.flush();
}

impl Write for NonBlocking {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // Blocks while the queue is full (lossless); a disconnected
        // receiver means the worker is gone and the bytes are discarded,
        // as documented on the type.
        let _ = self.channel.send(WorkerMsg::Line(buf.to_vec()));
        Ok(buf.len())
    }

    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.write(buf).map(|_| ())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> fmt::MakeWriter<'a> for NonBlocking {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The three parts of a file sink that every project builds the same way.
///
/// `file` is the plain `File` each program opened, handed to the non-blocking
/// writer (a test may pass a shared buffer instead). The
/// writer is **lossless**: its bounded channel exerts backpressure on the
/// logger when full instead of silently dropping lines, so the file stays the
/// complete record of the run. The trade-off is deliberate — a very verbose
/// run can block a logging caller until the worker drains — and is the reason
/// per-chunk lines are off by default in a release build; an operator who opts
/// into `--log-file-level debug`/`trace` is choosing that backpressure.
/// Dropping the returned guard drains the queue by joining the worker (see
/// [`WorkerGuard`]), so the tail reaches the file before the drop returns,
/// however long the drain takes. The guard is *not* installed or stored here:
/// how long it lives is each project's policy. The filter is the file's level
/// spec with itself as the fallback, so a bad spec is reported once and the
/// file still receives records.
pub fn file_sink<W>(file: W, plan: &LogPlan) -> (NonBlocking, WorkerGuard, EnvFilter)
where
    W: std::io::Write + Send + 'static,
{
    let (writer, guard) = non_blocking(file);
    let filter = crate::filter(&plan.file_filter(), &plan.file_filter());
    (writer, guard, filter)
}

/// The file layer's rendering format.
///
/// The repair binary writes text so a run can be read with `grep`; the two dev
/// tools write JSON lines so a run can be parsed. The choice is the caller's —
/// this crate owns the stack around the layer, not the shape of its records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFormat {
    /// Human-readable lines, with a level, target and message.
    Text,
    /// One JSON object per event, with the event's fields at the top level.
    #[cfg(feature = "json")]
    Json,
}

/// Which span context a JSON file layer renders alongside each event.
///
/// The text formatter's `with_current_span`/`with_span_list` are no-ops, so
/// only the JSON arm consumes these. Callers pass the values their current
/// stack uses rather than relying on an upstream default that could move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanFields {
    /// Render the event's innermost span.
    pub current_span: bool,
    /// Render the event's enclosing span list.
    pub span_list: bool,
}

impl SpanFields {
    /// Neither span field: the text file layer's current output.
    pub const NONE: Self = Self {
        current_span: false,
        span_list: false,
    };
    /// Both span fields: what the JSON formatter already defaults to.
    pub const ALL: Self = Self {
        current_span: true,
        span_list: true,
    };
}

/// Field formatters that render exactly like [`DefaultFields`] under a
/// distinct type name each — the separation between the console and file
/// layers.
///
/// `tracing-subscriber` renders a span's fields once, at span creation, and
/// caches the string in the span's extensions as `FormattedFields<N>`,
/// keyed by the field formatter's type `N`; the first layer to create the
/// span wins and later layers reuse that string verbatim. If the console
/// and text-file layers shared `DefaultFields`, an ANSI-styled console
/// would bake its styles (italic field names, dimmed `=`) into the span
/// fields the file layer then copied despite its own `with_ansi(false)`.
/// A distinct type per layer gives each layer its own cache entry — its
/// own rendering, under its own ANSI setting — with no stripping anywhere.
/// The JSON file arm needs no twin: `.json()` already swaps in
/// `JsonFields`, a different type from either of these.
macro_rules! passthrough_fields {
    ($name:ident) => {
        #[derive(Debug, Default)]
        struct $name;

        impl<'w> FormatFields<'w> for $name {
            fn format_fields<R: RecordFields>(
                &self,
                writer: Writer<'w>,
                fields: R,
            ) -> std::fmt::Result {
                DefaultFields::new().format_fields(writer, fields)
            }
        }
    };
}

passthrough_fields!(ConsoleFields);
passthrough_fields!(FileFields);

/// The console sink's two program-specific choices.
///
/// `writer` is an adapting stderr stream in a binary (see
/// [`install_subscriber`]) and a shared buffer in an in-process test;
/// `filter` is built by the caller because girsync adds its own fixed
/// directives. Neither is a log-file policy, so neither is decided here.
/// Colouring is not a choice either: the layer always emits ANSI styles
/// and the writer decides whether the sink shows them — the production
/// writer adapts them away (or to the wincon API) where the terminal
/// cannot use them, while a test buffer keeps them raw for capture.
pub struct ConsoleSpec<W> {
    /// Where the human-readable layer writes.
    pub writer: W,
    /// What the human-readable layer shows.
    pub filter: EnvFilter,
}

/// Assemble the tracing stack a resolved plan describes, without installing it.
///
/// This is the layer *mechanics* the three programs used to repeat: make the
/// console layer, open the plan's file (when it has one), make the non-blocking
/// sink and its filter, choose the file layer's format, and join the two layers
/// into a registry. What stays at each call site is everything that is policy
/// or ownership: how to open the file and word a failed open, the console's
/// filter, the project's target on the announcement, and — most
/// importantly — how long the returned [`WorkerGuard`] lives. girpr keeps it in
/// a process-global slot that every exit path drains; the tools keep it in a
/// guard that drops or is finished at the end of the run.
///
/// `open_file` is called at most once, only when the plan has a file. It owns
/// both the writer type and the degradation wording, because a program's
/// warning bytes are its own contract. Returning `None` leaves a console-only
/// stack, so a file that cannot be opened never turns into a failed run.
pub fn subscriber_for<W, FW, Open>(
    plan: &LogPlan,
    console: ConsoleSpec<W>,
    format: FileFormat,
    span_fields: SpanFields,
    mut open_file: Open,
) -> (
    impl tracing::Subscriber + Send + Sync + 'static,
    Option<WorkerGuard>,
)
where
    W: for<'a> fmt::MakeWriter<'a> + Send + Sync + 'static,
    FW: std::io::Write + Send + 'static,
    Open: FnMut(&Path) -> Option<FW>,
{
    // The console formatter always emits ANSI styles; whether they reach
    // the sink is the writer's adaptation (production: anstream, built by
    // `install_subscriber`; tests: the raw buffer they passed). Its field
    // formatter is `ConsoleFields`, a
    // type distinct from the file layer's, so span fields are rendered per
    // layer — see the `passthrough_fields` rationale above.
    let console_layer = fmt::layer()
        .with_writer(console.writer)
        .with_ansi(true)
        .with_target(true)
        .fmt_fields(ConsoleFields)
        .with_filter(console.filter);

    let file = plan.file_path().and_then(&mut open_file);
    let mut worker = None;
    let file_layer = file.map(|f| {
        let (nb, guard, filter) = file_sink(f, plan);
        worker = Some(guard);
        // The text formatter has no span toggles; only the JSON arm reads
        // `span_fields`, and it does so explicitly so the bytes are pinned.
        let _ = span_fields;
        match format {
            FileFormat::Text => fmt::layer()
                .with_writer(nb)
                .with_ansi(false)
                .with_target(true)
                .fmt_fields(FileFields)
                .with_filter(filter)
                .boxed(),
            #[cfg(feature = "json")]
            FileFormat::Json => fmt::layer()
                .json()
                .with_writer(nb)
                .with_ansi(false)
                .with_target(true)
                .with_current_span(span_fields.current_span)
                .with_span_list(span_fields.span_list)
                .with_filter(filter)
                .boxed(),
        }
    });

    (
        tracing_subscriber::registry()
            .with(console_layer)
            .with(file_layer),
        worker,
    )
}

/// The choices in a subscriber installation that are a program's own.
///
/// Everything here is spelled out by the caller because it is part of that
/// program's stderr and file bytes: the prefix on environment warnings, any
/// directives the program pins between `RUST_LOG` and its own level, the
/// file layer's format and span fields, the wording of a failed file open,
/// and whether a file that could not be opened is cleared from the returned
/// plan. Console colouring is deliberately not here: it is the production
/// console writer's adaptation, not a program's policy. The guard's
/// ownership is deliberately not here either: [`install_subscriber`] hands
/// the guard back and each program decides how long it lives.
pub struct InstallSpec<'a, F> {
    /// The prefix on each environment warning (`WARN`, or a tool's own name).
    pub env_warning_prefix: &'a str,
    /// Extra console directives pinned ahead of the project's own, which
    /// [`install_subscriber`] always appends last.
    pub extra_console_directives: &'a [&'a str],
    /// The file layer's rendering format.
    pub format: FileFormat,
    /// Which span context a JSON file layer renders.
    pub span_fields: SpanFields,
    /// Render the warning for a file that could not be opened, as one line
    /// without its newline. The path and the opening error are the only
    /// inputs; the wording is the program's own.
    pub open_failure_wording: F,
    /// Clear a file that could not be opened from the returned plan, so
    /// neither announcement names a file the run is not writing to. Programs
    /// whose plan must keep naming the asked-for file pass `false`.
    pub clear_unopened_file: bool,
}

/// What a completed installation hands back to its program.
pub struct InstalledLog {
    /// The resolved plan, with an unopened file cleared when the caller
    /// asked for that.
    pub plan: LogPlan,
    /// The guard keeping the non-blocking file writer alive, when a file
    /// was opened. Returned whether or not the install was accepted; how
    /// long it lives is the program's policy.
    pub guard: Option<WorkerGuard>,
    /// Whether this subscriber became the process-wide default. A second
    /// installation is rejected (and warned about); the guard of a rejected
    /// subscriber never receives an event.
    pub installed: bool,
    /// The console filter that was built, rendered. Handed back so a caller
    /// naming its filter in a start-up event does not build it twice —
    /// rebuilding would repeat the warning a broken `RUST_LOG` already got.
    pub console_filter_text: String,
}

/// The production console writer: stderr behind `anstream`'s adapting
/// stream, built once per install so its choice is captured then.
///
/// Whether formatter ANSI reaches the terminal is `AutoStream`'s decision —
/// tty, `TERM`, `NO_COLOR`/`CLICOLOR*`, and on Windows VT enablement with a
/// wincon-API fallback — the same adaptation clap's own output goes through.
/// Nothing in this workspace hand-checks a terminal. `Mutex` is the
/// `MakeWriter` (it locks per event), which keeps the one adapting stream
/// behind the layer's `Send + Sync` bound.
fn auto_console_writer() -> Mutex<anstream::AutoStream<std::io::Stderr>> {
    Mutex::new(anstream::AutoStream::auto(std::io::stderr()))
}

/// Run one program's log installation up to the guard: read its
/// environment, resolve its plan, build and install the subscriber.
///
/// This is the sequence the three programs used to re-assemble by hand —
/// environment warnings, plan resolution, the layer stack and the guarded
/// install. What differs between programs is policy, and it all arrives
/// through `spec`: the warning prefix and wording, the extra directives,
/// the file format, and whether an unopened file is cleared from the plan.
/// The console is stderr through [`auto_console_writer`]'s adapting stream;
/// no program chooses colouring. Two steps stay with the caller. The guard
/// is returned in [`InstalledLog`] because how long it lives is each
/// program's own: the repair binary registers an accepted install's guard
/// in its process-global slot, and the tools fold theirs into the guard
/// struct they hold for the run. And the log-file announcement stays the
/// caller's one macro line, because its target must be the caller's
/// constant `module_path!()` — see `crate::announce_log_file!`.
///
/// Nothing here fails a run: a file that cannot be opened is warned about
/// on `warnings` and leaves a console-only stack, and a rejected install is
/// reported the same way.
pub fn install_subscriber<F>(
    warnings: &mut dyn Write,
    project: &'static str,
    options: LogOptions,
    spec: InstallSpec<'_, F>,
) -> InstalledLog
where
    F: Fn(&Path, &std::io::Error) -> String,
{
    install_subscriber_with(warnings, project, options, auto_console_writer(), spec)
}

/// [`install_subscriber`]'s mechanics with the console writer explicit.
///
/// The production entry above fixes the writer to the adapting stderr
/// stream; this core exists so this crate's own tests can drive the same
/// sequence against a capture buffer — including the rejected-second-install
/// path, which a process-wide install against real stderr could not observe.
fn install_subscriber_with<W, F>(
    warnings: &mut dyn Write,
    project: &'static str,
    options: LogOptions,
    console_writer: W,
    spec: InstallSpec<'_, F>,
) -> InstalledLog
where
    W: for<'a> fmt::MakeWriter<'a> + Send + Sync + 'static,
    F: Fn(&Path, &std::io::Error) -> String,
{
    let InstallSpec {
        env_warning_prefix,
        extra_console_directives,
        format,
        span_fields,
        open_failure_wording,
        clear_unopened_file,
    } = spec;

    let env = crate::plan::env_options(project);
    emit_env_warnings(warnings, env_warning_prefix, &env);
    let mut plan = LogPlan::resolve(project, options, env);

    // The project's own directive goes last, after any the program pins, so
    // `--log-level` wins its tie — the same filter `LogPlan::console_filter`
    // builds when a program pins nothing extra.
    let own = plan.own_console_directive();
    let mut fixed: Vec<&str> = extra_console_directives.to_vec();
    fixed.push(&own);
    let console_filter = crate::filter::console_filter(plan.rust_log_directives(), &fixed);
    let console_filter_text = console_filter.to_string();

    let mut open_failed = false;
    let (subscriber, guard) = subscriber_for(
        &plan,
        ConsoleSpec {
            writer: console_writer,
            filter: console_filter,
        },
        format,
        span_fields,
        |path| match open_log_file(path) {
            Ok(file) => Some(file),
            Err(e) => {
                let _ = writeln!(warnings, "{}", open_failure_wording(path, &e));
                open_failed = true;
                None
            }
        },
    );

    let installed = match subscriber.try_init() {
        Ok(()) => true,
        Err(e) => {
            warn_subscriber_install(warnings, e);
            false
        }
    };

    if clear_unopened_file && open_failed {
        plan.file = None;
        plan.file_named = false;
    }

    InstalledLog {
        plan,
        guard,
        installed,
        console_filter_text,
    }
}

/// Say where the log file went, or that there is none.
///
/// A macro, not a function, because `tracing` stamps an event's callsite with a
/// *constant* target. Each project scopes its console filter to its own target,
/// so the event has to be stamped with the caller's `module_path!()`; emitting
/// from a plain function here would leave it under `girpr_log`'s target, where
/// the project's filter drops it and the rendered target changes. Expanding at
/// the caller also keeps the callsite's file and line the project's own. Only
/// the wording lives here, so all three projects announce the same thing.
///
/// Invoke after installing the subscriber: `girpr_log::announce_log_file!(plan,
/// module_path!());`.
#[macro_export]
macro_rules! announce_log_file {
    ($plan:expr, $target:expr) => {
        match $plan.file_path() {
            Some(path) => ::tracing::info!(target: $target, "log file: {}", path.display()),
            None => ::tracing::info!(target: $target, "log file: none"),
        }
    };
}

/// Report the warnings found while reading the logging environment.
///
/// `prefix` is the project's own spelling (`WARN` in the product and the
/// mirror, `gircap:` in the capture tool). Passing it in rather than fixing it
/// here is what lets the mechanic be shared while each program's stderr bytes
/// stay unchanged. Like every install warning, this is written straight to the
/// sink rather than emitted as an event: there may be no subscriber yet.
pub fn emit_env_warnings(out: &mut dyn Write, prefix: &str, env: &EnvOptions) {
    for warning in &env.warnings {
        let _ = writeln!(out, "{prefix} {warning}");
    }
}

/// Report a subscriber that could not be installed.
///
/// A second install would silently swallow the file layer, so the run says so
/// rather than pretending to have logged. The text is identical in all three
/// projects; the sink is passed in because the product routes warnings through
/// a buffer in its tests while the dev tools write to stderr.
pub fn warn_subscriber_install(out: &mut dyn Write, error: impl std::fmt::Display) {
    let _ = writeln!(out, "WARN cannot install the tracing subscriber: {error}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{SharedBytes, Targets};
    use std::io::Write;

    /// A scratch directory under the system temp dir, unique per test.
    /// tempfile supplies the random name and its guard removes the tree when
    /// the test ends, however it ends.
    fn scratch_dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("girpr-log-install-{label}-"))
            .tempdir()
            .expect("create scratch directory")
    }

    /// The console layer obeys the filter the caller chose, and a plan with no
    /// file never asks the caller to open one or returns a guard to own.
    #[test]
    fn subscriber_for_scopes_the_console_and_skips_a_fileless_plan() {
        let console = SharedBytes::default();
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions {
                no_log_file: true,
                ..Default::default()
            },
            crate::EnvOptions::default(),
        );
        let (subscriber, worker) = subscriber_for(
            &plan,
            ConsoleSpec {
                writer: console.clone(),
                filter: plan.console_filter(),
            },
            FileFormat::Text,
            SpanFields::NONE,
            |_| -> Option<std::fs::File> { panic!("a plan with no file opens nothing") },
        );
        assert!(worker.is_none(), "no file means no guard");

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "girpr::check", "own line");
            tracing::info!(target: "reqwest::x", "other line");
        });
        let text = String::from_utf8(console.snapshot()).expect("the console writes utf-8");
        assert!(text.contains("own line"), "{text}");
        assert!(!text.contains("other line"), "{text}");
    }

    /// A failed open is the caller's call: it writes its own warning and the
    /// stack stays a working console-only one, with nothing to flush.
    #[test]
    fn subscriber_for_degrades_to_console_only() {
        let console = SharedBytes::default();
        let named = std::path::PathBuf::from("unopenable.log");
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions {
                log_file: Some(named.clone()),
                ..Default::default()
            },
            crate::EnvOptions::default(),
        );
        let mut warnings = Vec::new();
        let mut opens = 0;
        let (subscriber, worker) = subscriber_for(
            &plan,
            ConsoleSpec {
                writer: console.clone(),
                filter: plan.console_filter(),
            },
            FileFormat::Text,
            SpanFields::NONE,
            |path| {
                opens += 1;
                let _ = writeln!(
                    warnings,
                    "WARN disabling file logging ({}): denied",
                    path.display()
                );
                None::<std::fs::File>
            },
        );
        assert_eq!(opens, 1, "the caller opens the file at most once");
        assert!(worker.is_none(), "a failed open leaves no guard to own");
        assert_eq!(
            String::from_utf8(warnings).expect("the warning is utf-8"),
            format!(
                "WARN disabling file logging ({}): denied\n",
                named.display()
            ),
            "the degradation wording belongs to the caller"
        );

        tracing::subscriber::with_default(subscriber, || tracing::info!("still narrated"));
        assert!(
            String::from_utf8(console.snapshot())
                .expect("the console writes utf-8")
                .contains("still narrated")
        );
    }

    /// The text arm keeps the record girpr greps for: level, target, message.
    #[test]
    fn subscriber_for_writes_the_text_file_layer() {
        let dir = scratch_dir("text-stack");
        let path = dir.path().join("run.log");
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions {
                log_file: Some(path.clone()),
                ..Default::default()
            },
            crate::EnvOptions::default(),
        );
        let (subscriber, worker) = subscriber_for(
            &plan,
            ConsoleSpec {
                writer: SharedBytes::default(),
                filter: plan.console_filter(),
            },
            FileFormat::Text,
            SpanFields::NONE,
            |p| open_log_file(p).ok(),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "girpr::logging", "log file: {}", path.display());
        });
        drop(worker.expect("the opened file owns a guard"));

        let body = std::fs::read_to_string(&path).expect("the file was written");
        assert!(
            body.contains("INFO girpr::logging: log file:"),
            "the text layer keeps the target: {body}"
        );
    }

    /// The text file layer never inherits the console's span-field styling.
    ///
    /// Span fields are rendered once at span creation, under the creating
    /// layer's ANSI setting, and cached by field-formatter type. With the
    /// console emitting ANSI (its formatter always does; production sinks
    /// adapt at the writer) and both layers sharing `DefaultFields`, the
    /// file's in-span lines carried the console's italic field names and
    /// dimmed `=` despite the file layer's `with_ansi(false)`. The layers'
    /// distinct field-formatter types (`ConsoleFields`/`FileFields`) keep
    /// separate caches, so this file line is plain while the console line
    /// for the same event is styled — the separation under test.
    #[test]
    fn the_text_file_layer_never_inherits_console_span_styling() {
        let dir = scratch_dir("span-fields");
        let path = dir.path().join("run.log");
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions {
                log_file: Some(path.clone()),
                ..Default::default()
            },
            crate::EnvOptions::default(),
        );
        let console = SharedBytes::default();
        let (subscriber, worker) = subscriber_for(
            &plan,
            ConsoleSpec {
                writer: console.clone(),
                filter: plan.console_filter(),
            },
            FileFormat::Text,
            SpanFields::NONE,
            |p| open_log_file(p).ok(),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "girpr::repair::jobs", "outside event");
            let span = tracing::info_span!(
                target: "girpr::repair::jobs",
                "file",
                seq = 1,
                total = 3,
                path = "x.blk",
            );
            let _entered = span.enter();
            tracing::info!(target: "girpr::repair::jobs", field = 42, "inside event");
        });
        drop(worker.expect("the opened file owns a guard"));

        let body = std::fs::read(&path).expect("the file was written");
        assert!(
            !body.contains(&0x1b),
            "no ESC byte reaches the file layer: {}",
            String::from_utf8_lossy(&body)
        );
        let body = String::from_utf8(body).expect("the file is utf-8");
        assert!(
            body.contains("file{seq=1 total=3 path=\"x.blk\"}:"),
            "the file keeps the span fields, unstyled: {body}"
        );

        let snapshot = console.snapshot();
        let heard = String::from_utf8_lossy(&snapshot);
        assert!(
            heard.contains("\u{1b}[3mseq"),
            "the console capture proves its styling was active: {heard:?}"
        );
    }

    /// The JSON arm keeps one object per event, with a level field. Enabled by
    /// the tools that supply the formatter, so it is tested where it compiles.
    #[cfg(feature = "json")]
    #[test]
    fn subscriber_for_writes_the_json_file_layer() {
        let dir = scratch_dir("json-stack");
        let path = dir.path().join("run.log");
        let plan = crate::LogPlan::resolve(
            "girsync",
            crate::LogOptions {
                log_file: Some(path.clone()),
                ..Default::default()
            },
            crate::EnvOptions::default(),
        );
        let (subscriber, worker) = subscriber_for(
            &plan,
            ConsoleSpec {
                writer: SharedBytes::default(),
                filter: plan.console_filter(),
            },
            FileFormat::Json,
            SpanFields::ALL,
            |p| open_log_file(p).ok(),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "girsync::logging", "a json line");
        });
        drop(worker.expect("the opened file owns a guard"));

        let body = std::fs::read_to_string(&path).expect("the file was written");
        assert!(body.contains("\"level\":\"INFO\""), "{body}");
        assert!(body.contains("\"message\":\"a json line\""), "{body}");
    }

    /// The shared sink is lossless: everything queued before the guard drops
    /// reaches the writer, with no silent drop-counter to go with it.
    #[test]
    fn file_sink_preserves_every_queued_line_on_flush() {
        let bytes = SharedBytes::default();
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions::default(),
            crate::EnvOptions::default(),
        );
        let (mut writer, guard, _filter) = file_sink(bytes.clone(), &plan);
        for i in 0..32 {
            writeln!(writer, "line {i}").expect("queue the line");
        }
        drop(guard);

        let written = String::from_utf8(bytes.snapshot()).expect("the lines are utf-8");
        assert_eq!(written.lines().count(), 32, "no line is dropped: {written}");
    }

    /// Dropping the guard waits for the worker to drain, however long the
    /// writer takes: the drop cannot return while the writer is blocked,
    /// and once the writer proceeds the whole queued tail has landed.
    /// The gate parks the worker in its first write until released, so the
    /// drop structurally cannot return early, however loaded the host is —
    /// the timed check below cannot false-fail. Its window is the
    /// detection bound: held shut well past a second, it fails for a guard
    /// that abandons the drain after a bounded wait instead of joining.
    #[test]
    fn dropping_the_guard_waits_for_a_blocked_writer_to_drain() {
        use std::sync::{Arc, Condvar, Mutex, mpsc};
        use std::time::Duration;

        /// A writer whose every write parks until the gate opens.
        struct GatedWriter {
            bytes: Arc<Mutex<Vec<u8>>>,
            gate: Arc<(Mutex<bool>, Condvar)>,
        }

        impl std::io::Write for GatedWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let (lock, ready) = &*self.gate;
                let mut open = lock.lock().expect("the gate lock is not poisoned");
                while !*open {
                    open = ready.wait(open).expect("the gate lock is not poisoned");
                }
                drop(open);
                self.bytes
                    .lock()
                    .expect("the byte lock is not poisoned")
                    .extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let bytes = Arc::new(Mutex::new(Vec::new()));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions::default(),
            crate::EnvOptions::default(),
        );
        let (mut writer, guard, _filter) = file_sink(
            GatedWriter {
                bytes: Arc::clone(&bytes),
                gate: Arc::clone(&gate),
            },
            &plan,
        );
        let mut expected = String::new();
        for i in 0..16 {
            writeln!(writer, "gated line {i}").expect("queue the line");
            expected.push_str(&format!("gated line {i}\n"));
        }

        let (done_tx, done_rx) = mpsc::channel();
        let dropper = std::thread::spawn(move || {
            drop(guard);
            let _ = done_tx.send(());
        });
        assert!(
            matches!(
                done_rx.recv_timeout(Duration::from_secs(2)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "the guard drop returned while the writer was still blocked"
        );

        {
            let (lock, ready) = &*gate;
            *lock.lock().expect("the gate lock is not poisoned") = true;
            ready.notify_all();
        }
        done_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the guard drop completes once the writer drains");
        dropper.join().expect("the dropper thread finishes");

        let landed = bytes.lock().expect("the byte lock is not poisoned");
        assert_eq!(
            String::from_utf8(landed.clone()).expect("the lines are utf-8"),
            expected,
            "the whole queued tail landed before the drop returned"
        );
    }

    #[test]
    fn open_log_file_creates_parents_and_appends() {
        let dir = scratch_dir("append");
        let path = dir.path().join("nested").join("run.log");

        let mut f = open_log_file(&path).expect("creates the parent directory");
        f.write_all(b"one\n").expect("writes the first line");
        drop(f);

        let mut f = open_log_file(&path).expect("reopens an existing file");
        f.write_all(b"two\n").expect("appends the second line");
        drop(f);

        assert_eq!(
            std::fs::read_to_string(&path).expect("readable"),
            "one\ntwo\n"
        );
    }

    /// The announcement must travel under the caller's target: each project
    /// scopes its console filter to its own target, so an event stamped with
    /// this crate's target would be filtered out of stderr entirely.
    #[test]
    fn the_announcement_keeps_the_callers_target() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let plan = crate::LogPlan::resolve(
            "girpr",
            crate::LogOptions::default(),
            crate::EnvOptions::default(),
        );
        let seen = Targets::default();
        let subscriber = tracing_subscriber::registry().with(seen.clone());
        tracing::subscriber::with_default(subscriber, || {
            crate::announce_log_file!(plan, "girpr::logging");
        });
        assert_eq!(seen.seen(), ["girpr::logging"]);
    }

    #[test]
    fn env_warning_wording_is_chosen_by_the_caller() {
        let env = EnvOptions {
            warnings: vec!["first".into(), "second".into()],
            ..EnvOptions::default()
        };
        let mut out = Vec::new();
        emit_env_warnings(&mut out, "WARN", &env);
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "WARN first\nWARN second\n"
        );

        let mut out = Vec::new();
        emit_env_warnings(&mut out, "gircap:", &env);
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "gircap: first\ngircap: second\n"
        );
    }

    /// The whole installation sequence, driven the way the three programs
    /// drive it: one call per shape, in one process. Only the first call can
    /// install the process-wide subscriber, so the later calls pin the
    /// rejected-install path the same way a second start-up would meet it.
    #[test]
    fn install_subscriber_runs_the_shared_sequence() {
        let dir = scratch_dir("install");
        let blocker = dir.path().join("not_a_dir");
        std::fs::write(&blocker, b"x").expect("blocker file");
        let unopenable = blocker.join("run.log");

        // A program that clears an unopened file from its plan: the warning
        // is its own wording, the plan stops naming the file, and the
        // announcement (under the caller's target) says there is none.
        let console = SharedBytes::default();
        let mut warnings = Vec::new();
        let installed = install_subscriber_with(
            &mut warnings,
            "girpr",
            crate::LogOptions {
                console_level: crate::Level::Info,
                file_level: None,
                log_file: Some(unopenable.clone()),
                no_log_file: false,
            },
            console.clone(),
            InstallSpec {
                env_warning_prefix: "WARN",
                extra_console_directives: &[],
                format: FileFormat::Text,
                span_fields: SpanFields::NONE,
                open_failure_wording: |path: &Path, e: &std::io::Error| {
                    format!("WARN disabling file logging ({}): {e}", path.display())
                },
                clear_unopened_file: true,
            },
        );
        assert!(installed.installed, "the first install is accepted");
        assert!(installed.guard.is_none(), "no file opened, no guard");
        assert_eq!(
            installed.plan.file_path(),
            None,
            "an unopened file is cleared from the plan: {:?}",
            installed.plan
        );
        assert!(!installed.plan.file_named);
        assert_eq!(
            installed.console_filter_text,
            installed.plan.console_filter().to_string(),
            "with nothing pinned, the built filter is the plan's own"
        );
        let warnings = String::from_utf8(warnings).expect("the warnings are utf-8");
        assert!(
            warnings.contains(&format!(
                "WARN disabling file logging ({}): ",
                unopenable.display()
            )),
            "the caller's wording, on the caller's sink:\n{warnings}"
        );
        // The caller's own macro line, as each program writes it after the
        // installation returns.
        crate::announce_log_file!(installed.plan, "girpr::logging");
        let heard = String::from_utf8(console.snapshot()).expect("the console is utf-8");
        assert!(
            heard.contains("girpr::logging") && heard.contains("log file: none"),
            "the announcement keeps the caller's target:\n{heard}"
        );

        // A program that keeps naming the file it asked for, with an extra
        // console directive pinned ahead of its own level. The subscriber
        // is already installed, so this call is rejected and says so.
        let mut warnings = Vec::new();
        let rejected = install_subscriber_with(
            &mut warnings,
            "girsync",
            crate::LogOptions {
                console_level: crate::Level::Info,
                file_level: None,
                log_file: Some(unopenable.clone()),
                no_log_file: false,
            },
            SharedBytes::default(),
            InstallSpec {
                env_warning_prefix: "WARN",
                extra_console_directives: &["redb=warn"],
                format: FileFormat::Text,
                span_fields: SpanFields::NONE,
                open_failure_wording: |path: &Path, e: &std::io::Error| {
                    format!("WARN disabling file logging ({}): {e}", path.display())
                },
                clear_unopened_file: false,
            },
        );
        assert!(!rejected.installed, "a second install is rejected");
        assert!(rejected.guard.is_none(), "no file opened, no guard");
        assert_eq!(
            rejected.plan.file_path(),
            Some(unopenable.as_path()),
            "this program's plan keeps naming the file it asked for"
        );
        assert!(
            rejected.console_filter_text.contains("redb=warn")
                && rejected.console_filter_text.contains("girsync=info"),
            "the pinned directive is ahead of the program's own: {}",
            rejected.console_filter_text
        );
        let warnings = String::from_utf8(warnings).expect("the warnings are utf-8");
        let open_warning = format!("WARN disabling file logging ({}): ", unopenable.display());
        let rejection = "WARN cannot install the tracing subscriber: ";
        assert!(
            warnings.contains(&open_warning),
            "the caller's wording, before any install attempt:\n{warnings}"
        );
        assert!(
            warnings.contains(rejection),
            "the rejection is reported, not swallowed:\n{warnings}"
        );
        assert!(
            warnings.find(&open_warning).expect("the open warning")
                < warnings.find(rejection).expect("the rejection warning"),
            "the failed open is reported before the rejected install:\n{warnings}"
        );

        // An opened file yields its guard even to a rejected install; the
        // caller decides how long it lives.
        let opened_path = dir.path().join("run.log");
        let mut warnings = Vec::new();
        let rejected_open = install_subscriber_with(
            &mut warnings,
            "girpr",
            crate::LogOptions {
                console_level: crate::Level::Info,
                file_level: None,
                log_file: Some(opened_path.clone()),
                no_log_file: false,
            },
            SharedBytes::default(),
            InstallSpec {
                env_warning_prefix: "WARN",
                extra_console_directives: &[],
                format: FileFormat::Text,
                span_fields: SpanFields::NONE,
                open_failure_wording: |path: &Path, e: &std::io::Error| {
                    format!("WARN disabling file logging ({}): {e}", path.display())
                },
                clear_unopened_file: true,
            },
        );
        assert!(!rejected_open.installed);
        assert_eq!(
            rejected_open.plan.file_path(),
            Some(opened_path.as_path()),
            "an opened file keeps its name"
        );
        drop(rejected_open.guard.expect("the opened file owns a guard"));
        assert!(opened_path.exists(), "the file was opened");
    }

    #[test]
    fn the_install_warning_keeps_its_text() {
        let mut out = Vec::new();
        warn_subscriber_install(&mut out, "already set");
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "WARN cannot install the tracing subscriber: already set\n"
        );
    }
}
