//! The one run-wide budget for manifest-sized bodies.
//!
//! Latest, local, patch and persistent manifests are fetched under the same
//! `try_join!` in the plan phase. A single four-wide cap is kept, but it is
//! split into two reserved pools: required branches (latest + persistent)
//! take slots from one, best-effort branches (local reuse + patch deletes)
//! from the other. A burst of best-effort blobs can therefore never consume
//! the slots a required manifest needs. The default peak is the four bodies
//! the latest/local fan-outs already allowed; [`ManifestBudget::with_permits`]
//! is the knob for a run that wants a different split.
//!
//! A permit is held for the fetch and its decode, and a small atomic pair
//! records the largest in-flight body total seen by the budget. That figure is
//! observability for tests and diagnostics: the count pools are the bound, and
//! the byte charge is only as honest as the caller's size hint (callers clamp
//! the server-reported size before charging it). Charging saturates at
//! `usize::MAX` instead of wrapping, and each permit records the amount it
//! actually added, so release subtracts exactly what its charge added however
//! large the hints were.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The unchanged peak: four manifest bodies in flight across the whole run.
pub const MAX_MANIFEST_CONCURRENCY: usize = 4;
/// Slots reserved for fetches a run cannot complete without.
const REQUIRED_SLOTS: usize = 2;
/// Slots reserved for best-effort fetches; a full pool here never delays a
/// required fetch.
const BEST_EFFORT_SLOTS: usize = 2;

/// Which reserved pool a manifest fetch charges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestPriority {
    /// Latest chunk manifests and the three persistent descriptors.
    Required,
    /// Local reuse manifests and patch-build delete manifests.
    BestEffort,
}

/// A run-wide manifest budget, cloned into every fan-out of that run.
#[derive(Clone)]
pub struct ManifestBudget {
    required: Arc<Semaphore>,
    best_effort: Arc<Semaphore>,
    required_capacity: usize,
    best_effort_capacity: usize,
    in_flight_bytes: Arc<AtomicUsize>,
    peak_bytes: Arc<AtomicUsize>,
}

impl ManifestBudget {
    /// Four slots, split evenly between required and best-effort branches.
    pub fn new() -> Self {
        Self::with_permits(REQUIRED_SLOTS, BEST_EFFORT_SLOTS)
    }

