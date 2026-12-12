//! The one indexed bounded join window and the one panic-payload recovery rule.
//!
//! Two mechanics are shared here: a `buffer_unordered` window whose results are
//! restored to their input slots, and the downcast that pulls a panic's own
//! message out of a `Box<dyn Any + Send>` (a caught unwind) or a
//! [`tokio::task::JoinError`] (a lost spawned task). A task label and a fallback
//! string are supplied by the caller, because neither is a leaf decision: a
//! caller's published wording is its own contract.
//!
//! Nothing about failure *meaning* lives here. A caller gets
//! [`JoinOutcome::Failed`] for a failure its work reported and
//! [`JoinOutcome::Lost`] for work that never reported, then applies its own
//! policy — collect the failure, fail the run, stay conservative, or ignore it.
//! The blocking-pool entry point takes a thread-setup hook for the same reason:
//! the caller decides which dispatcher or thread-local guard a pool thread
//! carries, while this leaf owns the one `spawn_blocking` call.

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use futures_util::FutureExt;
use futures_util::stream::{Stream, StreamExt};
use tokio::task::JoinHandle;

/// The fallback used when a caught payload is neither `String` nor `&str`.
///
/// Passed explicitly by each caller: a caller that already publishes a
/// different string keeps its own.
pub const DEFAULT_FALLBACK: &str = "a non-string panic payload";

/// The two strings a lost task's message is spelled with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wording {
    task: String,
    fallback: String,
}

impl Wording {
    /// Bind a task label and a message fallback to one join call.
    pub fn new(task: &str, fallback: &str) -> Self {
        Self {
            task: task.to_string(),
            fallback: fallback.to_string(),
        }
    }
}

/// The payload's own message, when it carries one.
///
/// A caught-unwind box holds the failing task's text only as an erased
/// payload; that text is the reason an operator needs, and it has to be
/// downcast out. `&str` and `String` are the two payloads `panic!` produces.
pub fn panic_text_opt(payload: &(dyn Any + Send)) -> Option<String> {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
}

/// What a caught panic payload carried: its own message, or the caller's
/// fallback marking a payload with none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanicPayload {
    /// The payload's own message, recovered from the erased box.
    Message(String),
    /// Neither `&str` nor `String`: no message to recover, so the caller's
    /// fallback plus the payload's type identity. A type *name* is not
    /// recoverable from an erased payload; the `TypeId` is the strongest
    /// type identity it still carries.
    Unmarked {
        /// The caller's fallback wording.
        fallback: String,
        /// The payload's `TypeId`, as displayed.
        payload_type: String,
    },
}

impl PanicPayload {
    fn from_payload(payload: &(dyn Any + Send), fallback: &str) -> Self {
        match panic_text_opt(payload) {
            Some(message) => PanicPayload::Message(message),
            None => PanicPayload::Unmarked {
                fallback: fallback.to_string(),
                payload_type: format!("{:?}", payload.type_id()),
            },
        }
    }
}

impl std::fmt::Display for PanicPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PanicPayload::Message(message) => f.write_str(message),
            PanicPayload::Unmarked {
                fallback,
                payload_type,
            } => write!(f, "{fallback} (payload type: {payload_type})"),
        }
    }
}

/// Why a blocking-pool task did not return a value: it panicked, or it was
/// cancelled. A cancellation is not a panic and must not be reported as one.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BlockingJoinError {
    /// The task panicked. `payload` is what the panic carried, recovered
    /// from the erased box (see [`PanicPayload`]).
    #[error("the {task} task panicked: {payload}")]
    Panicked {
        /// The caller's label for this kind of task.
        task: String,
        /// What the panic carried.
        payload: PanicPayload,
    },
    /// The task was cancelled before it returned.
    #[error("the {task} task was cancelled: {detail}")]
    Cancelled {
        /// The caller's label for this kind of task.
        task: String,
        /// The runtime's own account of the cancellation.
        detail: String,
    },
}

/// The typed failure of one panicked task, payload recovered.
///
/// **The panic's own text is the reason an operator needs.** A payload that
/// is neither `&str` nor `String` has no message to recover; it is marked
/// with the caller's fallback plus its type identity (see [`PanicPayload`]).
pub fn panic_failure(payload: &(dyn Any + Send), wording: &Wording) -> BlockingJoinError {
    BlockingJoinError::Panicked {
        task: wording.task.clone(),
        payload: PanicPayload::from_payload(payload, &wording.fallback),
    }
}

