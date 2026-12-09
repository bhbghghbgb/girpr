//! This program's retry driver, backed by the shared loop mechanics.
//!
//! The caller owns the classifier — a retcode table, an HTTP status rule, a
//! file-level failure — and answers [`Retry`] (or [`RetryState`], when work must
//! be carried across attempts) per attempt. This module maps those answers onto
//! the shared driver's steps, chooses this program's jitter and zero-wait mode,
//! and words the retained error in `anyhow` terms. The attempt loop, the wait
//! rule and the sleep hook itself come from the shared leaf.
//!
//! A retry may need to keep work across attempts (a scratch buffer, a byte
//! counter, a partially written file). [`RetryState`] and [`retry_state`] hand
//! that state to each attempt by value and take it back on a retry, so the
//! attempt future owns it while it runs. The loop holds the pending state in a
//! local slot; the driver is sequential, so no synchronization is needed.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use girpr_retry::{
    BudgetedSleep, DelaySequence, RealSleep, Schedule, SleepBudget, ZeroSleep, retry_after_delay,
};
use girpr_retry_driver::{Driver, Failure, Step};

/// What waits between attempts.
///
/// [`BackoffPolicy::real`] is production: `backoff`'s exponential schedule with
/// ±50 % jitter, so loops that start together de-synchronise through the random
/// spread instead of through a deterministic salt. [`BackoffPolicy::none`] is
/// for tests that count attempts rather than durations. Both the schedule and
/// the sleeper come from the shared leaf; this program only chooses the jitter
/// and the zero-wait mode.
#[derive(Clone, Debug)]
pub struct BackoffPolicy {
    schedule: Schedule,
    sleeper: Arc<BudgetedSleep>,
}

impl BackoffPolicy {
    /// Production: exponential waits with ±50 % jitter, from one second up to a
    /// thirty-second ceiling.
    pub fn real() -> Self {
        Self {
            schedule: Schedule::exponential(
                Duration::from_secs(1),
                2.0,
                0.5,
                Duration::from_secs(30),
            ),
            sleeper: Arc::new(BudgetedSleep::new(Arc::new(RealSleep), None)),
        }
    }

    /// Tests: retry with no wait, so an attempt count can be asserted without
    /// spending the delay.
    pub fn none() -> Self {
        Self {
            schedule: Schedule::zero(),
            sleeper: Arc::new(BudgetedSleep::new(Arc::new(ZeroSleep), None)),
        }
    }

    /// A policy built from explicit parts. Test-only: lets a caller put a real
    /// sleeper under a zero schedule so an injected `Retry-After` wait is the
    /// only delay a request can spend.
    #[cfg(test)]
    pub(crate) fn with_parts(schedule: Schedule, sleeper: Arc<dyn girpr_retry::Sleep>) -> Self {
        Self {
            schedule,
            sleeper: Arc::new(BudgetedSleep::new(sleeper, None)),
        }
    }

    /// A copy of this policy whose waits share a fresh `total` budget.
    ///
    /// Clones of the returned policy share *one* allowance, so an outer retry
    /// loop and every inner loop it starts draw from the same cap instead of
    /// each paying for a full schedule. Attempt counts and the decision to skip
    /// the wait after the last attempt are untouched: only the granted sleeps
    /// shrink. The caller scopes the copy to one logical operation.
    pub fn with_budget(&self, total: Duration) -> Self {
        Self {
            schedule: self.schedule.clone(),
            sleeper: Arc::new(self.sleeper.with_budget(SleepBudget::new(total))),
        }
    }

    /// A fresh delay sequence for one loop. Each `retry`/`retry_state` call
    /// needs its own instance because a backoff policy is stateful.
    fn build(&self) -> DelaySequence {
        self.schedule.build()
    }
}

