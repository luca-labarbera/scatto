//! Bounded work-stealing queues for the managed scheduler.
//!
//! The reference queue owns only generation-checked task handles. It never
//! dereferences a task payload. Callers must hold the task-table lock while
//! using it and must release that lock before polling generated code.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::worker::WorkerId;

pub(crate) type TaskHandle = i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    Local,
    Injector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueueLengths {
    pub(crate) local: usize,
    pub(crate) injector: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Removal {
    Local(WorkerId),
    Injector,
}

impl QueueLengths {
    pub(crate) fn total(self) -> usize {
        self.local + self.injector
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueError {
    UnknownWorker(WorkerId),
    DuplicateWorker(WorkerId),
    DuplicateHandle(TaskHandle),
    InvalidHandle(TaskHandle),
    CapacityExceeded { injector_capacity: usize },
    TotalCapacityExceeded { capacity: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParkOutcome {
    Woke,
    TimedOut,
}

#[derive(Debug)]
struct ParkState {
    generation: u64,
    waiters: usize,
}

/// Generation-based gate for the TaskTable check-before-park boundary.
#[derive(Debug)]
pub(crate) struct ParkGate {
    state: Mutex<ParkState>,
    changed: Condvar,
}

impl ParkGate {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(ParkState {
                generation: 0,
                waiters: 0,
            }),
            changed: Condvar::new(),
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .generation
    }

    pub(crate) fn notify(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.generation = state.generation.wrapping_add(1);
        self.changed.notify_all();
    }

    pub(crate) fn park_until(&self, generation: u64, timeout: Duration) -> ParkOutcome {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut counted = false;
        loop {
            if state.generation != generation {
                if counted {
                    state.waiters = state.waiters.saturating_sub(1);
                }
                return ParkOutcome::Woke;
            }
            let now = Instant::now();
            if now >= deadline {
                if counted {
                    state.waiters = state.waiters.saturating_sub(1);
                }
                return ParkOutcome::TimedOut;
            }
            if !counted {
                state.waiters = state.waiters.saturating_add(1);
                counted = true;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }

    #[cfg(test)]
    pub(crate) fn parked_waiters(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .waiters
    }
}

/// Per-worker deques plus one bounded global injector.
///
/// Owners pop the newest local entry. Thieves take the oldest entry from the
/// first non-empty victim within the finite probe window. These choices match
/// the executable P3 model and are an internal policy, not a FIFO promise.
#[derive(Debug)]
pub(crate) struct WorkStealingQueues {
    locals: BTreeMap<WorkerId, VecDeque<TaskHandle>>,
    injector: VecDeque<TaskHandle>,
    queued: BTreeSet<TaskHandle>,
    local_capacity: usize,
    injector_capacity: usize,
    total_capacity: usize,
}

impl WorkStealingQueues {
    pub(crate) fn new(local_capacity: usize, injector_capacity: usize) -> Option<Self> {
        Self::with_total_capacity(local_capacity, injector_capacity, usize::MAX)
    }

    pub(crate) fn with_total_capacity(
        local_capacity: usize,
        injector_capacity: usize,
        total_capacity: usize,
    ) -> Option<Self> {
        if local_capacity == 0 || injector_capacity == 0 || total_capacity == 0 {
            return None;
        }
        Some(Self {
            locals: BTreeMap::new(),
            injector: VecDeque::new(),
            queued: BTreeSet::new(),
            local_capacity,
            injector_capacity,
            total_capacity,
        })
    }

    pub(crate) fn register_worker(&mut self, worker: WorkerId) -> Result<(), QueueError> {
        if worker == 0 {
            return Err(QueueError::UnknownWorker(worker));
        }
        if self.locals.contains_key(&worker) {
            return Err(QueueError::DuplicateWorker(worker));
        }
        let previous = self.locals.insert(worker, VecDeque::new());
        debug_assert!(previous.is_none());
        Ok(())
    }

    pub(crate) fn contains_worker(&self, worker: WorkerId) -> bool {
        self.locals.contains_key(&worker)
    }

    pub(crate) fn contains(&self, handle: TaskHandle) -> bool {
        self.queued.contains(&handle)
    }

    pub(crate) fn local_handles(&self, worker: WorkerId) -> Option<&VecDeque<TaskHandle>> {
        self.locals.get(&worker)
    }

    pub(crate) fn total_len(&self) -> usize {
        self.queued.len()
    }

    pub(crate) fn admit_for(
        &mut self,
        worker: WorkerId,
        handle: TaskHandle,
    ) -> Result<Admission, QueueError> {
        if handle <= 0 {
            return Err(QueueError::InvalidHandle(handle));
        }
        if !self.locals.contains_key(&worker) {
            return Err(QueueError::UnknownWorker(worker));
        }
        if self.queued.contains(&handle) {
            return Err(QueueError::DuplicateHandle(handle));
        }
        if self.queued.len() >= self.total_capacity {
            return Err(QueueError::TotalCapacityExceeded {
                capacity: self.total_capacity,
            });
        }
        let local = self
            .locals
            .get_mut(&worker)
            .ok_or(QueueError::UnknownWorker(worker))?;
        if local.len() < self.local_capacity {
            local.push_back(handle);
            self.queued.insert(handle);
            return Ok(Admission::Local);
        }
        if self.injector.len() >= self.injector_capacity {
            return Err(QueueError::CapacityExceeded {
                injector_capacity: self.injector_capacity,
            });
        }
        self.injector.push_back(handle);
        self.queued.insert(handle);
        Ok(Admission::Injector)
    }

    pub(crate) fn owner_take(&mut self, worker: WorkerId) -> Option<TaskHandle> {
        let handle = self.locals.get_mut(&worker)?.pop_back()?;
        self.queued.remove(&handle);
        Some(handle)
    }

    pub(crate) fn owner_take_oldest(&mut self, worker: WorkerId) -> Option<TaskHandle> {
        let handle = self.locals.get_mut(&worker)?.pop_front()?;
        self.queued.remove(&handle);
        Some(handle)
    }

    pub(crate) fn injector_take(&mut self) -> Option<TaskHandle> {
        let handle = self.injector.pop_front()?;
        self.queued.remove(&handle);
        Some(handle)
    }

    /// Steals at most one oldest handle from the first non-empty victim.
    ///
    /// `victims` must be deterministically ordered by the caller. Unknown
    /// victims fail closed when examined; `probes` counts only non-thief
    /// workers actually visited.
    pub(crate) fn steal_from(
        &mut self,
        thief: WorkerId,
        victims: &[WorkerId],
        probes: usize,
    ) -> Result<Option<TaskHandle>, QueueError> {
        if probes == 0 {
            return Ok(None);
        }
        if !self.locals.contains_key(&thief) {
            return Err(QueueError::UnknownWorker(thief));
        }

        let mut examined = 0;
        for victim in victims {
            if examined == probes {
                break;
            }
            if *victim == thief {
                continue;
            }
            let local = self
                .locals
                .get_mut(victim)
                .ok_or(QueueError::UnknownWorker(*victim))?;
            examined += 1;
            if let Some(handle) = local.pop_front() {
                self.queued.remove(&handle);
                self.debug_assert_unique();
                return Ok(Some(handle));
            }
        }
        self.debug_assert_unique();
        Ok(None)
    }

    /// Steals using a deterministic round-robin victim cursor.
    pub(crate) fn steal_round_robin(
        &mut self,
        thief: WorkerId,
        probes: usize,
        cursor: &mut usize,
    ) -> Result<Option<TaskHandle>, QueueError> {
        if !self.locals.contains_key(&thief) {
            return Err(QueueError::UnknownWorker(thief));
        }
        let workers = self
            .locals
            .keys()
            .copied()
            .filter(|worker| *worker != thief)
            .collect::<Vec<_>>();
        if workers.is_empty() {
            *cursor = 0;
            return Ok(None);
        }
        let start = *cursor % workers.len();
        let victims = workers[start..]
            .iter()
            .chain(workers[..start].iter())
            .copied()
            .collect::<Vec<_>>();
        let result = self.steal_from(thief, &victims, probes)?;
        *cursor = (start + 1) % workers.len();
        Ok(result)
    }

    pub(crate) fn steal_probe_limit(&self, thief: WorkerId) -> usize {
        self.locals
            .keys()
            .filter(|worker| **worker != thief)
            .count()
    }

    /// Removes a handle from whichever queue owns it.
    ///
    /// Used by cancellation and cleanup after the task-table state machine has
    /// authorized removal. Exactly one queue may own a handle.
    pub(crate) fn remove(&mut self, handle: TaskHandle) -> Option<Removal> {
        if let Some(index) = self
            .injector
            .iter()
            .position(|candidate| *candidate == handle)
        {
            self.injector.remove(index);
            self.queued.remove(&handle);
            return Some(Removal::Injector);
        }
        for (worker, local) in &mut self.locals {
            if let Some(index) = local.iter().position(|candidate| *candidate == handle) {
                local.remove(index);
                self.queued.remove(&handle);
                return Some(Removal::Local(*worker));
            }
        }
        debug_assert!(!self.queued.contains(&handle), "queue storage disagrees");
        None
    }

    /// Removes a worker and returns its local handles for transfer or cleanup.
    ///
    /// Handles still in the global injector remain owned by that queue.
    pub(crate) fn unregister_worker(&mut self, worker: WorkerId) -> Option<Vec<TaskHandle>> {
        let local = self.locals.remove(&worker)?;
        let handles = local.into_iter().collect::<Vec<_>>();
        for handle in &handles {
            self.queued.remove(handle);
        }
        Some(handles)
    }

    /// Atomically transfers a departing worker's local handles to the injector.
    ///
    /// Capacity is checked before either queue is changed. On failure, both
    /// queue ownership and worker registration remain exactly as they were.
    pub(crate) fn transfer_worker_to_injector(
        &mut self,
        worker: WorkerId,
    ) -> Result<(), QueueError> {
        let local_len = self
            .locals
            .get(&worker)
            .ok_or(QueueError::UnknownWorker(worker))?
            .len();
        let available = self.injector_capacity.saturating_sub(self.injector.len());
        if local_len > available {
            return Err(QueueError::CapacityExceeded {
                injector_capacity: self.injector_capacity,
            });
        }

        let mut local = self
            .locals
            .remove(&worker)
            .ok_or(QueueError::UnknownWorker(worker))?;
        while let Some(handle) = local.pop_front() {
            self.injector.push_back(handle);
        }
        self.debug_assert_unique();
        Ok(())
    }

    pub(crate) fn lengths(&self, worker: WorkerId) -> Option<QueueLengths> {
        let local = self.locals.get(&worker)?.len();
        Some(QueueLengths {
            local,
            injector: self.injector.len(),
        })
    }

    fn debug_assert_unique(&self) {
        debug_assert_eq!(
            self.queued.len(),
            self.injector.len() + self.locals.values().map(VecDeque::len).sum::<usize>()
        );
        debug_assert!(
            self.injector
                .iter()
                .all(|handle| self.queued.contains(handle))
        );
        debug_assert!(
            self.locals
                .values()
                .flatten()
                .all(|handle| self.queued.contains(handle))
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::hint::black_box;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn local_work_is_newest_first_and_injector_is_fifo() {
        let mut queues = WorkStealingQueues::new(2, 2).expect("queues");
        queues.register_worker(1).unwrap();

        assert_eq!(queues.admit_for(1, 10), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 11), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 12), Ok(Admission::Injector));

        assert_eq!(queues.owner_take(1), Some(11));
        assert_eq!(queues.owner_take(1), Some(10));
        assert_eq!(queues.owner_take(1), None);
        assert_eq!(queues.injector_take(), Some(12));
        assert_eq!(queues.injector_take(), None);
        queues.debug_assert_unique();
    }

    #[test]
    fn steal_takes_oldest_peer_entry_with_finite_probes() {
        let mut queues = WorkStealingQueues::new(4, 2).expect("queues");
        for worker in 1..=4 {
            queues.register_worker(worker).unwrap();
        }
        assert_eq!(
            queues.admit_for(4, 30),
            Ok(Admission::Local),
            "victim 4 has work"
        );

        assert_eq!(queues.steal_from(1, &[2, 3, 4], 2), Ok(None));
        assert_eq!(queues.steal_from(1, &[2, 3, 4], 3), Ok(Some(30)));
        for handle in [20, 21, 22] {
            assert_eq!(queues.admit_for(2, handle), Ok(Admission::Local));
        }
        assert_eq!(queues.steal_from(1, &[2, 3, 4], 2), Ok(Some(20)));
        assert_eq!(queues.owner_take(2), Some(22));
        assert_eq!(queues.owner_take(2), Some(21));
        assert_eq!(queues.steal_from(2, &[1, 3, 4], 3), Ok(None));
        queues.debug_assert_unique();
    }

    #[test]
    fn round_robin_steal_rotates_victims_deterministically() {
        let mut queues = WorkStealingQueues::new(2, 2).expect("queues");
        for worker in 1..=3 {
            queues.register_worker(worker).unwrap();
        }
        assert_eq!(queues.admit_for(2, 20), Ok(Admission::Local));
        assert_eq!(queues.admit_for(3, 30), Ok(Admission::Local));

        let mut cursor = 0;
        assert_eq!(queues.steal_round_robin(1, 1, &mut cursor), Ok(Some(20)));
        assert_eq!(cursor, 1);
        assert_eq!(queues.steal_round_robin(1, 1, &mut cursor), Ok(Some(30)));
        assert_eq!(cursor, 0);
        queues.debug_assert_unique();
    }

    #[test]
    fn duplicate_admission_has_no_partial_state() {
        let mut queues = WorkStealingQueues::new(1, 1).expect("queues");
        queues.register_worker(1).unwrap();
        assert_eq!(queues.admit_for(1, 7), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 7), Err(QueueError::DuplicateHandle(7)));
        assert!(queues.contains(7));
        assert_eq!(queues.lengths(1).map(QueueLengths::total), Some(1));
        assert_eq!(queues.owner_take(1), Some(7));
        assert!(!queues.contains(7));
    }

    #[test]
    fn saturation_fails_closed_without_changing_ownership() {
        let mut queues = WorkStealingQueues::new(1, 1).expect("queues");
        queues.register_worker(1).unwrap();
        assert_eq!(queues.admit_for(1, 1), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 2), Ok(Admission::Injector));
        assert_eq!(
            queues.admit_for(1, 3),
            Err(QueueError::CapacityExceeded {
                injector_capacity: 1
            })
        );
        assert_eq!(
            queues.lengths(1),
            Some(QueueLengths {
                local: 1,
                injector: 1
            })
        );
        assert_eq!(queues.owner_take(1), Some(1));
        assert_eq!(queues.injector_take(), Some(2));
        queues.debug_assert_unique();
    }

    #[test]
    fn worker_transfer_rejects_saturated_injector_without_partial_mutation() {
        let mut queues = WorkStealingQueues::new(1, 1).expect("queues");
        queues.register_worker(1).unwrap();
        queues.register_worker(2).unwrap();
        assert_eq!(queues.admit_for(1, 10), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 11), Ok(Admission::Injector));

        assert_eq!(
            queues.transfer_worker_to_injector(1),
            Err(QueueError::CapacityExceeded {
                injector_capacity: 1
            })
        );
        assert!(queues.contains_worker(1));
        assert_eq!(
            queues
                .local_handles(1)
                .unwrap()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![10]
        );
        assert_eq!(
            queues.lengths(1),
            Some(QueueLengths {
                local: 1,
                injector: 1
            })
        );
        assert!(queues.contains(10));
        assert!(queues.contains(11));
        queues.debug_assert_unique();
    }

    #[test]
    fn worker_transfer_moves_all_local_handles_and_unregisters_queue() {
        let mut queues = WorkStealingQueues::new(2, 2).expect("queues");
        queues.register_worker(1).unwrap();
        queues.register_worker(2).unwrap();
        assert_eq!(queues.admit_for(1, 10), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 11), Ok(Admission::Local));

        assert_eq!(queues.transfer_worker_to_injector(1), Ok(()));
        assert!(!queues.contains_worker(1));
        assert_eq!(queues.total_len(), 2);
        assert_eq!(queues.injector_take(), Some(10));
        assert_eq!(queues.injector_take(), Some(11));
        queues.debug_assert_unique();
    }

    #[test]
    fn removal_finds_exactly_one_queue_owner() {
        let mut queues = WorkStealingQueues::new(1, 2).expect("queues");
        queues.register_worker(1).unwrap();
        queues.register_worker(2).unwrap();
        assert_eq!(queues.admit_for(1, 10), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 11), Ok(Admission::Injector));

        assert_eq!(queues.remove(10), Some(Removal::Local(1)));
        assert_eq!(queues.remove(11), Some(Removal::Injector));
        assert_eq!(queues.remove(10), None);
        assert_eq!(
            queues.lengths(1),
            Some(QueueLengths {
                local: 0,
                injector: 0
            })
        );
        queues.debug_assert_unique();
    }

    #[test]
    fn worker_unregistration_returns_only_its_local_handles() {
        let mut queues = WorkStealingQueues::new(1, 2).expect("queues");
        queues.register_worker(1).unwrap();
        assert_eq!(queues.admit_for(1, 10), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 11), Ok(Admission::Injector));

        assert_eq!(queues.unregister_worker(1), Some(vec![10]));
        assert!(!queues.contains(10));
        assert!(queues.contains(11));
        assert_eq!(queues.injector_take(), Some(11));
        queues.debug_assert_unique();
    }

    #[test]
    fn unknown_and_invalid_workers_fail_closed() {
        let mut queues = WorkStealingQueues::new(1, 1).expect("queues");
        queues.register_worker(1).unwrap();
        assert_eq!(
            queues.register_worker(1),
            Err(QueueError::DuplicateWorker(1))
        );
        assert_eq!(queues.admit_for(2, 1), Err(QueueError::UnknownWorker(2)));
        assert_eq!(queues.admit_for(1, 0), Err(QueueError::InvalidHandle(0)));
        assert_eq!(
            queues.steal_from(1, &[2], 1),
            Err(QueueError::UnknownWorker(2))
        );
        assert_eq!(queues.steal_from(1, &[1], 0), Ok(None));
    }

    #[test]
    fn seeded_queue_operations_preserve_single_owner_invariants() {
        fn random(state: &mut u64) -> u64 {
            *state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *state
        }

        for seed in 1..=256 {
            let mut state = seed;
            let mut queues = WorkStealingQueues::new(8, 16).expect("queues");
            for worker in 1..=4 {
                queues.register_worker(worker).unwrap();
            }
            let mut expected = BTreeSet::new();
            let mut next_handle = 1;

            for _ in 0..600 {
                let worker = (random(&mut state) % 4) as WorkerId + 1;
                match random(&mut state) % 7 {
                    0 | 1 if next_handle <= 512 => {
                        if queues.admit_for(worker, next_handle).is_ok() {
                            expected.insert(next_handle);
                        }
                        next_handle += 1;
                    }
                    2 => {
                        if let Some(handle) = queues.owner_take(worker) {
                            assert!(expected.remove(&handle));
                        }
                    }
                    3 => {
                        if let Some(handle) = queues.injector_take() {
                            assert!(expected.remove(&handle));
                        }
                    }
                    4 => {
                        let probes = (random(&mut state) % 3) as usize + 1;
                        if let Some(handle) = queues
                            .steal_from(worker, &[1, 2, 3, 4], probes)
                            .expect("known workers")
                        {
                            assert!(expected.remove(&handle));
                        }
                    }
                    5 => {
                        let handle = (random(&mut state) % next_handle as u64) as i64 + 1;
                        if queues.remove(handle).is_some() {
                            assert!(expected.remove(&handle));
                        }
                    }
                    _ => {
                        let handle = (random(&mut state) % next_handle.max(2) as u64) as i64 + 1;
                        assert_eq!(queues.contains(handle), expected.contains(&handle));
                    }
                }
                assert_eq!(queues.total_len(), expected.len());
            }

            let mut drained = BTreeSet::new();
            for worker in 1..=4 {
                while let Some(handle) = queues.owner_take(worker) {
                    assert!(drained.insert(handle));
                }
            }
            while let Some(handle) = queues.injector_take() {
                assert!(drained.insert(handle));
            }
            assert_eq!(drained, expected);
            queues.debug_assert_unique();
        }
    }

    #[test]
    #[ignore = "release-only P3a work-stealing microbenchmark"]
    fn p3a_work_stealing_microbenchmark() {
        const SAMPLES: usize = 23;
        const CYCLES: usize = 100_000;
        const LOCAL_CAPACITY: usize = 256;
        const WORKERS: usize = 256;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        let mut local_push_pop = Vec::with_capacity(SAMPLES);
        let mut injector_push_take = Vec::with_capacity(SAMPLES);
        let mut steal = Vec::with_capacity(SAMPLES);

        for _ in 0..SAMPLES {
            let mut queues =
                WorkStealingQueues::new(LOCAL_CAPACITY, LOCAL_CAPACITY).expect("queues");
            queues.register_worker(1).unwrap();
            let started = Instant::now();
            for _ in 0..CYCLES {
                assert_eq!(queues.admit_for(1, 1), Ok(Admission::Local));
                black_box(queues.owner_take(1));
            }
            local_push_pop.push(started.elapsed().as_nanos() as f64 / CYCLES as f64);

            let mut injector = WorkStealingQueues::new(1, LOCAL_CAPACITY).expect("injector queues");
            injector.register_worker(1).unwrap();
            assert_eq!(injector.admit_for(1, 1), Ok(Admission::Local));
            let started = Instant::now();
            for _ in 0..CYCLES {
                assert_eq!(injector.admit_for(1, 2), Ok(Admission::Injector));
                black_box(injector.injector_take());
            }
            injector_push_take.push(started.elapsed().as_nanos() as f64 / CYCLES as f64);
            assert_eq!(injector.owner_take(1), Some(1));

            let mut queues =
                WorkStealingQueues::new(LOCAL_CAPACITY, LOCAL_CAPACITY).expect("queues");
            for worker in 1..=WORKERS as WorkerId + 1 {
                queues.register_worker(worker).unwrap();
            }
            let mut handle = 1;
            for victim in 2..=WORKERS as WorkerId + 1 {
                for _ in 0..LOCAL_CAPACITY {
                    assert_eq!(queues.admit_for(victim, handle), Ok(Admission::Local));
                    handle += 1;
                }
            }
            let steal_count = WORKERS * LOCAL_CAPACITY;
            let started = Instant::now();
            for victim in 2..=WORKERS as WorkerId + 1 {
                for _ in 0..LOCAL_CAPACITY {
                    assert!(queues.steal_from(1, &[victim], 1).unwrap().is_some());
                }
            }
            steal.push(started.elapsed().as_nanos() as f64 / steal_count as f64);
        }

        local_push_pop.drain(..3);
        injector_push_take.drain(..3);
        steal.drain(..3);
        for (sample, ((local, injector), steal)) in local_push_pop
            .iter()
            .zip(&injector_push_take)
            .zip(&steal)
            .enumerate()
        {
            println!(
                "sample={sample} local_push_pop_ns={local:.3} injector_push_take_ns={injector:.3} steal_ns={steal:.3}"
            );
        }
        println!(
            "samples={SAMPLES} cycles_per_sample={CYCLES} local_push_pop_ns={:.3} injector_push_take_ns={:.3} steal_ns={:.3}",
            median(&mut local_push_pop),
            median(&mut injector_push_take),
            median(&mut steal),
        );
    }

    #[test]
    fn park_gate_observes_a_wake_that_races_with_the_check() {
        let gate = ParkGate::new();
        let generation = gate.generation();
        gate.notify();
        assert_eq!(
            gate.park_until(generation, Duration::from_millis(50)),
            ParkOutcome::Woke
        );
    }

    #[test]
    fn park_gate_wakes_from_a_blocked_thread() {
        let gate = Arc::new(ParkGate::new());
        let generation = gate.generation();
        let notifier = Arc::clone(&gate);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            notifier.notify();
        });
        assert_eq!(
            gate.park_until(generation, Duration::from_millis(500)),
            ParkOutcome::Woke
        );
        handle.join().unwrap();
    }

    #[test]
    fn park_gate_reports_timeout_without_spinning() {
        let gate = ParkGate::new();
        let generation = gate.generation();
        assert_eq!(
            gate.park_until(generation, Duration::from_millis(10)),
            ParkOutcome::TimedOut
        );
    }

    #[test]
    fn explicit_total_capacity_bounds_all_worker_queues() {
        let mut queues = WorkStealingQueues::with_total_capacity(4, 4, 2).expect("queues");
        queues.register_worker(1).unwrap();
        assert_eq!(queues.admit_for(1, 1), Ok(Admission::Local));
        assert_eq!(queues.admit_for(1, 2), Ok(Admission::Local));
        assert_eq!(
            queues.admit_for(1, 3),
            Err(QueueError::TotalCapacityExceeded { capacity: 2 })
        );
        assert_eq!(queues.owner_take_oldest(1), Some(1));
        assert_eq!(queues.admit_for(1, 3), Ok(Admission::Local));
    }
}