/// The typed failure behind a [`tokio::task::JoinError`].
///
/// **`JoinError`'s `Display` uses the runtime's generic task label, not the
/// caller's wording, and carries no payload text at all for a non-string
/// payload.** A cancellation is not a panic and must not be reported as one.
pub fn join_failure_error(error: tokio::task::JoinError, wording: &Wording) -> BlockingJoinError {
    if !error.is_panic() {
        return BlockingJoinError::Cancelled {
            task: wording.task.clone(),
            detail: error.to_string(),
        };
    }
    let payload = error.into_panic();
    panic_failure(payload.as_ref(), wording)
}

/// The payload classification rendered: the payload's own message, or the
/// caller's fallback marking one with none.
pub fn panic_text(payload: &(dyn Any + Send), fallback: &str) -> String {
    PanicPayload::from_payload(payload, fallback).to_string()
}

/// A caught payload's message with the task label attached.
pub fn panic_message(payload: &(dyn Any + Send), wording: &Wording) -> String {
    panic_failure(payload, wording).to_string()
}

/// The most useful text a [`tokio::task::JoinError`] carries.
///
/// This is [`join_failure_error`] rendered. **`JoinError`'s `Display` uses
/// the runtime's generic task label, not the caller's wording, and carries
/// no payload text at all for a non-string payload.** A cancellation is not
/// a panic and must not be reported as one.
pub fn join_failure(error: tokio::task::JoinError, wording: &Wording) -> String {
    join_failure_error(error, wording).to_string()
}

/// What became of one item in a join.
///
/// `Failed` is the work saying what went wrong; `Lost` is the window saying no
/// work reported. `Lost` carries the recovered payload in `why` when there was
/// one; `why: None` is the defensive case of a slot no future ever reported.
#[derive(Debug, PartialEq, Eq)]
pub enum JoinOutcome<E> {
    /// The task returned a failure of its own.
    Failed(E),
    /// The task did not return a result at all.
    Lost { why: Option<String> },
}

/// Run `setup` on a blocking pool thread, then `work`, dropping the guard that
/// `setup` returned only after `work` finishes.
///
/// The dispatcher (and any other thread-local guard) is captured by `setup` at
/// the spawn call site: a pool thread has none of its own. `spawn` is eager, so
/// a caller can start work and await its handle later. This helper does not
/// join, wrap or classify the result — that is the caller's policy.
pub fn spawn_blocking_with<S, G, F, R>(setup: S, work: F) -> JoinHandle<R>
where
    S: FnOnce() -> G + Send + 'static,
    G: 'static,
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _guard = setup();
        work()
    })
}

/// Run `work` on the blocking pool, keeping the cause if it does not return.
pub async fn join_blocking<T, F>(wording: &Wording, work: F) -> Result<T, BlockingJoinError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match spawn_blocking_with(|| (), work).await {
        Ok(value) => Ok(value),
        Err(e) => Err(join_failure_error(e, wording)),
    }
}

/// One lost slot: the recovered payload, logged, at the item's own index.
fn lost_outcome<R, E>(
    i: usize,
    payload: &(dyn Any + Send),
    wording: &Wording,
) -> (usize, Result<R, JoinOutcome<E>>) {
    let why = panic_message(payload, wording);
    let task = &wording.task;
    tracing::error!(item = i, error = %why, "a {task} task did not report");
    (i, Err(JoinOutcome::Lost { why: Some(why) }))
}