/// One attempt's answer, when the attempt has no state to carry forward.
// `Retry` is the loop's answer and `Retry::Retry` is its natural third variant
// beside `Done` and `Fatal`. The module is private, so this name is internal,
// but the repetition is deliberate: renaming the variant would churn every
// call site for a lint about a name that already reads as intended.
#[allow(clippy::enum_variant_names)]
pub enum Retry<T> {
    /// The attempt succeeded.
    Done(T),
    /// The answer is final; an identical retry will be answered identically.
    Fatal(anyhow::Error),
    /// The attempt failed transiently. Worth another try after the normal
    /// backoff.
    Retry(anyhow::Error),
    /// The attempt failed transiently and the responder asked for a specific
    /// next wait. The delay is already parsed and bounded by the shared leaf.
    RetryAfter(Duration, anyhow::Error),
}

/// One attempt's answer, with the state the next attempt should start from.
///
/// The variant carries the state so the attempt future can own it rather than
/// borrow it out of the loop.
pub enum RetryState<T, S> {
    /// The attempt succeeded.
    Done(T),
    /// The answer is final; an identical retry will be answered identically.
    Fatal(anyhow::Error),
    /// The attempt failed transiently; `state` is where the next one starts.
    Retry(S, anyhow::Error),
    /// A transient failure carrying state and the responder's bounded next
    /// wait.
    RetryAfter(S, Duration, anyhow::Error),
}

/// Read the responder's bounded `Retry-After` from a response, if any.
///
/// The parse and the ceiling live in `girpr-retry`; this site only names the
/// header. An absent, malformed or excessive value yields `None`, which leaves
/// the local backoff in charge.
pub fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    retry_after_delay(
        resp.headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        girpr_retry::RETRY_AFTER_MAX,
    )
}

/// Classify a failed `send()` and keep its error chain.
///
/// The `reqwest` error becomes the source under `context`, so diagnostics see
/// the transport cause instead of a flattened string. Two kinds are decided
/// by the request and client configuration rather than by the moment: a
/// builder error (the request could not be built, for example an unparseable
/// URL) and a redirect-policy error (the redirect chain did not settle). An
/// identical retry is answered identically for both, so they are not worth
/// another attempt. Every other send failure — connect, timeout, request —
/// may change on a fresh attempt and stays retryable.
///
/// Returns the chained error and whether it is worth retrying.
pub(crate) fn send_failure(error: reqwest::Error, context: String) -> (anyhow::Error, bool) {
    let retryable = !(error.is_builder() || error.is_redirect());
    (anyhow::Error::new(error).context(context), retryable)
}

/// The refusal error for a response whose status is not a success, or `None`
/// when the status is one.
///
/// Success means the whole 2xx class, on every route: a redirect-class
/// status that reaches the caller (a `3xx` with no `Location` to follow) is
/// not a usable body and is refused here exactly like a client or server
/// error, instead of being handed to the body parser. For client and server
/// errors the transport's own status error stays chained under `context`;
/// a redirect-class refusal has no such transport error, so the context line
/// — which names the status and the url — is the error itself. Whether the
/// status is worth another attempt stays the caller's classifier.
pub(crate) fn status_failure(resp: &reqwest::Response, context: String) -> Option<anyhow::Error> {
    if resp.status().is_success() {
        return None;
    }
    Some(match resp.error_for_status_ref() {
        Err(e) => anyhow::Error::new(e).context(context),
        Ok(_) => anyhow::anyhow!(context),
    })
}

/// Build a transient answer, attaching the server's wait when it has one.
pub fn retry_with<T>(error: anyhow::Error, delay: Option<Duration>) -> Retry<T> {
    match delay {
        Some(delay) => Retry::RetryAfter(delay, error),
        None => Retry::Retry(error),
    }
}

/// Build a state-carrying transient answer with the same delay rule.
pub fn retry_state_with<T, S>(
    state: S,
    error: anyhow::Error,
    delay: Option<Duration>,
) -> RetryState<T, S> {
    match delay {
        Some(delay) => RetryState::RetryAfter(state, delay, error),
        None => RetryState::Retry(state, error),
    }
}

