use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use crate::RootEntry;

pub(crate) const WORK_UNITS_PER_DISPATCH: u32 = 128;
const SOFT_QUANTUM: Duration = Duration::from_millis(1);
const QUANTUM_CHECK_UNITS: u32 = 16;

pub(crate) type WorkerId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkerState {
    Starting,
    Managed,
    ParkedGC,
    NativeQuiescent,
    #[allow(dead_code)]
    IdleQuiescent,
    Exiting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RegistryError {
    Limit,
    InvalidState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StwError {
    NotManaged,
    Coalesced,
    CoalescedWithoutProgress,
    Watchdog { epoch: u64, waiting: Vec<WorkerId> },
}

struct RootPublication {
    roots: Mutex<Vec<RootEntry>>,
}

impl RootPublication {
    fn new() -> Self {
        Self {
            roots: Mutex::new(Vec::new()),
        }
    }

    fn publish(&self, roots: Vec<RootEntry>) {
        let mut published = self
            .roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *published = roots;
    }

    fn snapshot(&self) -> Vec<RootEntry> {
        self.roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

struct WorkerRecord {
    thread: ThreadId,
    state: WorkerState,
    roots: Arc<RootPublication>,
}

struct RegistryState {
    next_id: WorkerId,
    workers: BTreeMap<WorkerId, WorkerRecord>,
    stop_requested: bool,
    stop_epoch: u64,
    collector: Option<WorkerId>,
}

struct WorkerRegistry {
    state: Mutex<RegistryState>,
    changed: Condvar,
}

static REGISTRY: OnceLock<WorkerRegistry> = OnceLock::new();
static STOP_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static COLLECTOR_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn gc_stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn set_gc_stop_requested_for_test(requested: bool) {
    STOP_REQUESTED.store(requested, Ordering::Release);
}

#[cfg(test)]
static MAX_MANAGED_WORKERS: AtomicUsize = AtomicUsize::new(2);
#[cfg(not(test))]
const MAX_MANAGED_WORKERS: usize = 1;

fn managed_worker_limit() -> usize {
    #[cfg(test)]
    {
        MAX_MANAGED_WORKERS.load(Ordering::SeqCst)
    }
    #[cfg(not(test))]
    {
        MAX_MANAGED_WORKERS
    }
}

#[cfg(test)]
#[must_use = "the worker limit is restored when the guard drops"]
pub(crate) struct ManagedWorkerLimitGuard {
    previous: usize,
}

#[cfg(test)]
#[must_use = "the worker limit is restored when the guard drops"]
pub(crate) fn raise_test_managed_worker_limit(limit: usize) -> ManagedWorkerLimitGuard {
    let previous = MAX_MANAGED_WORKERS.swap(limit, Ordering::SeqCst);
    ManagedWorkerLimitGuard { previous }
}

#[cfg(test)]
impl Drop for ManagedWorkerLimitGuard {
    fn drop(&mut self) {
        MAX_MANAGED_WORKERS.store(self.previous, Ordering::SeqCst);
    }
}

#[cfg(test)]
const GC_WATCHDOG: Duration = Duration::from_millis(100);
#[cfg(not(test))]
const GC_WATCHDOG: Duration = Duration::from_secs(5);

pub(crate) fn gc_watchdog() -> Duration {
    GC_WATCHDOG
}

fn registry() -> &'static WorkerRegistry {
    REGISTRY.get_or_init(|| WorkerRegistry {
        state: Mutex::new(RegistryState {
            next_id: 1,
            workers: BTreeMap::new(),
            stop_requested: false,
            stop_epoch: 0,
            collector: None,
        }),
        changed: Condvar::new(),
    })
}

fn registry_lock() -> MutexGuard<'static, RegistryState> {
    registry()
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone)]
struct WorkerRegistration {
    id: WorkerId,
    roots: Arc<RootPublication>,
}

fn register_current_worker() -> Result<WorkerRegistration, RegistryError> {
    let current = thread::current().id();
    let mut state = registry_lock();
    if let Some((id, record)) = state
        .workers
        .iter()
        .find(|(_, record)| record.thread == current)
    {
        if record.state == WorkerState::Exiting {
            return Err(RegistryError::InvalidState);
        }
        return Ok(WorkerRegistration {
            id: *id,
            roots: record.roots.clone(),
        });
    }
    if state.workers.len() >= managed_worker_limit() {
        return Err(RegistryError::Limit);
    }

    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1).max(1);
    if id == 0 {
        return Err(RegistryError::InvalidState);
    }
    let roots = Arc::new(RootPublication::new());
    state.workers.insert(
        id,
        WorkerRecord {
            thread: current,
            state: WorkerState::Starting,
            roots: roots.clone(),
        },
    );
    registry().changed.notify_all();

    while state.stop_requested {
        state = registry()
            .changed
            .wait(state)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    let record = state
        .workers
        .get_mut(&id)
        .ok_or(RegistryError::InvalidState)?;
    if record.state != WorkerState::Starting {
        return Err(RegistryError::InvalidState);
    }
    record.state = WorkerState::Managed;
    registry().changed.notify_all();
    Ok(WorkerRegistration { id, roots })
}

#[cfg_attr(not(test), allow(dead_code))]
fn unregister_current_worker() {
    let current = thread::current().id();
    let mut state = registry_lock();
    let Some((id, _)) = state
        .workers
        .iter()
        .find(|(_, record)| record.thread == current)
        .map(|(id, record)| (*id, record.state))
    else {
        return;
    };
    if let Some(record) = state.workers.get_mut(&id) {
        record.state = WorkerState::Exiting;
    }
    state.workers.remove(&id);
    if state.collector == Some(id) {
        state.collector = None;
        state.stop_requested = false;
        STOP_REQUESTED.store(false, Ordering::Release);
    }
    registry().changed.notify_all();
}

fn set_registry_state(id: WorkerId, next: WorkerState) -> Result<(), RegistryError> {
    let mut state = registry_lock();
    let record = state
        .workers
        .get_mut(&id)
        .ok_or(RegistryError::InvalidState)?;
    let valid = matches!(
        (record.state, next),
        (WorkerState::Managed, WorkerState::ParkedGC)
            | (WorkerState::ParkedGC, WorkerState::Managed)
            | (WorkerState::Managed, WorkerState::NativeQuiescent)
            | (WorkerState::NativeQuiescent, WorkerState::Managed)
            | (WorkerState::Managed, WorkerState::IdleQuiescent)
            | (WorkerState::IdleQuiescent, WorkerState::Managed)
            | (WorkerState::Managed, WorkerState::Exiting)
            | (_, WorkerState::Exiting)
    );
    if !valid {
        return Err(RegistryError::InvalidState);
    }
    record.state = next;
    registry().changed.notify_all();
    Ok(())
}

fn current_worker_registration() -> Option<WorkerRegistration> {
    WORKER.with(|worker| {
        let worker = worker.borrow();
        Some(WorkerRegistration {
            id: worker.id?,
            roots: worker.roots_publication.clone()?,
        })
    })
}

thread_local! {
    static MANAGED_ACCESS: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
static MANAGED_THREAD: Mutex<Option<ThreadId>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    static TEST_MANAGED_SCOPE: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    static NATIVE_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
static NATIVE_ENTER_COUNT: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static NATIVE_EXIT_WAIT_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(not(test))]
pub(crate) fn claim_managed_thread() {
    claim_managed_thread_with_native(false);
}

#[cfg(not(test))]
fn claim_managed_thread_with_native(allow_native: bool) {
    if !allow_native && NATIVE_ACTIVE.with(Cell::get) {
        crate::runtime_failure("scatto runtime: managed call while native-quiescent\n");
    }
    if MANAGED_ACCESS.with(Cell::get) {
        return;
    }
    let registration = register_current_worker().unwrap_or_else(|_| {
        crate::runtime_failure("scatto runtime: managed call from a foreign thread\n")
    });
    bind_worker_context(registration);
    MANAGED_ACCESS.with(|access| access.set(true));
}

#[cfg(test)]
pub(crate) fn claim_managed_thread() {
    claim_managed_thread_with_native(false);
}

#[cfg(test)]
fn claim_managed_thread_with_native(allow_native: bool) {
    if !allow_native && NATIVE_ACTIVE.with(Cell::get) {
        crate::runtime_failure("scatto runtime: managed call while native-quiescent\n");
    }
    if MANAGED_ACCESS.with(Cell::get) {
        return;
    }
    if TEST_MANAGED_SCOPE.with(Cell::get) {
        let registration = register_current_worker().unwrap_or_else(|_| {
            crate::runtime_failure("scatto runtime: managed call from a foreign thread\n")
        });
        bind_worker_context(registration);
        MANAGED_ACCESS.with(|access| access.set(true));
        return;
    }
    let current = thread::current().id();
    let owner = *MANAGED_THREAD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if owner != Some(current) {
        crate::runtime_failure("scatto runtime: managed call from a foreign thread\n");
    }
}

#[cfg(test)]
pub(crate) fn begin_test_managed_scope() {
    let current = thread::current().id();
    NATIVE_ACTIVE.with(|active| active.set(false));
    MANAGED_ACCESS.with(|access| access.set(false));
    *MANAGED_THREAD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(current);
    WORKER.with(|worker| worker.borrow_mut().reset());
    TEST_MANAGED_SCOPE.with(|scope| scope.set(true));
}

#[cfg(test)]
pub(crate) fn end_test_managed_scope() {
    unregister_current_worker();
    NATIVE_ACTIVE.with(|active| active.set(false));
    MANAGED_ACCESS.with(|access| access.set(false));
    TEST_MANAGED_SCOPE.with(|scope| scope.set(false));
    WORKER.with(|worker| worker.borrow_mut().reset());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RootFrame {
    entries: usize,
    count: usize,
}

#[derive(Default)]
struct RootStack {
    frames: Vec<RootFrame>,
}

impl RootStack {
    fn push(&mut self, entries: usize, count: usize) {
        if count == 0 {
            return;
        }
        self.frames.push(RootFrame { entries, count });
    }

    fn pop(&mut self) -> bool {
        self.frames.pop().is_some()
    }

    #[cfg(test)]
    fn depth(&self) -> usize {
        self.frames.len()
    }

    fn snapshot(&self) -> Vec<RootEntry> {
        let count = self.frames.iter().map(|frame| frame.count).sum();
        let mut roots = Vec::with_capacity(count);
        for frame in &self.frames {
            if frame.entries == 0 {
                continue;
            }
            let entries = frame.entries as *const RootEntry;
            for index in 0..frame.count {
                // SAFETY: Generated code keeps the registered frame readable
                // until the matching pop, as required by the ABI.
                roots.push(unsafe { *entries.add(index) });
            }
        }
        roots
    }
}

struct ExecutionBudget {
    remaining_units: u32,
    quantum_started: Instant,
    reschedule_requested: bool,
}

impl ExecutionBudget {
    fn new(now: Instant) -> Self {
        Self {
            remaining_units: WORK_UNITS_PER_DISPATCH,
            quantum_started: now,
            reschedule_requested: false,
        }
    }

    fn charge(&mut self, units: u32) -> bool {
        if units >= self.remaining_units {
            self.remaining_units = 0;
            self.reschedule_requested = true;
            return true;
        }

        self.remaining_units -= units;
        if self.remaining_units.is_multiple_of(QUANTUM_CHECK_UNITS)
            && self.quantum_started.elapsed() >= SOFT_QUANTUM
        {
            self.reschedule_requested = true;
        }
        self.reschedule_requested
    }
}

struct WorkerContext {
    id: Option<WorkerId>,
    state: WorkerState,
    roots: RootStack,
    roots_publication: Option<Arc<RootPublication>>,
    tasks: Vec<i64>,
    budget: Option<ExecutionBudget>,
    observed_gc_epoch: u64,
}

impl WorkerContext {
    const fn new() -> Self {
        Self {
            id: None,
            state: WorkerState::Starting,
            roots: RootStack { frames: Vec::new() },
            roots_publication: None,
            tasks: Vec::new(),
            budget: None,
            observed_gc_epoch: 0,
        }
    }

    #[cfg(test)]
    fn reset(&mut self) {
        self.id = None;
        self.state = WorkerState::Starting;
        self.roots = RootStack::default();
        self.roots_publication = None;
        self.tasks.clear();
        self.budget = None;
        self.observed_gc_epoch = 0;
    }

    fn bind(&mut self, registration: WorkerRegistration) {
        self.id = Some(registration.id);
        self.state = WorkerState::Managed;
        self.roots_publication = Some(registration.roots);
    }

    fn push_root_frame(&mut self, entries: usize, count: usize) {
        self.roots.push(entries, count);
    }

    fn pop_root_frame(&mut self) -> bool {
        self.roots.pop()
    }

    fn enter_task(&mut self, handle: i64) {
        self.tasks.push(handle);
    }

    fn leave_task(&mut self, handle: i64) -> bool {
        if self.tasks.last().copied() != Some(handle) {
            return false;
        }
        self.tasks.pop();
        true
    }

    fn begin_dispatch(&mut self, handle: i64, now: Instant) {
        self.enter_task(handle);
        self.budget = Some(ExecutionBudget::new(now));
        self.observed_gc_epoch = crate::current_gc_epoch();
    }

    fn charge_work(&mut self, units: u32) -> Option<bool> {
        if self.tasks.is_empty() {
            return None;
        }
        self.budget.as_mut().map(|budget| budget.charge(units))
    }

    fn observe_gc_epoch(&mut self) {
        if self.tasks.is_empty() {
            crate::runtime_failure("scatto runtime: checkpoint outside a dispatch\n");
        }
        self.observed_gc_epoch = crate::current_gc_epoch();
    }

    fn charge_checkpoint(&mut self) -> bool {
        if self.tasks.is_empty() {
            crate::runtime_failure("scatto runtime: checkpoint outside a dispatch\n");
        }
        self.charge_work(1).unwrap_or_else(|| {
            crate::runtime_failure("scatto runtime: checkpoint outside a dispatch\n")
        })
    }

    #[cfg(test)]
    fn checkpoint(&mut self) -> bool {
        self.observe_gc_epoch();
        self.charge_checkpoint()
    }

    #[cfg(test)]
    fn budget_yield_requested(&self) -> bool {
        self.budget
            .as_ref()
            .is_none_or(|budget| budget.reschedule_requested)
    }

    #[cfg(test)]
    fn budget_remaining_units(&self) -> u32 {
        self.budget
            .as_ref()
            .map_or(0, |budget| budget.remaining_units)
    }

    #[cfg(test)]
    fn observed_gc_epoch(&self) -> u64 {
        self.observed_gc_epoch
    }

    fn enter_native_quiescent(&mut self) {
        if self.state != WorkerState::Managed {
            crate::runtime_failure("scatto runtime: nested native transition\n");
        }
        self.state = WorkerState::NativeQuiescent;
        self.observed_gc_epoch = crate::current_gc_epoch();
    }

    fn exit_native_quiescent(&mut self) {
        if self.state != WorkerState::NativeQuiescent {
            crate::runtime_failure("scatto runtime: native transition not active\n");
        }
        self.state = WorkerState::Managed;
        self.observed_gc_epoch = crate::current_gc_epoch();
    }

    #[cfg(test)]
    fn enter_idle_quiescent(&mut self) {
        if self.state != WorkerState::Managed {
            crate::runtime_failure("scatto runtime: invalid idle transition\n");
        }
        self.state = WorkerState::IdleQuiescent;
        self.observed_gc_epoch = crate::current_gc_epoch();
    }

    #[cfg(test)]
    fn exit_idle_quiescent(&mut self) {
        if self.state != WorkerState::IdleQuiescent {
            crate::runtime_failure("scatto runtime: idle transition not active\n");
        }
        self.state = WorkerState::Managed;
        self.observed_gc_epoch = crate::current_gc_epoch();
    }
}

thread_local! {
    static WORKER: RefCell<WorkerContext> = const { RefCell::new(WorkerContext::new()) };
}

fn with_worker<T>(operation: impl FnOnce(&mut WorkerContext) -> T) -> T {
    claim_managed_thread();
    WORKER.with(|worker| operation(&mut worker.borrow_mut()))
}

fn bind_worker_context(registration: WorkerRegistration) {
    WORKER.with(|worker| worker.borrow_mut().bind(registration));
}

pub(crate) struct NativeBoundary {
    _not_send: PhantomData<*const ()>,
}

impl NativeBoundary {
    pub(crate) fn enter() -> Self {
        enter_native_quiescent();
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Drop for NativeBoundary {
    fn drop(&mut self) {
        exit_native_quiescent();
    }
}

fn enter_native_quiescent() {
    claim_managed_thread();
    publish_current_roots();
    with_worker(WorkerContext::enter_native_quiescent);
    if let Some(registration) = current_worker_registration() {
        set_registry_state(registration.id, WorkerState::NativeQuiescent).unwrap_or_else(|_| {
            crate::runtime_failure("scatto runtime: invalid worker transition\n")
        });
    }
    NATIVE_ACTIVE.with(|active| active.set(true));
    #[cfg(test)]
    NATIVE_ENTER_COUNT.fetch_add(1, Ordering::Relaxed);
}

fn exit_native_quiescent() {
    claim_managed_thread_with_native(true);
    if let Some(registration) = current_worker_registration() {
        let mut state = registry_lock();
        while state.stop_requested {
            #[cfg(test)]
            NATIVE_EXIT_WAIT_COUNT.fetch_add(1, Ordering::Release);
            state = registry()
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if let Some(record) = state.workers.get_mut(&registration.id) {
            record.state = WorkerState::Managed;
        }
        registry().changed.notify_all();
    }
    WORKER.with(|worker| worker.borrow_mut().exit_native_quiescent());
    NATIVE_ACTIVE.with(|active| active.set(false));
}

fn publish_current_roots() {
    let registration = WORKER.with(|worker| {
        let worker = worker.borrow();
        Some(WorkerRegistration {
            id: worker.id?,
            roots: worker.roots_publication.clone()?,
        })
    });
    let Some(registration) = registration else {
        return;
    };
    let roots = WORKER.with(|worker| worker.borrow().roots.snapshot());
    registration.roots.publish(roots);
}

pub(crate) fn safepoint() {
    if !STOP_REQUESTED.load(Ordering::Acquire) {
        return;
    }
    claim_managed_thread();
    let Some(registration) = current_worker_registration() else {
        return;
    };
    publish_current_roots();
    let mut state = registry_lock();
    loop {
        if !state.stop_requested || state.collector == Some(registration.id) {
            return;
        }
        let Some(record_state) = state
            .workers
            .get(&registration.id)
            .map(|record| record.state)
        else {
            return;
        };
        match record_state {
            WorkerState::ParkedGC => {
                state = registry()
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            WorkerState::Managed => {
                if let Some(record) = state.workers.get_mut(&registration.id) {
                    record.state = WorkerState::ParkedGC;
                }
                WORKER.with(|worker| {
                    worker.borrow_mut().state = WorkerState::ParkedGC;
                });
                registry().changed.notify_all();
                while state.stop_requested {
                    state = registry()
                        .changed
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                if let Some(record) = state.workers.get_mut(&registration.id) {
                    record.state = WorkerState::Managed;
                }
                WORKER.with(|worker| {
                    worker.borrow_mut().state = WorkerState::Managed;
                });
                registry().changed.notify_all();
                return;
            }
            WorkerState::NativeQuiescent
            | WorkerState::IdleQuiescent
            | WorkerState::Starting
            | WorkerState::Exiting => return,
        }
    }
}

pub(crate) struct GcSnapshot {
    pub(crate) epoch: u64,
    pub(crate) roots: Vec<RootEntry>,
    _guard: CollectionGuard,
}

struct CollectionGuard {
    serial: Option<MutexGuard<'static, ()>>,
}

impl CollectionGuard {
    fn new(serial: MutexGuard<'static, ()>) -> Self {
        Self {
            serial: Some(serial),
        }
    }
}

impl Drop for CollectionGuard {
    fn drop(&mut self) {
        let mut state = registry_lock();
        state.stop_requested = false;
        state.collector = None;
        STOP_REQUESTED.store(false, Ordering::Release);
        registry().changed.notify_all();
        drop(state);
        drop(self.serial.take());
    }
}

pub(crate) fn begin_gc(timeout: Duration) -> Result<GcSnapshot, StwError> {
    claim_managed_thread();
    let Some(registration) = current_worker_registration() else {
        return Err(StwError::NotManaged);
    };
    if STOP_REQUESTED.load(Ordering::Acquire) {
        safepoint();
        return Err(StwError::Coalesced);
    }
    let serial = loop {
        if STOP_REQUESTED.load(Ordering::Acquire) {
            safepoint();
            return Err(StwError::Coalesced);
        }
        match COLLECTOR_LOCK.try_lock() {
            Ok(serial) => break serial,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => thread::yield_now(),
        }
    };
    publish_current_roots();

    let mut state = registry_lock();
    let epoch = state.stop_epoch.wrapping_add(1).max(1);
    state.stop_epoch = epoch;
    state.stop_requested = true;
    state.collector = Some(registration.id);
    STOP_REQUESTED.store(true, Ordering::Release);
    registry().changed.notify_all();

    let deadline = Instant::now() + timeout;
    drop(state);
    crate::task::notify_scheduler_wakeup();
    let mut state = registry_lock();
    loop {
        let waiting = awaiting_workers(&state, registration.id);
        if waiting.is_empty() {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            drop(state);
            drop(CollectionGuard::new(serial));
            return Err(StwError::Watchdog { epoch, waiting });
        }
        let remaining = deadline.saturating_duration_since(now);
        let (next, timed_out) = registry()
            .changed
            .wait_timeout(state, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = next;
        if timed_out.timed_out() && Instant::now() >= deadline {
            let waiting = awaiting_workers(&state, registration.id);
            drop(state);
            drop(CollectionGuard::new(serial));
            return Err(StwError::Watchdog { epoch, waiting });
        }
    }

    let mut roots = Vec::new();
    for (id, record) in &state.workers {
        if *id == registration.id || record.state == WorkerState::Exiting {
            continue;
        }
        if matches!(
            record.state,
            WorkerState::ParkedGC | WorkerState::NativeQuiescent | WorkerState::IdleQuiescent
        ) {
            roots.extend(record.roots.snapshot());
        }
    }
    roots.extend(registration.roots.snapshot());
    drop(state);

    roots.extend(crate::task::root_snapshot());
    Ok(GcSnapshot {
        epoch,
        roots,
        _guard: CollectionGuard::new(serial),
    })
}

fn awaiting_workers(state: &RegistryState, collector: WorkerId) -> Vec<WorkerId> {
    state
        .workers
        .iter()
        .filter(|(id, record)| **id != collector && record.state == WorkerState::Managed)
        .map(|(id, _)| *id)
        .collect()
}

pub(crate) fn finish_gc(snapshot: GcSnapshot) {
    drop(snapshot);
}

pub(crate) fn push_root_frame(entries: usize, count: usize) {
    with_worker(|worker| worker.push_root_frame(entries, count));
}

pub(crate) fn pop_root_frame() -> bool {
    with_worker(WorkerContext::pop_root_frame)
}

#[cfg(test)]
pub(crate) fn root_depth() -> usize {
    with_worker(|worker| worker.roots.depth())
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn root_snapshot() -> Vec<RootEntry> {
    with_worker(|worker| worker.roots.snapshot())
}

pub(crate) fn current_task() -> Option<i64> {
    with_worker(|worker| worker.tasks.last().copied())
}

pub(crate) fn current_worker_id() -> Option<WorkerId> {
    with_worker(|worker| worker.id)
}

pub(crate) fn leave_task(handle: i64) -> bool {
    with_worker(|worker| worker.leave_task(handle))
}

pub(crate) fn begin_dispatch(handle: i64) {
    safepoint();
    let now = Instant::now();
    with_worker(|worker| worker.begin_dispatch(handle, now));
}

#[cfg(test)]
pub(crate) fn charge_work(units: u32) -> bool {
    with_worker(|worker| {
        worker.charge_work(units).unwrap_or_else(|| {
            crate::runtime_failure("scatto runtime: work charge outside a dispatch\n")
        })
    })
}

pub(crate) fn observe_gc_epoch() {
    safepoint();
    with_worker(WorkerContext::observe_gc_epoch);
}

pub(crate) fn charge_checkpoint() -> bool {
    safepoint();
    with_worker(WorkerContext::charge_checkpoint)
}

#[cfg(test)]
pub(crate) fn checkpoint() -> bool {
    safepoint();
    with_worker(WorkerContext::checkpoint)
}

#[cfg(test)]
pub(crate) fn budget_yield_requested() -> bool {
    with_worker(|worker| worker.budget_yield_requested())
}

#[cfg(test)]
pub(crate) fn budget_remaining_units() -> u32 {
    with_worker(|worker| worker.budget_remaining_units())
}

#[cfg(test)]
pub(crate) fn observed_gc_epoch() -> u64 {
    with_worker(|worker| worker.observed_gc_epoch())
}

#[cfg(test)]
pub(crate) fn is_native_quiescent() -> bool {
    NATIVE_ACTIVE.with(Cell::get)
}

#[cfg(test)]
pub(crate) fn native_enter_count() -> u64 {
    NATIVE_ENTER_COUNT.load(Ordering::Relaxed)
}

#[cfg(test)]
fn native_exit_wait_count() -> u64 {
    NATIVE_EXIT_WAIT_COUNT.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) struct TestWorkerGuard {
    id: WorkerId,
}

#[cfg(test)]
impl TestWorkerGuard {
    pub(crate) fn id(&self) -> WorkerId {
        self.id
    }
}

#[cfg(test)]
impl Drop for TestWorkerGuard {
    fn drop(&mut self) {
        if !crate::task::unregister_test_worker(self.id) {
            crate::runtime_failure(
                "scatto runtime: test worker exit rejected because task ownership could not be transferred\n",
            );
        }
        unregister_current_worker();
        MANAGED_ACCESS.with(|access| access.set(false));
        NATIVE_ACTIVE.with(|active| active.set(false));
        WORKER.with(|worker| worker.borrow_mut().reset());
    }
}

#[cfg(test)]
pub(crate) fn begin_test_worker_thread() -> Result<TestWorkerGuard, RegistryError> {
    NATIVE_ACTIVE.with(|active| active.set(false));
    MANAGED_ACCESS.with(|access| access.set(false));
    let registration = register_current_worker()?;
    let id = registration.id;
    bind_worker_context(registration);
    MANAGED_ACCESS.with(|access| access.set(true));
    Ok(TestWorkerGuard { id })
}

#[cfg(test)]
pub(crate) fn registered_worker_count() -> usize {
    registry_lock().workers.len()
}

#[cfg(test)]
pub(crate) fn registered_worker_state(id: WorkerId) -> Option<WorkerState> {
    registry_lock().workers.get(&id).map(|record| record.state)
}

#[cfg(test)]
pub(crate) fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn test_safepoint() {
    safepoint();
}

#[cfg(test)]
pub(crate) fn enter_test_idle_quiescent() {
    claim_managed_thread();
    publish_current_roots();
    with_worker(WorkerContext::enter_idle_quiescent);
    if let Some(registration) = current_worker_registration() {
        set_registry_state(registration.id, WorkerState::IdleQuiescent).unwrap_or_else(|_| {
            crate::runtime_failure("scatto runtime: invalid worker transition\n")
        });
    }
}

#[cfg(test)]
pub(crate) fn exit_test_idle_quiescent() {
    if let Some(registration) = current_worker_registration() {
        let mut state = registry_lock();
        while state.stop_requested {
            state = registry()
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if let Some(record) = state.workers.get_mut(&registration.id) {
            record.state = WorkerState::Managed;
        }
        registry().changed.notify_all();
    }
    with_worker(WorkerContext::exit_idle_quiescent);
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkerIdentity {
    id: Option<u64>,
    state: WorkerState,
}

#[cfg(test)]
fn worker_identity() -> WorkerIdentity {
    WORKER.with(|worker| {
        let worker = worker.borrow();
        WorkerIdentity {
            id: worker.id,
            state: worker.state,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_lock;
    use std::hint::black_box;
    use std::process::Command;

    const FOREIGN_THREAD_MESSAGE: &str = "scatto runtime: managed call from a foreign thread";
    const OWNER_READY_MARKER: &str = "owner-ready";

    #[test]
    fn root_frames_are_lifo_and_snapshotted() {
        let _guard = test_lock();
        let start = root_depth();
        let mut entry = RootEntry {
            address: 17,
            descriptor: 23,
        };

        push_root_frame(&mut entry as *mut RootEntry as usize, 1);
        let snapshot = root_snapshot();
        assert_eq!(root_depth(), start + 1);
        assert_eq!(snapshot.last().copied().map(|root| root.address), Some(17));
        assert!(pop_root_frame());
        assert_eq!(root_depth(), start);
        assert!(!pop_root_frame());
    }

    #[test]
    fn task_context_is_nested_and_requires_lifo_exit() {
        let _guard = test_lock();
        begin_dispatch(41);
        begin_dispatch(42);

        assert!(!leave_task(41));
        assert!(leave_task(42));
        assert!(leave_task(41));
        assert!(!leave_task(41));
    }

    #[test]
    fn worker_identity_is_stable_across_a_native_transition() {
        let _guard = test_lock();
        claim_managed_thread();
        let before = worker_identity();
        assert!(before.id.is_some_and(|id| id != 0));
        {
            let _native = NativeBoundary::enter();
            assert_eq!(worker_identity().id, before.id);
        }
        assert_eq!(worker_identity().id, before.id);
    }

    #[test]
    fn worker_state_tracks_claim_and_native_transition() {
        let _guard = test_lock();
        assert_eq!(worker_identity().state, WorkerState::Starting);
        claim_managed_thread();
        assert_eq!(worker_identity().state, WorkerState::Managed);
        {
            let _native = NativeBoundary::enter();
            assert_eq!(worker_identity().state, WorkerState::NativeQuiescent);
        }
        assert_eq!(worker_identity().state, WorkerState::Managed);
    }

    #[test]
    fn worker_exit_completes_an_active_rendezvous() {
        let _guard = test_lock();
        claim_managed_thread();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exiting_tx, exiting_rx) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            let worker_guard = begin_test_worker_thread().expect("second worker");
            ready_tx.send(worker_guard.id()).unwrap();
            while !stop_requested() {
                thread::yield_now();
            }
            drop(worker_guard);
            exiting_tx.send(()).unwrap();
        });

        let worker_id = ready_rx.recv().unwrap();
        let snapshot =
            begin_gc(Duration::from_millis(500)).expect("worker exit must release the rendezvous");
        finish_gc(snapshot);

        exiting_rx.recv().unwrap();
        handle.join().unwrap();
        assert_eq!(registered_worker_state(worker_id), None);
        assert_eq!(registered_worker_count(), 1);
        assert!(!stop_requested());
    }

    #[test]
    fn exiting_worker_roots_remain_in_frozen_gc_snapshot() {
        let _guard = test_lock();
        claim_managed_thread();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            let worker_guard = begin_test_worker_thread().expect("second worker");
            let worker_id = worker_guard.id();
            let mut entry = RootEntry {
                address: 0x5ca7,
                descriptor: 0x29,
            };
            push_root_frame(&mut entry as *mut RootEntry as usize, 1);
            enter_test_idle_quiescent();
            ready_tx.send(worker_id).expect("report quiescent worker");
            exit_rx.recv().expect("wait for frozen snapshot");
            drop(worker_guard);
        });

        let worker_id = ready_rx.recv().expect("quiescent worker identity");
        let snapshot = begin_gc(Duration::from_millis(500))
            .expect("idle worker roots must be included in the snapshot");
        assert!(
            snapshot
                .roots
                .iter()
                .any(|root| root.address == 0x5ca7 && root.descriptor == 0x29)
        );

        exit_tx.send(()).expect("allow worker shutdown");
        handle.join().expect("worker exits cleanly");
        assert_eq!(registered_worker_state(worker_id), None);
        assert!(
            snapshot
                .roots
                .iter()
                .any(|root| root.address == 0x5ca7 && root.descriptor == 0x29)
        );

        finish_gc(snapshot);
        assert_eq!(registered_worker_count(), 1);
        assert!(!stop_requested());
    }

    #[test]
    fn worker_entering_native_quiescence_completes_an_active_rendezvous() {
        let _guard = test_lock();
        claim_managed_thread();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (native_tx, native_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            let worker_guard = begin_test_worker_thread().expect("second worker");
            ready_tx.send(worker_guard.id()).unwrap();
            while !stop_requested() {
                thread::yield_now();
            }
            let _native = NativeBoundary::enter();
            native_tx.send(worker_guard.id()).unwrap();
            resume_rx.recv().unwrap();
        });

        let worker_id = ready_rx.recv().unwrap();
        let snapshot = begin_gc(Duration::from_millis(500))
            .expect("native-quiescent entry must release the rendezvous");
        assert_eq!(
            registered_worker_state(worker_id),
            Some(WorkerState::NativeQuiescent)
        );
        native_rx.recv().unwrap();
        finish_gc(snapshot);

        resume_tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(registered_worker_count(), 1);
        assert!(!stop_requested());
    }

    #[test]
    fn native_worker_roots_stay_frozen_until_gc_releases_the_boundary() {
        let _guard = test_lock();
        claim_managed_thread();

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let (returned_tx, returned_rx) = std::sync::mpsc::channel();
        let wait_count_before = native_exit_wait_count();
        let handle = thread::spawn(move || {
            let worker_guard = begin_test_worker_thread().expect("second worker");
            let mut entry = RootEntry {
                address: 0x5ca7,
                descriptor: 0x29,
            };
            push_root_frame(&mut entry as *mut RootEntry as usize, 1);
            let native = NativeBoundary::enter();
            ready_tx
                .send(worker_guard.id())
                .expect("report native worker");
            resume_rx.recv().expect("wait for collection snapshot");
            drop(native);
            returned_tx.send(()).expect("report native return");
        });

        let worker_id = ready_rx.recv().expect("native worker identity");
        let snapshot = begin_gc(Duration::from_millis(500))
            .expect("native-quiescent worker must complete the rendezvous");
        assert_eq!(
            registered_worker_state(worker_id),
            Some(WorkerState::NativeQuiescent)
        );
        assert!(
            snapshot
                .roots
                .iter()
                .any(|root| { root.address == 0x5ca7 && root.descriptor == 0x29 })
        );

        resume_tx.send(()).expect("allow native return attempt");
        let wait_deadline = Instant::now() + Duration::from_millis(500);
        while native_exit_wait_count() == wait_count_before && Instant::now() < wait_deadline {
            thread::yield_now();
        }
        let return_wait_observed = native_exit_wait_count() > wait_count_before;
        let early_return = returned_rx.try_recv();
        let returned_while_gc_active = early_return.is_ok();
        assert!(
            snapshot
                .roots
                .iter()
                .any(|root| { root.address == 0x5ca7 && root.descriptor == 0x29 })
        );

        finish_gc(snapshot);
        let returned_after_release =
            early_return.is_ok() || returned_rx.recv_timeout(Duration::from_millis(500)).is_ok();
        handle.join().expect("native worker exits cleanly");
        assert_eq!(registered_worker_count(), 1);
        assert!(!stop_requested());
        assert!(
            return_wait_observed,
            "native boundary did not enter the GC stop wait"
        );
        assert!(
            !returned_while_gc_active,
            "native boundary returned before GC released the stop"
        );
        assert!(
            returned_after_release,
            "native boundary did not return after GC released the stop"
        );
    }

    /// Fixed-seed generator for the P2c three-worker interleavings. The
    /// sequence is deterministic; thread scheduling is still controlled by the
    /// OS, so the jitter only widens the set of observed park orders.
    struct P2cRng(u64);

    impl P2cRng {
        fn new(seed: u64) -> Self {
            Self(seed | 1)
        }

        fn jitter(&mut self, bound: u64) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % bound) as u32
        }
    }

    const P2C_SEED: u64 = 0x5CA7_702C_2026;

    /// Keeps the managed pointer in a stable heap slot so the published root
    /// entry stays valid even when the wrapper moves on the stack.
    struct P2cRoot {
        value: Box<usize>,
        entry: RootEntry,
    }

    impl P2cRoot {
        fn new(bytes: &[u8]) -> Self {
            let mut value =
                Box::new(
                    unsafe { crate::scatto_rt_string_new(bytes.as_ptr(), bytes.len()) } as usize,
                );
            let entry = RootEntry {
                address: &mut *value as *mut usize as usize,
                descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const _ as usize,
            };
            Self { value, entry }
        }

        fn pointer(&self) -> usize {
            *self.value
        }

        fn push(&mut self) {
            // SAFETY: the heap-backed slot and entry outlive the matching pop.
            unsafe { crate::scatto_rt_roots_push(&mut self.entry, 1) };
        }
    }

    #[test]
    fn p2c_three_workers_coalesced_collection_observes_epoch_advance() {
        const REPETITIONS: usize = 100;
        const COLLECTOR_BYTES: &[u8] = b"p2c-collector-root";
        const COALESCED_BYTES: &[u8] = b"p2c-coalesced-root";
        const MAIN_BYTES: &[u8] = b"p2c-main-root";

        let _guard = test_lock();
        let _limit = raise_test_managed_worker_limit(3);
        claim_managed_thread();
        crate::scatto_rt_gc_stress(0);
        crate::scatto_rt_gc_collect();

        let mut rng = P2cRng::new(P2C_SEED);
        for iteration in 0..REPETITIONS {
            let epoch_before = crate::current_gc_epoch();
            let barrier = Arc::new(std::sync::Barrier::new(3));

            // W1 becomes the active collector.
            let collector_barrier = barrier.clone();
            let (collector_ready_tx, collector_ready_rx) = std::sync::mpsc::channel();
            let (collector_start_tx, collector_start_rx) = std::sync::mpsc::channel();
            let (collector_release_tx, collector_release_rx) = std::sync::mpsc::channel();
            let (collector_result_tx, collector_result_rx) = std::sync::mpsc::channel();
            let collector = thread::spawn(move || {
                let _worker_guard = begin_test_worker_thread().expect("collector worker");
                let mut root = P2cRoot::new(COLLECTOR_BYTES);
                root.push();
                collector_ready_tx.send(root.pointer()).unwrap();
                collector_barrier.wait();
                collector_start_rx.recv().unwrap();
                let result = crate::collect_garbage_with_timeout(Duration::from_millis(500));
                collector_result_tx.send(result).unwrap();
                collector_release_rx.recv().unwrap();
                crate::scatto_rt_roots_pop();
            });

            // W2 coalesces behind W1 and only completes after an epoch advance.
            let coalesced_barrier = barrier.clone();
            let (coalesced_ready_tx, coalesced_ready_rx) = std::sync::mpsc::channel();
            let (coalesced_release_tx, coalesced_release_rx) = std::sync::mpsc::channel();
            let (coalesced_result_tx, coalesced_result_rx) = std::sync::mpsc::channel();
            let jitter = rng.jitter(4);
            let coalesced = thread::spawn(move || {
                let _worker_guard = begin_test_worker_thread().expect("coalesced worker");
                let mut root = P2cRoot::new(COALESCED_BYTES);
                root.push();
                coalesced_ready_tx.send(root.pointer()).unwrap();
                coalesced_barrier.wait();
                for _ in 0..jitter {
                    thread::yield_now();
                }
                while !stop_requested() {
                    std::hint::spin_loop();
                }
                let result = crate::collect_garbage_with_timeout(Duration::from_millis(500));
                coalesced_result_tx.send(result).unwrap();
                coalesced_release_rx.recv().unwrap();
                crate::scatto_rt_roots_pop();
            });

            // W0 is the main test thread and also coalesces.
            let mut main_root = P2cRoot::new(MAIN_BYTES);
            main_root.push();
            let main_text = main_root.pointer();

            let collector_text = collector_ready_rx.recv().unwrap();
            let coalesced_text = coalesced_ready_rx.recv().unwrap();
            barrier.wait();

            collector_start_tx.send(()).unwrap();
            let main_jitter = rng.jitter(4);
            for _ in 0..main_jitter {
                thread::yield_now();
            }
            while !stop_requested() {
                std::hint::spin_loop();
            }
            let main_result = crate::collect_garbage_with_timeout(Duration::from_millis(500));

            let collector_result = collector_result_rx.recv().unwrap();
            let coalesced_result = coalesced_result_rx.recv().unwrap();
            assert_eq!(
                main_result,
                Ok(()),
                "iteration {iteration}: coalesced main request must succeed"
            );
            assert_eq!(
                collector_result,
                Ok(()),
                "iteration {iteration}: collector must complete"
            );
            assert_eq!(
                coalesced_result,
                Ok(()),
                "iteration {iteration}: coalesced worker request must succeed"
            );
            assert!(
                crate::current_gc_epoch() > epoch_before,
                "iteration {iteration}: coalesced callers must observe a real epoch advance"
            );
            assert_eq!(crate::object_bytes(main_text), MAIN_BYTES);
            assert_eq!(crate::object_bytes(collector_text), COLLECTOR_BYTES);
            assert_eq!(crate::object_bytes(coalesced_text), COALESCED_BYTES);

            collector_release_tx.send(()).unwrap();
            coalesced_release_tx.send(()).unwrap();
            collector.join().unwrap();
            coalesced.join().unwrap();
            assert_eq!(
                registered_worker_count(),
                1,
                "iteration {iteration}: worker exit must not leak registrations"
            );
            crate::scatto_rt_roots_pop();
        }
    }

    #[test]
    fn p2c_three_worker_coalesced_caller_fails_closed_when_collector_aborts() {
        const REPETITIONS: usize = 100;
        const WATCHDOG: Duration = Duration::from_millis(30);
        const COLLECTOR_BYTES: &[u8] = b"p2c-abort-collector-root";
        const STUCK_BYTES: &[u8] = b"p2c-abort-stuck-root";
        const MAIN_BYTES: &[u8] = b"p2c-abort-main-root";
        const PROBE_BYTES: &[u8] = b"p2c-abort-unrooted-probe";

        let _guard = test_lock();
        let _limit = raise_test_managed_worker_limit(3);
        claim_managed_thread();
        crate::scatto_rt_gc_stress(0);
        crate::scatto_rt_gc_collect();

        let mut rng = P2cRng::new(P2C_SEED ^ 0xA11);
        for iteration in 0..REPETITIONS {
            // The probe stays unrooted: a partial sweep would reclaim it.
            let probe =
                unsafe { crate::scatto_rt_string_new(PROBE_BYTES.as_ptr(), PROBE_BYTES.len()) }
                    as usize;
            let probe_bytes = crate::object_bytes(probe).to_vec();
            let live_before = crate::scatto_rt_gc_live_bytes();
            let epoch_before = crate::current_gc_epoch();
            let barrier = Arc::new(std::sync::Barrier::new(3));

            // W1 starts the collection but one registered worker never parks.
            let collector_barrier = barrier.clone();
            let (collector_ready_tx, collector_ready_rx) = std::sync::mpsc::channel();
            let (collector_start_tx, collector_start_rx) = std::sync::mpsc::channel();
            let (collector_release_tx, collector_release_rx) = std::sync::mpsc::channel();
            let (collector_result_tx, collector_result_rx) = std::sync::mpsc::channel();
            let collector = thread::spawn(move || {
                let _worker_guard = begin_test_worker_thread().expect("collector worker");
                let mut root = P2cRoot::new(COLLECTOR_BYTES);
                root.push();
                collector_ready_tx.send(root.pointer()).unwrap();
                collector_barrier.wait();
                collector_start_rx.recv().unwrap();
                let result = crate::collect_garbage_with_timeout(WATCHDOG);
                collector_result_tx.send(result).unwrap();
                collector_release_rx.recv().unwrap();
                crate::scatto_rt_roots_pop();
            });

            // W2 stays `Managed` for the whole epoch by never touching a
            // safepoint, so the rendezvous cannot complete.
            let stuck_barrier = barrier.clone();
            let (stuck_ready_tx, stuck_ready_rx) = std::sync::mpsc::channel();
            let (stuck_release_tx, stuck_release_rx) = std::sync::mpsc::channel();
            let stuck = thread::spawn(move || {
                let _worker_guard = begin_test_worker_thread().expect("stuck worker");
                let mut root = P2cRoot::new(STUCK_BYTES);
                root.push();
                stuck_ready_tx.send(root.pointer()).unwrap();
                stuck_barrier.wait();
                while stuck_release_rx.try_recv().is_err() {
                    thread::yield_now();
                }
                crate::scatto_rt_roots_pop();
            });

            // W0 is the main test thread and coalesces behind W1, then must
            // fail closed because the aborted epoch never advanced.
            let mut main_root = P2cRoot::new(MAIN_BYTES);
            main_root.push();
            let main_text = main_root.pointer();

            let collector_text = collector_ready_rx.recv().unwrap();
            let stuck_text = stuck_ready_rx.recv().unwrap();
            barrier.wait();

            collector_start_tx.send(()).unwrap();
            let main_jitter = rng.jitter(4);
            for _ in 0..main_jitter {
                thread::yield_now();
            }
            while !stop_requested() {
                std::hint::spin_loop();
            }
            let main_result = crate::collect_garbage_with_timeout(WATCHDOG);

            let collector_result = collector_result_rx.recv().unwrap();
            assert!(
                matches!(collector_result, Err(StwError::Watchdog { .. })),
                "iteration {iteration}: collector must abort on the stuck worker, got {collector_result:?}"
            );
            assert_eq!(
                main_result,
                Err(StwError::CoalescedWithoutProgress),
                "iteration {iteration}: coalesced caller must not fake progress"
            );
            assert_eq!(
                crate::current_gc_epoch(),
                epoch_before,
                "iteration {iteration}: aborted rendezvous must not publish an epoch"
            );
            assert!(
                !stop_requested(),
                "iteration {iteration}: watchdog abort must clear the stop request"
            );
            assert_eq!(
                crate::scatto_rt_gc_live_bytes(),
                live_before,
                "iteration {iteration}: aborted rendezvous must not sweep"
            );
            assert_eq!(crate::object_bytes(probe), probe_bytes.as_slice());
            assert_eq!(crate::object_bytes(main_text), MAIN_BYTES);
            assert_eq!(crate::object_bytes(collector_text), COLLECTOR_BYTES);
            assert_eq!(crate::object_bytes(stuck_text), STUCK_BYTES);

            stuck_release_tx.send(()).unwrap();
            collector_release_tx.send(()).unwrap();
            collector.join().unwrap();
            stuck.join().unwrap();
            crate::scatto_rt_roots_pop();
            crate::scatto_rt_gc_collect();
        }
    }

    #[test]
    fn native_boundary_refreshes_epoch_and_restores_managed_access() {
        let _guard = test_lock();
        let before = crate::current_gc_epoch();
        {
            let _native = NativeBoundary::enter();
            assert!(is_native_quiescent());
            crate::GC_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        assert!(!is_native_quiescent());
        let after = crate::current_gc_epoch();
        assert!(after > before);
        assert_eq!(observed_gc_epoch(), after);

        let start = root_depth();
        let mut entry = RootEntry {
            address: 31,
            descriptor: 37,
        };
        push_root_frame(&mut entry as *mut RootEntry as usize, 1);
        assert_eq!(root_depth(), start + 1);
        assert!(pop_root_frame());
    }

    #[test]
    #[ignore = "child process test"]
    fn native_reentry_child() {
        let _guard = test_lock();
        let _native = NativeBoundary::enter();
        eprintln!("{OWNER_READY_MARKER}");
        crate::scatto_rt_gc_collect();
    }

    #[test]
    fn managed_access_during_native_transition_is_rejected() {
        let output = Command::new(std::env::current_exe().expect("test executable path"))
            .args([
                "--exact",
                "worker::tests::native_reentry_child",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .expect("fatal child process");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(70), "stderr: {stderr}");
        assert!(
            stderr.contains("scatto runtime: managed call while native-quiescent"),
            "stderr: {stderr}"
        );
        assert!(stderr.contains(OWNER_READY_MARKER), "stderr: {stderr}");
    }

    #[test]
    fn worker_budget_charges_128_units_before_requesting_yield() {
        let _guard = test_lock();
        begin_dispatch(1);
        for _ in 0..127 {
            assert!(!charge_work(1));
        }
        assert!(charge_work(1));
        assert!(budget_yield_requested());
        assert!(leave_task(1));
    }

    #[test]
    fn worker_budget_soft_quantum_requests_yield() {
        let now = Instant::now();
        let mut budget = ExecutionBudget::new(now);
        assert!(!budget.charge(16));
        budget.quantum_started = now
            .checked_sub(Duration::from_millis(2))
            .expect("test monotonic anchor");
        assert!(budget.charge(16));
        assert!(budget.charge(16));
    }

    #[test]
    fn worker_budget_new_dispatch_resets_units() {
        let _guard = test_lock();
        begin_dispatch(1);
        assert!(!charge_work(5));
        begin_dispatch(2);
        assert_eq!(budget_remaining_units(), WORK_UNITS_PER_DISPATCH);
        assert!(leave_task(2));
        assert!(leave_task(1));
    }

    #[test]
    fn checkpoint_observes_collection_epoch_without_resetting_budget() {
        let _guard = test_lock();
        begin_dispatch(7);
        let before = crate::current_gc_epoch();
        assert_eq!(observed_gc_epoch(), before);

        assert!(!checkpoint());
        assert_eq!(budget_remaining_units(), WORK_UNITS_PER_DISPATCH - 1);

        crate::scatto_rt_gc_collect();
        let after = crate::current_gc_epoch();
        assert!(after > before);
        assert_eq!(observed_gc_epoch(), before);

        assert!(!checkpoint());
        assert_eq!(observed_gc_epoch(), after);
        assert_eq!(budget_remaining_units(), WORK_UNITS_PER_DISPATCH - 2);

        begin_dispatch(8);
        assert_eq!(observed_gc_epoch(), after);
        assert!(leave_task(8));
        assert!(leave_task(7));
    }

    #[test]
    #[ignore = "child process test"]
    fn foreign_thread_budget_child() {
        let _guard = test_lock();
        begin_dispatch(1);
        eprintln!("{OWNER_READY_MARKER}");
        let _ = thread::spawn(|| {
            charge_work(1);
        })
        .join();
    }

    #[test]
    fn foreign_thread_budget_is_rejected() {
        let output = Command::new(std::env::current_exe().expect("test executable path"))
            .args([
                "--exact",
                "worker::tests::foreign_thread_budget_child",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .expect("fatal child process");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(70), "stderr: {stderr}");
        assert!(stderr.contains(FOREIGN_THREAD_MESSAGE), "stderr: {stderr}");
        assert!(stderr.contains(OWNER_READY_MARKER), "stderr: {stderr}");
    }

    #[test]
    #[ignore = "child process test"]
    fn budget_charge_without_dispatch_child() {
        let _guard = test_lock();
        eprintln!("{OWNER_READY_MARKER}");
        charge_work(1);
    }

    #[test]
    fn budget_charge_without_dispatch_is_rejected() {
        let output = Command::new(std::env::current_exe().expect("test executable path"))
            .args([
                "--exact",
                "worker::tests::budget_charge_without_dispatch_child",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .expect("fatal child process");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(70), "stderr: {stderr}");
        assert!(
            stderr.contains("scatto runtime: work charge outside a dispatch"),
            "stderr: {stderr}"
        );
        assert!(stderr.contains(OWNER_READY_MARKER), "stderr: {stderr}");
    }

    #[test]
    #[ignore = "child process test"]
    fn checkpoint_without_dispatch_child() {
        let _guard = test_lock();
        eprintln!("{OWNER_READY_MARKER}");
        checkpoint();
    }

    #[test]
    fn checkpoint_without_dispatch_is_rejected() {
        let output = Command::new(std::env::current_exe().expect("test executable path"))
            .args([
                "--exact",
                "worker::tests::checkpoint_without_dispatch_child",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .expect("fatal child process");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(70), "stderr: {stderr}");
        assert!(
            stderr.contains("scatto runtime: checkpoint outside a dispatch"),
            "stderr: {stderr}"
        );
        assert!(stderr.contains(OWNER_READY_MARKER), "stderr: {stderr}");
    }

    #[test]
    #[ignore = "release-only P1 worker budget microbenchmark"]
    fn p1_worker_budget_charge_microbenchmark() {
        const QUANTA_PER_SAMPLE: usize = 1_000;
        const SAMPLES: usize = 20;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        let _guard = test_lock();
        let mut baseline = Vec::with_capacity(SAMPLES);
        let mut direct = Vec::with_capacity(SAMPLES);
        let mut runtime = Vec::with_capacity(SAMPLES);

        for _ in 0..SAMPLES + 3 {
            let started = Instant::now();
            let mut baseline_accumulator = 0_u64;
            for _ in 0..QUANTA_PER_SAMPLE {
                for unit in 0..WORK_UNITS_PER_DISPATCH {
                    baseline_accumulator =
                        baseline_accumulator.wrapping_add(black_box(u64::from(unit)));
                }
            }
            black_box(baseline_accumulator);
            baseline.push(started.elapsed().as_nanos() as f64);

            let now = Instant::now();
            let started = Instant::now();
            let mut direct_accumulator = 0_u64;
            for _ in 0..QUANTA_PER_SAMPLE {
                let mut budget = ExecutionBudget::new(now);
                for _ in 0..WORK_UNITS_PER_DISPATCH {
                    direct_accumulator =
                        direct_accumulator.wrapping_add(u64::from(budget.charge(1)));
                }
            }
            black_box(direct_accumulator);
            direct.push(started.elapsed().as_nanos() as f64);

            let started = Instant::now();
            let mut runtime_accumulator = 0_u64;
            for _ in 0..QUANTA_PER_SAMPLE {
                begin_dispatch(1);
                for _ in 0..WORK_UNITS_PER_DISPATCH {
                    runtime_accumulator =
                        runtime_accumulator.wrapping_add(u64::from(charge_work(1)));
                }
                assert!(budget_yield_requested());
                assert!(leave_task(1));
            }
            black_box(runtime_accumulator);
            runtime.push(started.elapsed().as_nanos() as f64);
        }

        baseline.drain(..3);
        direct.drain(..3);
        runtime.drain(..3);
        let units = (QUANTA_PER_SAMPLE * WORK_UNITS_PER_DISPATCH as usize) as f64;
        let baseline_ns_per_unit = median(&mut baseline) / units;
        let direct_ns_per_unit = median(&mut direct) / units;
        let runtime_ns_per_unit = median(&mut runtime) / units;

        println!(
            "samples={SAMPLES} units_per_sample={units:.0} baseline_ns_per_unit={baseline_ns_per_unit:.3} direct_ns_per_unit={direct_ns_per_unit:.3} runtime_ns_per_unit={runtime_ns_per_unit:.3} overhead_ns_per_unit={:.3} runtime_units_per_second={:.0}",
            runtime_ns_per_unit - baseline_ns_per_unit,
            1_000_000_000.0 / runtime_ns_per_unit,
        );
    }

    #[test]
    #[ignore = "release-only P1 native transition microbenchmark"]
    fn p1_native_transition_microbenchmark() {
        const TRANSITIONS_PER_SAMPLE: usize = 100_000;
        const SAMPLES: usize = 20;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        let _guard = test_lock();
        let mut durations = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES + 3 {
            let started = Instant::now();
            for _ in 0..TRANSITIONS_PER_SAMPLE {
                let boundary = NativeBoundary::enter();
                std::hint::black_box(&boundary);
            }
            durations.push(started.elapsed().as_nanos() as f64);
        }
        durations.drain(..3);
        let ns = median(&mut durations) / TRANSITIONS_PER_SAMPLE as f64;
        println!(
            "samples={SAMPLES} transitions_per_sample={TRANSITIONS_PER_SAMPLE} ns_per_transition={ns:.3} transitions_per_second={:.0}",
            1_000_000_000.0 / ns,
        );
    }

    #[test]
    #[ignore = "release-only P1 managed runtime fast-path microbenchmark"]
    fn p1_runtime_fastpath_microbenchmark() {
        const FAST_OPS_PER_SAMPLE: usize = 100_000;
        const ALLOCS_PER_SAMPLE: usize = 10_000;
        const SAMPLES: usize = 20;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        #[inline(never)]
        fn baseline_once() -> u64 {
            1
        }

        #[inline(never)]
        fn claim_once() -> u64 {
            claim_managed_thread();
            1
        }

        #[inline(never)]
        fn root_once(entry: &mut RootEntry) -> u64 {
            push_root_frame(entry as *mut RootEntry as usize, 1);
            u64::from(pop_root_frame())
        }

        let _guard = test_lock();
        claim_managed_thread();
        let source = b"benchmark";
        // SAFETY: `source` is readable for its full length and the runtime
        // returns either a live managed String or terminates the process.
        let text = unsafe { crate::scatto_rt_string_new(source.as_ptr(), source.len()) };
        assert!(!text.is_null());
        let mut text_value = text as usize;
        let mut text_root = RootEntry {
            address: &mut text_value as *mut usize as usize,
            descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const _ as usize,
        };
        push_root_frame(&mut text_root as *mut RootEntry as usize, 1);

        let mut baseline = Vec::with_capacity(SAMPLES);
        let mut claim = Vec::with_capacity(SAMPLES);
        let mut root = Vec::with_capacity(SAMPLES);
        let mut object_access = Vec::with_capacity(SAMPLES);
        let mut allocation = Vec::with_capacity(SAMPLES);

        for _ in 0..SAMPLES + 3 {
            let started = Instant::now();
            let mut accumulator = 0_u64;
            for _ in 0..FAST_OPS_PER_SAMPLE {
                accumulator = accumulator.wrapping_add(black_box(baseline_once()));
            }
            black_box(accumulator);
            baseline.push(started.elapsed().as_nanos() as f64);

            let started = Instant::now();
            let mut accumulator = 0_u64;
            for _ in 0..FAST_OPS_PER_SAMPLE {
                accumulator = accumulator.wrapping_add(black_box(claim_once()));
            }
            black_box(accumulator);
            claim.push(started.elapsed().as_nanos() as f64);

            let started = Instant::now();
            let mut accumulator = 0_u64;
            for _ in 0..FAST_OPS_PER_SAMPLE {
                accumulator = accumulator.wrapping_add(black_box(root_once(&mut text_root)));
            }
            black_box(accumulator);
            root.push(started.elapsed().as_nanos() as f64);

            let started = Instant::now();
            let mut accumulator = 0_u64;
            for _ in 0..FAST_OPS_PER_SAMPLE {
                // SAFETY: `text` is a live managed String retained by
                // `text_root` and is only read during the sample.
                let length = unsafe { crate::scatto_rt_string_len(text) };
                accumulator = accumulator.wrapping_add(length as u64);
            }
            black_box(accumulator);
            object_access.push(started.elapsed().as_nanos() as f64);

            crate::scatto_rt_gc_collect();
            let started = Instant::now();
            let mut accumulator = 0_u64;
            for _ in 0..ALLOCS_PER_SAMPLE {
                // SAFETY: `source` is readable for its full length and each
                // result is kept live until the post-sample collection.
                let allocated =
                    unsafe { crate::scatto_rt_string_new(source.as_ptr(), source.len()) };
                accumulator = accumulator.wrapping_add(allocated as usize as u64);
            }
            black_box(accumulator);
            allocation.push(started.elapsed().as_nanos() as f64);
            crate::scatto_rt_gc_collect();
        }

        assert!(pop_root_frame());
        crate::scatto_rt_gc_collect();
        baseline.drain(..3);
        claim.drain(..3);
        root.drain(..3);
        object_access.drain(..3);
        allocation.drain(..3);
        let baseline_ns = median(&mut baseline) / FAST_OPS_PER_SAMPLE as f64;
        let claim_ns = median(&mut claim) / FAST_OPS_PER_SAMPLE as f64;
        let root_ns = median(&mut root) / FAST_OPS_PER_SAMPLE as f64;
        let object_access_ns = median(&mut object_access) / FAST_OPS_PER_SAMPLE as f64;
        let allocation_ns = median(&mut allocation) / ALLOCS_PER_SAMPLE as f64;
        println!(
            "samples={SAMPLES} fast_ops_per_sample={FAST_OPS_PER_SAMPLE} allocs_per_sample={ALLOCS_PER_SAMPLE} baseline_ns={baseline_ns:.3} claim_ns={claim_ns:.3} root_push_pop_ns={root_ns:.3} object_access_ns={object_access_ns:.3} allocation_ns={allocation_ns:.3}"
        );
    }
}