/// The bounded window, yielding each `(index, outcome)` as it completes.
///
/// `f` is called once per index and returns that index with its own result. The
/// library bounds how many futures are polled at once (`jobs.max(1)`, so a zero
/// bound is one), and a panic in a buffered future is caught at its boundary
/// and turned into [`JoinOutcome::Lost`] with the payload recovered. A panic
/// that escapes while `f` is *constructing* an item's future is caught the
/// same way, so a misbehaving constructor loses only its own slot instead of
/// aborting the caller polling the stream. A caller that folds as
/// completions arrive keeps its own failure policy and its own cancellation
/// behaviour: dropping this stream drops the buffered futures.
///
/// The index a future returns is checked against the index it was built for.
/// A mismatch is discarded as a [`JoinOutcome::Lost`] at the item's own index
/// (with the returned index named in `why`), never yielded under the returned
/// index: a caller folding by the yielded index can neither panic on an
/// out-of-range value nor overwrite another item's slot, and cannot receive
/// one item's result attributed to another.
fn window<I, R, E, F, Fut>(
    indices: I,
    jobs: usize,
    wording: Wording,
    mut f: F,
) -> impl Stream<Item = (usize, Result<R, JoinOutcome<E>>)>
where
    I: IntoIterator<Item = usize>,
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = (usize, Result<R, E>)> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    futures_util::stream::iter(indices)
        .map(move |i| {
            let wording = wording.clone();
            match std::panic::catch_unwind(AssertUnwindSafe(|| f(i))) {
                Ok(work) => futures_util::future::Either::Left(async move {
                    match AssertUnwindSafe(work).catch_unwind().await {
                        Ok((returned, result)) if returned == i => {
                            (i, result.map_err(JoinOutcome::Failed))
                        }
                        Ok((returned, _discarded)) => {
                            let why = format!(
                                "the {} task returned index {returned} for item {i}; \
                                 its result was discarded",
                                wording.task
                            );
                            tracing::error!(
                                item = i,
                                error = %why,
                                "a {} task returned the wrong index; its result was discarded",
                                wording.task
                            );
                            (i, Err(JoinOutcome::Lost { why: Some(why) }))
                        }
                        Err(payload) => lost_outcome(i, payload.as_ref(), &wording),
                    }
                }),
                Err(payload) => futures_util::future::Either::Right(futures_util::future::ready(
                    lost_outcome(i, payload.as_ref(), &wording),
                )),
            }
        })
        .buffer_unordered(jobs.max(1))
}

/// A sliding `window` over `0..n`.
pub fn join_stream<R, E, F, Fut>(
    n: usize,
    jobs: usize,
    wording: Wording,
    f: F,
) -> impl Stream<Item = (usize, Result<R, JoinOutcome<E>>)>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = (usize, Result<R, E>)> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    window(0..n, jobs, wording, f)
}

/// A sliding `window` over a caller-supplied index iterator.
///
/// An iterator that stops early (for example on fail-fast) lets a caller keep
/// starting no further work once it has seen a failure.
pub fn join_iter<I, R, E, F, Fut>(
    indices: I,
    jobs: usize,
    wording: Wording,
    f: F,
) -> impl Stream<Item = (usize, Result<R, JoinOutcome<E>>)>
where
    I: IntoIterator<Item = usize>,
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = (usize, Result<R, E>)> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    window(indices, jobs, wording, f)
}

/// Write one outcome into its slot, refusing a slot that cannot take it.
///
/// The window already yields only the index each future was built for, so
/// this is the restoration's own guard: an out-of-range index is discarded
/// instead of panicking, and an index whose slot is already filled is
/// discarded instead of overwriting the reported outcome. A discarded
/// outcome is logged; the slot it could not fill keeps whatever it had (an
/// empty slot becomes a [`JoinOutcome::Lost`] with `why: None` when the
/// vector is collected, a filled one keeps its first outcome).
fn store_in_slot<R, E>(
    out: &mut [Option<Result<R, JoinOutcome<E>>>],
    idx: usize,
    outcome: Result<R, JoinOutcome<E>>,
    task: &str,
) {
    match out.get_mut(idx) {
        Some(slot) if slot.is_none() => *slot = Some(outcome),
        Some(_) => {
            tracing::error!(
                item = idx,
                "a {task} task reported an index that was already filled; \
                 the duplicate outcome was discarded"
            );
        }
        None => {
            tracing::error!(
                item = idx,
                "a {task} task reported an out-of-range index; the outcome was discarded"
            );
        }
    }
}

/// Collect a window into a vector in **input order**.
///
/// Completion order is the library's; each result is written into the slot of
/// the index its future was built for. A slot no future reported becomes a
/// [`JoinOutcome::Lost`] with `why: None`, so the caller can still produce a row
/// for that item instead of dropping it.
pub async fn join_indices<R, E, F, Fut>(
    n: usize,
    jobs: usize,
    wording: Wording,
    f: F,
) -> Vec<Result<R, JoinOutcome<E>>>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = (usize, Result<R, E>)> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    let mut out: Vec<Option<Result<R, JoinOutcome<E>>>> = (0..n).map(|_| None).collect();
    let task = wording.task.clone();
    let mut running = window(0..n, jobs, wording, f);
    while let Some((i, outcome)) = running.next().await {
        store_in_slot(&mut out, i, outcome, &task);
    }
    out.into_iter()
        .map(|r| r.unwrap_or(Err(JoinOutcome::Lost { why: None })))
        .collect()
}

