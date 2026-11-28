//! Test-only operations contracts for P6-P8.
//!
//! These models pin accounting, precedence, backpressure and ownership rules
//! before implementation. They are not runtime, bridge or database evidence.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
enum AllocError {
    OutOfMemory,
}

#[derive(Debug)]
struct AllocatorModel {
    central_free: usize,
    caches: BTreeMap<u64, usize>,
    live: usize,
    cache_limit: usize,
    refill_batch: usize,
}

impl AllocatorModel {
    fn new(central_free: usize, cache_limit: usize, refill_batch: usize) -> Self {
        assert!(cache_limit > 0);
        assert!(refill_batch > 0);
        Self {
            central_free,
            caches: BTreeMap::new(),
            live: 0,
            cache_limit,
            refill_batch,
        }
    }

    fn total(&self) -> usize {
        self.central_free + self.caches.values().sum::<usize>() + self.live
    }

    fn allocate(&mut self, worker: u64) -> Result<(), AllocError> {
        let cached = self.caches.entry(worker).or_default();
        if *cached == 0 {
            let refill = self.refill_batch.min(self.central_free);
            if refill == 0 {
                return Err(AllocError::OutOfMemory);
            }
            self.central_free -= refill;
            *cached = refill;
        }
        *cached -= 1;
        self.live += 1;
        Ok(())
    }

    fn free(&mut self, worker: u64) {
        assert!(self.live > 0, "double free");
        self.live -= 1;
        let cached = self.caches.entry(worker).or_default();
        if *cached < self.cache_limit {
            *cached += 1;
        } else {
            self.central_free += 1;
        }
    }

    fn flush_worker(&mut self, worker: u64) {
        if let Some(cached) = self.caches.remove(&worker) {
            self.central_free += cached;
        }
    }

    fn freeze_for_gc(&mut self) {
        for worker in self.caches.keys().copied().collect::<Vec<_>>() {
            self.flush_worker(worker);
        }
    }
}

#[test]
fn allocator_cache_refill_free_and_worker_exit_preserve_accounting() {
    let mut allocator = AllocatorModel::new(10, 4, 3);
    let total = allocator.total();
    allocator.allocate(1).expect("first cache refill");
    allocator.allocate(1).expect("second cached slot");
    assert_eq!(allocator.caches[&1], 1);
    allocator.free(1);
    assert_eq!(allocator.caches[&1], 2);
    assert_eq!(allocator.total(), total);
    allocator.flush_worker(1);
    assert!(!allocator.caches.contains_key(&1));
    assert_eq!(allocator.total(), total);
}

#[test]
fn allocator_freeze_flushes_every_cache_without_double_free() {
    let mut allocator = AllocatorModel::new(12, 3, 4);
    let total = allocator.total();
    allocator.allocate(1).expect("worker 1");
    allocator.allocate(2).expect("worker 2");
    allocator.free(1);
    allocator.free(2);
    allocator.freeze_for_gc();
    assert!(allocator.caches.is_empty());
    assert_eq!(allocator.live, 0);
    assert_eq!(allocator.total(), total);
    allocator.allocate(1).expect("refill after freeze");
    assert_eq!(allocator.total(), total);
}