/// Run `attempt` up to `attempts` times.
///
/// - `Done` returns immediately;
/// - `Fatal` returns immediately, without another attempt;
/// - `Retry` waits for the policy's backoff and continues;
/// - after the last attempt, the last retry error is returned with
///   `after {attempts} attempts` as its context.
///
/// The wait is taken between attempts only: exhausting the attempts does not
/// pay for a wait before returning. The transient/permanent decision stays
/// here, at the caller's seam; the shared leaf only drives the loop.
pub async fn retry<T, F, Fut>(
    attempts: u32,
    backoff: &BackoffPolicy,
    mut attempt: F,
) -> anyhow::Result<T>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Retry<T>>,
{
    let mut delays = backoff.build();
    Driver::new(attempts, &mut delays, backoff.sleeper.as_ref())
        .drive(
            (),
            |_, _| (),
            move |(), n| {
                let fut = attempt(n);
                async move {
                    match fut.await {
                        Retry::Done(v) => Step::Done(v),
                        Retry::Fatal(e) => Step::Fatal(e),
                        Retry::Retry(e) => Step::Retry((), e),
                        Retry::RetryAfter(d, e) => Step::RetryAfter((), d, e),
                    }
                }
            },
        )
        .await
        .map_err(|failure| match failure {
            Failure::Fatal(e) => e,
            Failure::Exhausted(e) => e.context(format!("after {attempts} attempts")),
            Failure::NoAttempts => anyhow::anyhow!("no attempts"),
        })
}