/// [`join_indices`] with a shared slice handed to each future.
///
/// A task receives an `Arc<[T]>` and indexes it by its slot, so a caller builds
/// one shared collection instead of cloning an item per future.
pub async fn join_ordered<T, R, E, F, Fut>(
    items: &Arc<[T]>,
    jobs: usize,
    wording: Wording,
    mut f: F,
) -> Vec<Result<R, JoinOutcome<E>>>
where
    T: Send + Sync + 'static,
    F: FnMut(usize, Arc<[T]>) -> Fut,
    Fut: Future<Output = (usize, Result<R, E>)> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    let n = items.len();
    join_indices(n, jobs, wording, |i| f(i, Arc::clone(items))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn wording() -> Wording {
        Wording::new("probe", DEFAULT_FALLBACK)
    }

    #[tokio::test]
    async fn a_panicking_task_reports_its_payload() {
        let handle = tokio::spawn(async { panic!("metadata job exploded") });
        let e = handle.await.expect_err("the task panicked");
        let why = join_failure(e, &wording());
        assert!(why.contains("metadata job exploded"), "{why}");
        assert!(why.contains("the probe task panicked"), "{why}");
    }

    #[tokio::test]
    async fn a_cancelled_task_is_not_reported_as_a_panic() {
        let handle = tokio::spawn(std::future::pending::<()>());
        handle.abort();
        let e = handle.await.expect_err("the task was cancelled");
        let why = join_failure(e, &wording());
        assert!(why.contains("cancelled"), "{why}");
        assert!(!why.contains("panicked"), "{why}");
    }

    #[test]
    fn a_non_string_payload_is_marked_with_its_type() {
        let payload = std::panic::catch_unwind(|| std::panic::panic_any(42u32))
            .expect_err("the payload is not a string");
        let text = panic_text(payload.as_ref(), "custom fallback");
        assert!(
            text.starts_with("custom fallback"),
            "the caller's fallback wording still leads: {text}"
        );
        assert!(
            text.contains("TypeId"),
            "the non-string payload is marked, not silently the fallback: {text}"
        );
        let message = panic_message(payload.as_ref(), &Wording::new("probe", "custom fallback"));
        assert!(
            message.starts_with("the probe task panicked: custom fallback"),
            "{message}"
        );
        assert!(message.contains("TypeId"), "{message}");

        let other = std::panic::catch_unwind(|| std::panic::panic_any(42u64))
            .expect_err("the payload is not a string");
        assert_ne!(
            text,
            panic_text(other.as_ref(), "custom fallback"),
            "different payload types are marked differently"
        );
    }

    #[tokio::test]
    async fn a_non_string_panic_in_a_task_is_marked_in_its_lost_slot() {
        let got = join_indices(2, 1, wording(), |i| async move {
            if i == 0 {
                std::panic::panic_any(42u32);
            }
            (i, Ok::<usize, String>(i))
        })
        .await;
        match &got[0] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("a non-string panic payload"), "{why}");
                assert!(why.contains("TypeId"), "{why}");
            }
            other => panic!("the non-string panic was not lost with its marker: {other:?}"),
        }
        assert_eq!(got[1].as_ref().ok(), Some(&1));
    }

    #[tokio::test]
    async fn results_keep_input_order_and_the_window_bound() {
        let items: Arc<[usize]> = (0..8).collect::<Vec<_>>().into();
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let got = join_ordered(&items, 3, wording(), |i, items| {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis((8 - items[i]) as u64)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                (i, Ok::<usize, String>(items[i] * 2))
            }
        })
        .await;
        let values: Vec<usize> = got
            .into_iter()
            .map(|r| match r {
                Ok(v) => v,
                Err(_) => panic!("no probe task was lost"),
            })
            .collect();
        assert_eq!(values, (0..8).map(|i| i * 2).collect::<Vec<_>>());
        assert_eq!(peak.load(Ordering::SeqCst), 3, "jobs bounds the window");
    }

    #[tokio::test]
    async fn a_zero_bound_still_runs_one_task_at_a_time() {
        let got = join_indices(4, 0, wording(), |i| async move {
            (i, Ok::<usize, String>(i + 1))
        })
        .await;
        let values: Vec<usize> = got.into_iter().map(|r| r.ok().unwrap()).collect();
        assert_eq!(values, vec![1, 2, 3, 4]);
    }

    #[tokio::test]
    async fn a_panicking_item_keeps_its_slot_and_cause() {
        let items: Arc<[usize]> = [0usize, 1, 2].into();
        let got = join_ordered(&items, 2, wording(), |i, items| async move {
            if i == 1 {
                panic!("probe exploded");
            }
            (i, Ok::<usize, String>(items[i] * 10))
        })
        .await;
        assert_eq!(got[0].as_ref().ok(), Some(&0));
        match &got[1] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("probe exploded"), "{why}");
                assert!(why.contains("the probe task panicked"), "{why}");
            }
            _ => panic!("the middle item did not report with its cause"),
        }
        assert_eq!(got[2].as_ref().ok(), Some(&20), "the rest still runs");
    }

    #[tokio::test]
    async fn a_panicking_future_constructor_keeps_its_slot_and_cause() {
        let got = join_indices(3, 2, wording(), |i| {
            if i == 1 {
                panic!("constructor exploded for item 1");
            }
            async move { (i, Ok::<usize, String>(i * 10)) }
        })
        .await;
        assert_eq!(got[0].as_ref().ok(), Some(&0));
        match &got[1] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("constructor exploded for item 1"), "{why}");
                assert!(why.contains("the probe task panicked"), "{why}");
            }
            other => {
                panic!("the item whose constructor panicked was not lost with its cause: {other:?}")
            }
        }
        assert_eq!(got[2].as_ref().ok(), Some(&20), "the rest still runs");
    }

    #[tokio::test]
    async fn a_future_returning_the_wrong_index_is_lost_at_its_own_slot() {
        let got = join_indices(3, 2, wording(), |i| async move {
            let returned = if i == 0 { 1 } else { i };
            (returned, Ok::<usize, String>(i * 10))
        })
        .await;
        match &got[0] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("returned index 1"), "{why}");
                assert!(why.contains("item 0"), "{why}");
            }
            other => panic!("the mislabelling item was not lost at its own slot: {other:?}"),
        }
        assert_eq!(
            got[1].as_ref().ok(),
            Some(&10),
            "item 1 keeps its own result instead of being overwritten by item 0's"
        );
        assert_eq!(got[2].as_ref().ok(), Some(&20));
    }

    #[tokio::test]
    async fn a_future_returning_a_duplicate_index_does_not_overwrite() {
        let got = join_indices(3, 2, wording(), |i| async move {
            let (returned, value) = if i == 2 { (0, 999) } else { (i, i * 10) };
            (returned, Ok::<usize, String>(value))
        })
        .await;
        assert_eq!(
            got[0].as_ref().ok(),
            Some(&0),
            "slot 0 keeps its own result"
        );
        assert_eq!(got[1].as_ref().ok(), Some(&10));
        match &got[2] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("returned index 0"), "{why}");
                assert!(why.contains("item 2"), "{why}");
            }
            other => panic!("the duplicating item was not lost at its own slot: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_future_returning_an_out_of_range_index_does_not_panic() {
        let got = join_indices(3, 2, wording(), |i| async move {
            let returned = if i == 1 { 99 } else { i };
            (returned, Ok::<usize, String>(i * 10))
        })
        .await;
        assert_eq!(got[0].as_ref().ok(), Some(&0));
        match &got[1] {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("returned index 99"), "{why}");
                assert!(why.contains("item 1"), "{why}");
            }
            other => panic!("the out-of-range item was not lost at its own slot: {other:?}"),
        }
        assert_eq!(got[2].as_ref().ok(), Some(&20), "the rest still runs");
    }

    #[tokio::test]
    async fn the_stream_yields_the_input_index_not_the_returned_one() {
        use futures_util::StreamExt;

        let mut stream = std::pin::pin!(join_stream(2, 2, wording(), |i| async move {
            let returned = if i == 0 { 7 } else { i };
            (returned, Ok::<usize, String>(i * 10))
        }));
        let mut items = Vec::new();
        while let Some(item) = stream.next().await {
            items.push(item);
        }
        items.sort_by_key(|(i, _)| *i);
        assert_eq!(items.len(), 2, "every input is yielded exactly once");
        assert_eq!(items[0].0, 0, "the mislabelled item keeps its input index");
        match &items[0].1 {
            Err(JoinOutcome::Lost { why: Some(why) }) => {
                assert!(why.contains("returned index 7"), "{why}");
            }
            other => panic!("the mislabelled item was not lost: {other:?}"),
        }
        assert_eq!(items[1].0, 1);
        assert_eq!(items[1].1.as_ref().ok(), Some(&10));
    }

    #[test]
    fn storing_a_duplicate_or_out_of_range_outcome_never_overwrites_or_panics() {
        let mut out: Vec<Option<Result<usize, JoinOutcome<String>>>> = vec![None, None];
        store_in_slot(&mut out, 0, Ok(10), "probe");
        store_in_slot(&mut out, 0, Ok(99), "probe");
        store_in_slot(&mut out, 99, Ok(1), "probe");
        assert_eq!(
            out[0]
                .as_ref()
                .expect("the first outcome filled it")
                .as_ref()
                .ok(),
            Some(&10),
            "the first outcome keeps the slot"
        );
        assert!(out[1].is_none(), "no other slot was filled");
    }

    #[tokio::test]
    async fn dropping_the_stream_cancels_in_flight_work() {
        use futures_util::StreamExt;
        use std::sync::Arc;

        struct CancelGuard(Arc<AtomicUsize>);
        impl Drop for CancelGuard {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let cancelled = Arc::new(AtomicUsize::new(0));
        let (started_tx, mut started_rx) = futures_channel::mpsc::channel(3);
        let futures_started_tx = started_tx.clone();
        let futures_cancelled = Arc::clone(&cancelled);
        let stream = join_stream(8, 3, wording(), move |i| {
            let guard = CancelGuard(Arc::clone(&futures_cancelled));
            let mut started = futures_started_tx.clone();
            async move {
                let _guard = guard;
                let _ = started.try_send(());
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                (i, Ok::<usize, String>(0))
            }
        });
        drop(started_tx);

        {
            let mut stream = std::pin::pin!(stream);
            tokio::select! {
                _ = stream.next() => panic!("the stream should still be running"),
                _ = async {
                    for _ in 0..3 {
                        started_rx.next().await.expect("a future started");
                    }
                } => {}
            }
        }
        assert_eq!(
            cancelled.load(Ordering::SeqCst),
            3,
            "each in-flight future is cancelled at its await point"
        );
    }

    #[tokio::test]
    async fn a_blocking_join_keeps_the_payload_and_the_value() {
        let why = join_blocking(&wording(), || panic!("blocking work exploded"))
            .await
            .expect_err("the blocking task panicked");
        let why = why.to_string();
        assert!(why.contains("blocking work exploded"), "{why}");
        assert!(why.contains("the probe task panicked"), "{why}");
        assert_eq!(join_blocking(&wording(), || 7).await, Ok(7));
    }

    /// The typed blocking failure renders the wording its string form always
    /// carried, whole-message: the panic arm verbatim, and a cancellation
    /// named as one under the caller's label rather than the runtime's.
    #[tokio::test]
    async fn every_blocking_join_failure_renders_its_established_wording() {
        let panicked = join_blocking(&wording(), || panic!("blocking work exploded"))
            .await
            .expect_err("the blocking task panicked");
        assert_eq!(
            panicked.to_string(),
            "the probe task panicked: blocking work exploded"
        );

        let handle = tokio::spawn(std::future::pending::<()>());
        handle.abort();
        let cancelled = join_failure_error(
            handle.await.expect_err("the task was cancelled"),
            &wording(),
        )
        .to_string();
        // The runtime's own detail names the task by id, which is not a
        // stable literal; the caller's label and the cancellation are.
        assert!(
            cancelled.starts_with("the probe task was cancelled: task ")
                && cancelled.ends_with(" was cancelled"),
            "{cancelled}"
        );
    }

    #[tokio::test]
    async fn the_spawn_setup_guard_outlives_the_work() {
        use std::sync::atomic::AtomicBool;
        let dropped = Arc::new(AtomicBool::new(false));
        let work_dropped = Arc::clone(&dropped);
        let setup_dropped = Arc::clone(&dropped);
        struct Guard(Arc<AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let handle = spawn_blocking_with(
            move || Guard(setup_dropped),
            move || {
                assert!(
                    !work_dropped.load(Ordering::SeqCst),
                    "guard alive during work"
                );
                7
            },
        );
        assert_eq!(handle.await.expect("the blocking work finished"), 7);
        assert!(
            dropped.load(Ordering::SeqCst),
            "the guard was dropped afterwards"
        );
    }
}