#[test]
fn allocator_oom_is_explicit() {
    let mut allocator = AllocatorModel::new(1, 1, 2);
    allocator.allocate(1).expect("refill");
    assert_eq!(allocator.allocate(1), Err(AllocError::OutOfMemory));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Affinity {
    None,
    StrictUnsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ConfigError {
    ZeroWorkers,
    AboveAvailable,
    UnsupportedAffinity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfigSource {
    Default,
    Project,
    Operator,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EffectiveConfig {
    workers: u32,
    source: ConfigSource,
}

fn resolve_config(
    project: Option<u32>,
    operator: Option<u32>,
    hard_limit: Option<u32>,
    available: u32,
    affinity: Affinity,
) -> Result<EffectiveConfig, ConfigError> {
    if available == 0 {
        return Err(ConfigError::ZeroWorkers);
    }
    if affinity == Affinity::StrictUnsupported {
        return Err(ConfigError::UnsupportedAffinity);
    }
    let (requested, source) = if let Some(workers) = operator {
        (workers, ConfigSource::Operator)
    } else if let Some(workers) = project {
        (workers, ConfigSource::Project)
    } else {
        (available, ConfigSource::Default)
    };
    if requested == 0 {
        return Err(ConfigError::ZeroWorkers);
    }
    if requested > available {
        return Err(ConfigError::AboveAvailable);
    }
    let capped = hard_limit.map_or(requested, |limit| requested.min(limit));
    if capped == 0 {
        return Err(ConfigError::ZeroWorkers);
    }
    Ok(EffectiveConfig {
        workers: capped,
        source,
    })
}

#[test]
fn runtime_config_uses_declared_precedence_and_hard_caps() {
    assert_eq!(
        resolve_config(Some(4), None, None, 8, Affinity::None),
        Ok(EffectiveConfig {
            workers: 4,
            source: ConfigSource::Project
        })
    );
    assert_eq!(
        resolve_config(Some(4), Some(2), None, 8, Affinity::None),
        Ok(EffectiveConfig {
            workers: 2,
            source: ConfigSource::Operator
        })
    );
    assert_eq!(
        resolve_config(Some(4), None, Some(1), 8, Affinity::None),
        Ok(EffectiveConfig {
            workers: 1,
            source: ConfigSource::Project
        })
    );
    assert_eq!(
        resolve_config(None, None, Some(2), 4, Affinity::None),
        Ok(EffectiveConfig {
            workers: 2,
            source: ConfigSource::Default
        })
    );
    assert_eq!(
        resolve_config(Some(0), None, None, 8, Affinity::None),
        Err(ConfigError::ZeroWorkers)
    );
    assert_eq!(
        resolve_config(Some(9), None, None, 8, Affinity::None),
        Err(ConfigError::AboveAvailable)
    );
    assert_eq!(
        resolve_config(Some(2), None, None, 8, Affinity::StrictUnsupported),
        Err(ConfigError::UnsupportedAffinity)
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StatValue {
    Supported(u64),
    Disabled,
    Unsupported,
    Unknown,
}

impl StatValue {
    fn numeric(self) -> Option<u64> {
        match self {
            Self::Supported(value) => Some(value),
            Self::Disabled | Self::Unsupported | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StatsReport {
    schema_version: u32,
    workers: StatValue,
    steals: StatValue,
}

#[test]
fn stats_support_is_not_fabricated_as_zero() {
    let report = StatsReport {
        schema_version: 1,
        workers: StatValue::Supported(4),
        steals: StatValue::Unsupported,
    };
    assert_eq!(report.workers.numeric(), Some(4));
    assert_eq!(report.steals.numeric(), None);
    assert_ne!(report.steals.numeric(), Some(0));
    assert_eq!(report.schema_version, 1);
    let unavailable = StatsReport {
        schema_version: 2,
        workers: StatValue::Disabled,
        steals: StatValue::Unknown,
    };
    assert_eq!(unavailable.workers.numeric(), None);
    assert_eq!(unavailable.steals.numeric(), None);
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum BridgeError {
    NotReady,
    AlreadyInFlight,
    InvalidFrameLength,
    ProtocolMismatch,
    DuplicateRequestId(u64),
    StaleRequest,
    UnknownOutcome,
    ProcessFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BridgeState {
    Disconnected,
    Ready,
    InFlight(u64),
    OutcomeUnknown,
    Failed,
}

#[derive(Debug)]
struct BridgeModel {
    max_frame: usize,
    state: BridgeState,
    issued_requests: BTreeSet<u64>,
}

impl BridgeModel {
    fn new(max_frame: usize) -> Self {
        Self {
            max_frame,
            state: BridgeState::Disconnected,
            issued_requests: BTreeSet::new(),
        }
    }

    fn handshake(&mut self, negotiated: bool) -> Result<(), BridgeError> {
        if self.state != BridgeState::Disconnected {
            return Err(BridgeError::NotReady);
        }
        if !negotiated {
            self.state = BridgeState::Failed;
            return Err(BridgeError::ProtocolMismatch);
        }
        self.state = BridgeState::Ready;
        Ok(())
    }

    fn validate_frame(&self, length: usize) -> Result<(), BridgeError> {
        if length == 0 || length > self.max_frame {
            return Err(BridgeError::InvalidFrameLength);
        }
        Ok(())
    }

    fn begin(&mut self, request: u64) -> Result<(), BridgeError> {
        if self.issued_requests.contains(&request) {
            return Err(BridgeError::DuplicateRequestId(request));
        }
        match self.state {
            BridgeState::Ready => {
                self.issued_requests.insert(request);
                self.state = BridgeState::InFlight(request);
                Ok(())
            }
            BridgeState::InFlight(_) => Err(BridgeError::AlreadyInFlight),
            BridgeState::OutcomeUnknown => Err(BridgeError::UnknownOutcome),
            BridgeState::Failed => Err(BridgeError::ProcessFailed),
            BridgeState::Disconnected => Err(BridgeError::NotReady),
        }
    }

    fn complete(&mut self, request: u64) -> Result<(), BridgeError> {
        if self.state != BridgeState::InFlight(request) {
            return Err(BridgeError::StaleRequest);
        }
        self.state = BridgeState::Ready;
        Ok(())
    }

    fn timeout(&mut self) {
        if matches!(self.state, BridgeState::InFlight(_)) {
            self.state = BridgeState::OutcomeUnknown;
        }
    }

    fn process_death(&mut self) {
        self.state = BridgeState::Failed;
    }
}

#[test]
fn bridge_enforces_handshake_bounds_and_one_inflight_request() {
    let mut bridge = BridgeModel::new(8);
    assert_eq!(bridge.handshake(true), Ok(()));
    assert_eq!(
        bridge.validate_frame(0),
        Err(BridgeError::InvalidFrameLength)
    );
    assert_eq!(
        bridge.validate_frame(9),
        Err(BridgeError::InvalidFrameLength)
    );
    assert_eq!(bridge.validate_frame(8), Ok(()));
    assert_eq!(bridge.begin(1), Ok(()));
    assert_eq!(bridge.begin(2), Err(BridgeError::AlreadyInFlight));
    assert_eq!(bridge.complete(2), Err(BridgeError::StaleRequest));
    assert_eq!(bridge.complete(1), Ok(()));
    assert_eq!(bridge.begin(1), Err(BridgeError::DuplicateRequestId(1)));
    assert_eq!(bridge.begin(2), Ok(()));
}

#[test]
fn bridge_timeout_and_death_never_fabricate_completion() {
    let mut bridge = BridgeModel::new(8);
    bridge.handshake(true).expect("handshake");
    bridge.begin(7).expect("request");
    bridge.timeout();
    assert_eq!(bridge.state, BridgeState::OutcomeUnknown);
    assert_eq!(bridge.begin(8), Err(BridgeError::UnknownOutcome));
    bridge.process_death();
    assert_eq!(bridge.state, BridgeState::Failed);
    assert_eq!(bridge.begin(9), Err(BridgeError::ProcessFailed));
}

#[test]
fn timed_out_non_idempotent_work_is_not_retried_automatically() {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum RetryAction {
        ReconcileBeforeRetry,
        RetryWithKey(u64),
    }

    fn after_timeout(
        acknowledged: bool,
        idempotency_key: Option<u64>,
    ) -> Result<RetryAction, &'static str> {
        if acknowledged {
            return Ok(RetryAction::ReconcileBeforeRetry);
        }
        idempotency_key
            .map(RetryAction::RetryWithKey)
            .ok_or("unknown outcome for non-idempotent request")
    }

    assert_eq!(
        after_timeout(false, None),
        Err("unknown outcome for non-idempotent request")
    );
    assert_eq!(
        after_timeout(false, Some(41)),
        Ok(RetryAction::RetryWithKey(41))
    );
    assert_eq!(
        after_timeout(true, None),
        Ok(RetryAction::ReconcileBeforeRetry)
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OwnerError {
    QueueFull,
    NotOwner,
    Closed,
}

#[derive(Debug)]
struct SqliteOwner {
    queue_capacity: usize,
    waiting: BTreeSet<u64>,
    active: Option<u64>,
    close_requested: bool,
    closed: bool,
}

impl SqliteOwner {
    fn new(queue_capacity: usize) -> Self {
        Self {
            queue_capacity,
            waiting: BTreeSet::new(),
            active: None,
            close_requested: false,
            closed: false,
        }
    }

    fn acquire(&mut self, task: u64) -> Result<bool, OwnerError> {
        if self.closed {
            return Err(OwnerError::Closed);
        }
        if self.active.is_none() && self.waiting.is_empty() && !self.close_requested {
            self.active = Some(task);
            return Ok(true);
        }
        if self.waiting.len() >= self.queue_capacity {
            return Err(OwnerError::QueueFull);
        }
        self.waiting.insert(task);
        Ok(false)
    }

    fn release(&mut self, task: u64) -> Result<(), OwnerError> {
        if self.active != Some(task) {
            return Err(OwnerError::NotOwner);
        }
        self.active = None;
        if self.close_requested {
            self.closed = true;
            self.waiting.clear();
        }
        Ok(())
    }

    fn request_close(&mut self) -> bool {
        self.close_requested = true;
        if self.active.is_none() {
            self.closed = true;
            self.waiting.clear();
        }
        self.closed
    }
}

#[test]
fn sqlite_owner_serializes_access_and_close_waits_for_release() {
    let mut owner = SqliteOwner::new(1);
    assert_eq!(owner.acquire(1), Ok(true));
    assert_eq!(owner.acquire(2), Ok(false));
    assert_eq!(owner.acquire(3), Err(OwnerError::QueueFull));
    assert!(!owner.request_close());
    assert_eq!(owner.release(2), Err(OwnerError::NotOwner));
    assert_eq!(owner.release(1), Ok(()));
    assert!(owner.closed);
    assert_eq!(owner.acquire(4), Err(OwnerError::Closed));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LeaseOutcome {
    Commit,
    Rollback,
}

#[derive(Debug)]
struct PoolModel {
    slots: usize,
    leased: BTreeMap<u64, u64>,
}

impl PoolModel {
    fn acquire(&mut self, task: u64, slot: u64) -> Result<(), OwnerError> {
        if self.leased.contains_key(&task) || self.leased.values().any(|leased| *leased == slot) {
            return Err(OwnerError::NotOwner);
        }
        if self.leased.len() >= self.slots {
            return Err(OwnerError::QueueFull);
        }
        self.leased.insert(task, slot);
        Ok(())
    }

    fn release(&mut self, task: u64, outcome: LeaseOutcome) {
        let slot = self.leased.remove(&task).expect("task owns a lease");
        if outcome == LeaseOutcome::Rollback {
            assert!(slot < self.slots as u64);
        }
    }
}

#[test]
fn pool_leases_prevent_double_checkout_and_release_exactly_once() {
    let mut pool = PoolModel {
        slots: 1,
        leased: BTreeMap::new(),
    };
    pool.acquire(1, 0).expect("first lease");
    assert_eq!(pool.acquire(2, 0), Err(OwnerError::NotOwner));
    assert_eq!(pool.acquire(1, 0), Err(OwnerError::NotOwner));
    pool.release(1, LeaseOutcome::Commit);
    pool.acquire(2, 0).expect("lease after commit");
    pool.release(2, LeaseOutcome::Rollback);
    pool.acquire(3, 0).expect("lease after rollback");
}