    /// Explicit pool sizes. Both are floored at one so a caller cannot build a
    /// budget that can never make progress.
    pub fn with_permits(required: usize, best_effort: usize) -> Self {
        let required = required.max(1);
        let best_effort = best_effort.max(1);
        Self {
            required: Arc::new(Semaphore::new(required)),
            best_effort: Arc::new(Semaphore::new(best_effort)),
            required_capacity: required,
            best_effort_capacity: best_effort,
            in_flight_bytes: Arc::new(AtomicUsize::new(0)),
            peak_bytes: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// How many fetches of this class can be in flight at once.
    pub fn capacity(&self, priority: ManifestPriority) -> usize {
        match priority {
            ManifestPriority::Required => self.required_capacity,
            ManifestPriority::BestEffort => self.best_effort_capacity,
        }
    }

    /// Hold a slot until the fetch (and its decode) finishes. The semaphores
    /// are owned by this value and never closed; a closed one is treated as
    /// "no permit", the same defensive answer the budget used before.
    ///
    /// `body_bytes` is the caller's size hint for the body about to be
    /// fetched, not a measurement of the bytes that land: the pools bound how
    /// many fetches run at once, and the hint only feeds the in-flight/peak
    /// accounting. The charge saturates rather than wrapping, so an absurd
    /// hint cannot make the recorded total small again.
    pub async fn acquire(
        &self,
        priority: ManifestPriority,
        body_bytes: usize,
    ) -> Option<ManifestPermit> {
        let pool = match priority {
            ManifestPriority::Required => &self.required,
            ManifestPriority::BestEffort => &self.best_effort,
        };
        let permit = pool.clone().acquire_owned().await.ok()?;
        let charged_bytes = charge_bytes(&self.in_flight_bytes, &self.peak_bytes, body_bytes);
        Some(ManifestPermit {
            slot: Some(permit),
            charged_bytes,
            in_flight_bytes: Arc::clone(&self.in_flight_bytes),
        })
    }

    /// Largest in-flight body total observed so far.
    pub fn peak_bytes(&self) -> usize {
        self.peak_bytes.load(Ordering::Relaxed)
    }

    /// Bodies currently in flight, for tests that assert a slot was released.
    pub fn in_flight_bytes(&self) -> usize {
        self.in_flight_bytes.load(Ordering::Relaxed)
    }
}

impl Default for ManifestBudget {
    fn default() -> Self {
        Self::new()
    }
}

/// Add `body_bytes` to the in-flight counter, saturating at `usize::MAX`
/// rather than wrapping, record the new total in the peak, and return the
/// amount actually added. The return value can be smaller than `body_bytes`
/// only when the counter saturated; the permit stores it so dropping the
/// permit subtracts exactly what this charge added.
fn charge_bytes(in_flight: &AtomicUsize, peak: &AtomicUsize, body_bytes: usize) -> usize {
    let mut current = in_flight.load(Ordering::Relaxed);
    loop {
        let desired = current.saturating_add(body_bytes);
        match in_flight.compare_exchange_weak(
            current,
            desired,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => {
                peak.fetch_max(desired, Ordering::Relaxed);
                return desired - current;
            }
            Err(actual) => current = actual,
        }
    }
}

/// One charged slot. Dropping it releases both the semaphore permit and the
/// byte accounting, including on cancellation.
pub struct ManifestPermit {
    slot: Option<OwnedSemaphorePermit>,
    /// The amount this permit's charge actually added to the in-flight
    /// counter; smaller than the caller's hint only when the counter
    /// saturated, so release is the exact inverse of the charge.
    charged_bytes: usize,
    in_flight_bytes: Arc<AtomicUsize>,
}

impl ManifestPermit {
    /// Release the concurrency slot now that the fetch is done, while keeping
    /// the byte charge alive. The charge stays with the fetched value until it
    /// is consumed, so a decoded body buffered in a `FuturesOrdered` remains
    /// charged to the budget without holding a slot a sibling still needs.
    pub fn release_slot(&mut self) {
        // Dropping the owned permit returns this slot to the reserved pool.
        self.slot = None;
    }
}

impl Drop for ManifestPermit {
    fn drop(&mut self) {
        self.in_flight_bytes
            .fetch_sub(self.charged_bytes, Ordering::Relaxed);
        // The semaphore slot field drops with `self`.
    }
}

/// A fetched manifest-sized value that carries its budget permit until it is
/// consumed. Bytes retained in a `FuturesOrdered` result buffer stay charged;
/// the concurrency slot is freed as soon as the fetch completes so a waiting
/// sibling can start.
pub struct Budgeted<T> {
    pub value: T,
    permit: Option<ManifestPermit>,
}

impl<T> Budgeted<T> {
    /// Pair a fetched value with the permit charged for its body. `None` means
    /// the budget's semaphore was closed and the fetch ran uncharged, as before.
    pub fn new(value: T, permit: Option<ManifestPermit>) -> Self {
        Self { value, permit }
    }

    /// Free the concurrency slot without dropping the byte charge.
    pub fn release_slot(&mut self) {
        if let Some(permit) = self.permit.as_mut() {
            permit.release_slot();
        }
    }

    /// Consume the value, dropping the permit and returning its bytes to the
    /// budget.
    pub fn into_inner(self) -> T {
        self.value
    }
}

impl<T: fmt::Debug> fmt::Debug for Budgeted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Budgeted")
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

impl<T> Deref for Budgeted<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn best_effort_slots_cannot_take_the_required_ones() {
        let budget = ManifestBudget::new();
        let mut optional = Vec::new();
        for _ in 0..budget.capacity(ManifestPriority::BestEffort) {
            optional.push(
                budget
                    .acquire(ManifestPriority::BestEffort, 1024)
                    .await
                    .expect("a best-effort slot is free"),
            );
        }
        // The optional pool is full but a required fetch can still start.
        let required = budget
            .acquire(ManifestPriority::Required, 2048)
            .await
            .expect("the required pool is reserved");
        assert_eq!(budget.in_flight_bytes(), 1024 * 2 + 2048);
        assert_eq!(budget.peak_bytes(), 1024 * 2 + 2048);
        drop(required);
        drop(optional);
        assert_eq!(budget.in_flight_bytes(), 0);
    }

    #[tokio::test]
    async fn total_in_flight_never_exceeds_the_four_slot_peak() {
        let budget = ManifestBudget::new();
        let mut held = Vec::new();
        for priority in [ManifestPriority::Required, ManifestPriority::BestEffort] {
            for _ in 0..budget.capacity(priority) {
                held.push(budget.acquire(priority, 4096).await.expect("a slot"));
            }
        }
        assert_eq!(held.len(), MAX_MANIFEST_CONCURRENCY);
        assert_eq!(budget.peak_bytes(), MAX_MANIFEST_CONCURRENCY * 4096);
        // A fifth fetch of either class waits; it is not granted here.
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                budget.acquire(ManifestPriority::BestEffort, 4096),
            )
            .await
            .is_err()
        );
    }

    /// A buffered result keeps its byte charge after its concurrency slot is
    /// freed, so a waiting fetch of the same class can start while the retained
    /// body is still charged. Consuming the value returns the bytes.
    #[tokio::test]
    async fn releasing_the_slot_keeps_the_buffered_body_charged() {
        let budget = ManifestBudget::new();
        let first = budget
            .acquire(ManifestPriority::Required, 1024)
            .await
            .expect("a required slot");
        let second = budget
            .acquire(ManifestPriority::Required, 2048)
            .await
            .expect("the other required slot");
        // The first fetch finished: its body stays buffered with its charge,
        // but its slot is freed so the next descriptor can start.
        let mut buffered = Budgeted::new((), Some(first));
        buffered.release_slot();

        let third = budget
            .acquire(ManifestPriority::Required, 4096)
            .await
            .expect("the slot released by the buffered fetch");
        assert_eq!(budget.in_flight_bytes(), 1024 + 2048 + 4096);
        assert_eq!(budget.peak_bytes(), 1024 + 2048 + 4096);

        // Consuming the buffered value drops only its own charge.
        buffered.into_inner();
        assert_eq!(budget.in_flight_bytes(), 2048 + 4096);
        drop(second);
        drop(third);
        assert_eq!(budget.in_flight_bytes(), 0);
    }

    /// An absurd size hint saturates the counters instead of wrapping them
    /// back to a small total, and every permit releases exactly the amount
    /// its own charge added, in either drop order.
    #[tokio::test]
    async fn saturating_charge_never_wraps_and_releases_symmetrically() {
        let budget = ManifestBudget::new();
        let big = budget
            .acquire(ManifestPriority::Required, usize::MAX)
            .await
            .expect("a required slot");
        assert_eq!(budget.in_flight_bytes(), usize::MAX);
        assert_eq!(budget.peak_bytes(), usize::MAX);
        let small = budget
            .acquire(ManifestPriority::Required, 1024)
            .await
            .expect("the other required slot");
        // Saturated, not wrapped back to 1023.
        assert_eq!(budget.in_flight_bytes(), usize::MAX);
        assert_eq!(budget.peak_bytes(), usize::MAX);
        // The second charge added nothing (the counter was already at the
        // ceiling), so dropping it changes nothing.
        drop(small);
        assert_eq!(budget.in_flight_bytes(), usize::MAX);
        drop(big);
        assert_eq!(budget.in_flight_bytes(), 0);

        // The same bound reached from the other order: the large charge adds
        // only the headroom the small one left, and drops unwind in reverse.
        let budget = ManifestBudget::new();
        let small = budget
            .acquire(ManifestPriority::Required, 1024)
            .await
            .expect("a required slot");
        let big = budget
            .acquire(ManifestPriority::Required, usize::MAX)
            .await
            .expect("the other required slot");
        assert_eq!(budget.in_flight_bytes(), usize::MAX);
        drop(small);
        assert_eq!(budget.in_flight_bytes(), usize::MAX - 1024);
        drop(big);
        assert_eq!(budget.in_flight_bytes(), 0);
    }
}