/// Run `attempt` up to `attempts` times, handing `state` to each attempt and
/// taking it back on a retry.
///
/// The shared driver carries the state in a local slot: an attempt takes it by
/// value and a retry returns the next state, which the driver hands to the
/// following attempt. The loop is sequential — the attempt future is awaited
/// before the slot is refilled — so no lock is needed. A `Done` or `Fatal`
/// answer ends the loop with the state dropped; the waits are the same as
/// [`retry`].
pub async fn retry_state<T, S, F, Fut>(
    attempts: u32,
    backoff: &BackoffPolicy,
    state: S,
    mut attempt: F,
) -> anyhow::Result<T>
where
    F: FnMut(S, u32) -> Fut,
    Fut: Future<Output = RetryState<T, S>>,
{
    let mut delays = backoff.build();
    Driver::new(attempts, &mut delays, backoff.sleeper.as_ref())
        .drive(
            state,
            |_, _| (),
            move |state, n| {
                let fut = attempt(state, n);
                async move {
                    match fut.await {
                        RetryState::Done(v) => Step::Done(v),
                        RetryState::Fatal(e) => Step::Fatal(e),
                        RetryState::Retry(next, e) => Step::Retry(next, e),
                        RetryState::RetryAfter(next, d, e) => Step::RetryAfter(next, d, e),
                    }
                }
            },
        )
        .await
        .map_err(|failure| match failure {
            Failure::Fatal(e) => e,
            Failure::Exhausted(e) => e.context(format!("after {attempts} attempts")),
            Failure::NoAttempts => anyhow::anyhow!("no attempts"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use girpr_retry::{RecordingSleep, Sleep};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The six retry-driver cases, folded into one process so nextest spawns one
    /// test instead of six. Every original assertion and message is kept; a
    /// labelled subcase names the behaviour that failed.
    #[tokio::test]
    async fn retry_driver_contracts() {
        for label in [
            "success_on_the_first_try_stops_immediately",
            "success_after_retries_keeps_the_attempt_numbers",
            "fatal_stops_after_one_attempt",
            "exhausting_the_attempts_returns_the_last_error",
            "state_is_carried_from_one_attempt_to_the_next",
            "a_fatal_state_answer_keeps_its_own_error",
        ] {
            println!("subcase: {label}");
            match label {
                "success_on_the_first_try_stops_immediately" => {
                    let backoff = BackoffPolicy::none();
                    let mut calls = 0;
                    let value = retry(5, &backoff, |_n| {
                        calls += 1;
                        async { Retry::Done(7) }
                    })
                    .await
                    .expect("the first attempt succeeds");
                    assert_eq!(value, 7, "{label}: the returned value");
                    assert_eq!(calls, 1, "{label}: the attempt count");
                }
                "success_after_retries_keeps_the_attempt_numbers" => {
                    let backoff = BackoffPolicy::none();
                    let mut seen = Vec::new();
                    let value = retry(5, &backoff, |n| {
                        seen.push(n);
                        async move {
                            if n < 3 {
                                Retry::Retry(anyhow::anyhow!("attempt {n}"))
                            } else {
                                Retry::Done(n)
                            }
                        }
                    })
                    .await
                    .expect("the third attempt succeeds");
                    assert_eq!(value, 3, "{label}: the returned value");
                    assert_eq!(seen, vec![1, 2, 3], "{label}: the attempt numbers");
                }
                "fatal_stops_after_one_attempt" => {
                    let backoff = BackoffPolicy::none();
                    let mut calls = 0;
                    let err = retry(5, &backoff, |_n| {
                        calls += 1;
                        async { Retry::<()>::Fatal(anyhow::anyhow!("refused")) }
                    })
                    .await
                    .expect_err("a fatal answer is an error");
                    assert_eq!(calls, 1, "a fatal answer must not be attempted again");
                    assert_eq!(err.to_string(), "refused", "{label}: the fatal error");
                }
                "exhausting_the_attempts_returns_the_last_error" => {
                    let backoff = BackoffPolicy::none();
                    let mut calls = 0;
                    let err = retry(5, &backoff, |n| {
                        calls += 1;
                        async move { Retry::<()>::Retry(anyhow::anyhow!("attempt {n}")) }
                    })
                    .await
                    .expect_err("all attempts fail");
                    assert_eq!(calls, 5, "{label}: the attempt count");
                    let chain = format!("{err:#}");
                    assert!(chain.contains("after 5 attempts"), "{chain}");
                    assert!(chain.contains("attempt 5"), "{chain}");
                    assert!(
                        !chain.contains("attempt 4"),
                        "the last error is the one returned: {chain}"
                    );
                }
                "state_is_carried_from_one_attempt_to_the_next" => {
                    let backoff = BackoffPolicy::none();
                    let value = retry_state(
                        5,
                        &backoff,
                        Vec::new(),
                        |mut carried: Vec<u32>, n| async move {
                            carried.push(n);
                            if n < 3 {
                                RetryState::Retry(carried, anyhow::anyhow!("attempt {n}"))
                            } else {
                                RetryState::Done(carried)
                            }
                        },
                    )
                    .await
                    .expect("the third attempt succeeds");
                    assert_eq!(value, vec![1, 2, 3], "{label}: the carried state");
                }
                "a_fatal_state_answer_keeps_its_own_error" => {
                    let backoff = BackoffPolicy::none();
                    let mut calls = 0;
                    let err = retry_state(5, &backoff, 0u32, |n, attempt| {
                        calls += 1;
                        async move {
                            let _ = n;
                            if attempt == 2 {
                                RetryState::<(), u32>::Fatal(anyhow::anyhow!("final"))
                            } else {
                                RetryState::Retry(n, anyhow::anyhow!("again"))
                            }
                        }
                    })
                    .await
                    .expect_err("a fatal answer ends the loop");
                    assert_eq!(err.to_string(), "final", "{label}: the fatal error");
                    // The closure is FnMut and its own counter is not the
                    // loop's; the loop still stops on the fatal answer rather
                    // than exhausting its attempts.
                    assert_eq!(calls, 2, "{label}: the attempt count");
                }
                _ => unreachable!("unhandled subcase: {label}"),
            }
        }
    }

    /// The nested file/chunk pattern: five outer attempts, each with a full
    /// five-attempt inner loop. The sleep hook records durations instead of
    /// waiting, so the two shapes can be compared without spending minutes.
    #[tokio::test]
    async fn nested_retries_share_one_sleep_budget() {
        fn policy(sleeper: Arc<dyn Sleep>) -> BackoffPolicy {
            BackoffPolicy {
                schedule: BackoffPolicy::real().schedule,
                sleeper: Arc::new(BudgetedSleep::new(sleeper, None)),
            }
        }

        async fn nested(backoff: &BackoffPolicy, outer: &AtomicUsize, inner: &AtomicUsize) {
            retry_state(5, backoff, (), |_, n| {
                outer.fetch_add(1, Ordering::Relaxed);
                async move {
                    let failed = retry(5, backoff, |_| {
                        inner.fetch_add(1, Ordering::Relaxed);
                        async { Retry::<()>::Retry(anyhow::anyhow!("down")) }
                    })
                    .await
                    .is_err();
                    assert!(failed, "every inner attempt fails");
                    RetryState::<(), ()>::Retry((), anyhow::anyhow!("outer {n}"))
                }
            })
            .await
            .expect_err("every outer attempt fails");
        }

        // Without a budget the two schedules multiply: 20 inner waits plus 4
        // outer waits, roughly two minutes of pure sleep for one bad file.
        let recorder = Arc::new(RecordingSleep::default());
        let unbounded = policy(recorder.clone() as Arc<dyn Sleep>);
        let outer = AtomicUsize::new(0);
        let inner = AtomicUsize::new(0);
        nested(&unbounded, &outer, &inner).await;
        let sum = |r: &RecordingSleep| r.delays().into_iter().fold(Duration::ZERO, |a, b| a + b);
        let before = sum(&recorder);
        assert_eq!(outer.load(Ordering::Relaxed), 5);
        assert_eq!(inner.load(Ordering::Relaxed), 25);
        assert_eq!(
            recorder.delays().len(),
            24,
            "no wait after the last attempt"
        );
        assert!(
            before > Duration::from_secs(60),
            "unbounded nested sleep: {before:?}"
        );

        // With a budget the same 25 attempts still happen, but the total sleep
        // is capped no matter how deep the nesting goes.
        let recorder = Arc::new(RecordingSleep::default());
        let bounded =
            policy(recorder.clone() as Arc<dyn Sleep>).with_budget(Duration::from_secs(5));
        let outer = AtomicUsize::new(0);
        let inner = AtomicUsize::new(0);
        nested(&bounded, &outer, &inner).await;
        let after = sum(&recorder);
        assert_eq!(
            outer.load(Ordering::Relaxed),
            5,
            "attempt counts are unchanged"
        );
        assert_eq!(
            inner.load(Ordering::Relaxed),
            25,
            "hit counts are unchanged"
        );
        assert_eq!(
            recorder.delays().len(),
            24,
            "no wait after the last attempt"
        );
        assert_eq!(after, Duration::from_secs(5), "the whole budget is spent");
        println!("nested sleep: before={before:?} after={after:?}");
    }

    /// A server-supplied wait reaches the driver through the product adapter,
    /// and the shared sleep budget still caps it: a header can extend or
    /// shorten one wait but can never make a run sleep past its allowance.
    #[tokio::test]
    async fn a_retry_after_answer_reaches_the_driver_and_stays_budgeted() {
        assert!(matches!(
            retry_with::<()>(anyhow::anyhow!("throttled"), Some(Duration::from_millis(7))),
            Retry::RetryAfter(d, _) if d == Duration::from_millis(7)
        ));
        assert!(matches!(
            retry_with::<()>(anyhow::anyhow!("throttled"), None),
            Retry::Retry(_)
        ));
        assert!(matches!(
            retry_state_with::<(), u32>(1, anyhow::anyhow!("throttled"), None),
            RetryState::Retry(1, _)
        ));

        let recorder = Arc::new(RecordingSleep::default());
        let backoff = BackoffPolicy {
            schedule: Schedule::zero(),
            sleeper: Arc::new(BudgetedSleep::new(
                recorder.clone() as Arc<dyn Sleep>,
                Some(SleepBudget::new(Duration::from_secs(2))),
            )),
        };
        let mut attempts = 0;
        let error = retry(5, &backoff, |_| {
            attempts += 1;
            async { retry_with::<()>(anyhow::anyhow!("throttled"), Some(Duration::from_secs(9))) }
        })
        .await
        .expect_err("every attempt is throttled");
        assert_eq!(attempts, 5, "attempt counts are unchanged");
        assert!(
            format!("{error:#}").contains("after 5 attempts"),
            "the published error text is unchanged: {error:#}"
        );
        assert_eq!(
            recorder.delays(),
            vec![
                Duration::from_secs(2),
                Duration::ZERO,
                Duration::ZERO,
                Duration::ZERO
            ],
            "the header delay is clamped by the caller's budget, never slept whole"
        );
    }
}
