//! Deterministic executable oracle for the P2/P3 state contract.
//!
//! This is a test-only model. Passing these tests is model evidence only; it
//! does not satisfy T-P01, T-P03-T-P07, T-P13 or T-P15 until the real runtime
//! scheduler is compared against the model at a pinned implementation commit.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

type TaskId = u64;
type TaskGeneration = u64;
type WorkerId = u64;

const TASK_GENERATION: TaskGeneration = 1;
const WORK_BUDGET_UNITS: u32 = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkerState {
    Starting,
    Managed,
    ParkedGc,
    NativeQuiescent,
    IdleQuiescent,
    Exiting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EpochPhase {
    Idle,
    Requested,
    Rendezvous,
    Frozen,
    MarkSweep,
    Complete,
    Abort,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct WorkerRecord {
    state: WorkerState,
    roots: usize,
}

#[derive(Debug)]
struct RegistryModel {
    workers: BTreeMap<WorkerId, WorkerRecord>,
    deferred_starts: BTreeSet<WorkerId>,
    epoch: u64,
    phase: EpochPhase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskState {
    New,
    Runnable,
    Running,
    Waiting,
    Complete,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum WakeSource {
    Child(TaskId),
    Timer(u64),
    Channel(u64),
    Admission,
    Native(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PollDisposition {
    Parked,
    RequeuedFromPendingWake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WakeOutcome {
    Requeued,
    NotificationRecorded,
    Coalesced,
    TerminalIgnored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CancelOutcome {
    Requested,
    AlreadyRequested,
    TerminalIgnored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChargeOutcome {
    Continue,
    Yield,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PollBudgetModel {
    remaining: u32,
}

impl PollBudgetModel {
    fn new_dispatch() -> Self {
        Self {
            remaining: WORK_BUDGET_UNITS,
        }
    }

    fn remaining_after_self_wake(self) -> u32 {
        self.remaining
    }

    fn remaining_after_ready_await(self) -> u32 {
        self.remaining
    }

    fn charge(&mut self, units: u32) -> ChargeOutcome {
        if units >= self.remaining {
            self.remaining = 0;
            ChargeOutcome::Yield
        } else {
            self.remaining -= units;
            ChargeOutcome::Continue
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ModelError {
    UnknownTask(TaskId),
    UnknownWorker(WorkerId),
    WorkerBusy(WorkerId),
    StaleGeneration {
        task: TaskId,
        expected: TaskGeneration,
        actual: TaskGeneration,
    },
    InvalidTaskTransition {
        from: TaskState,
        to: TaskState,
    },
    InvalidWorkerTransition {
        from: WorkerState,
        to: WorkerState,
    },
    InvalidEpochTransition {
        from: EpochPhase,
        to: EpochPhase,
    },
    AdmissionFull {
        limit: usize,
    },
    MissingWakeSource,
    DuplicateQueueEntry(TaskId),
    QueueCapacityExceeded {
        capacity: usize,
    },
    RendezvousIncomplete,
    DeferredStartAlreadyExists(WorkerId),
    RootLeak {
        worker: WorkerId,
        roots: usize,
    },
    RootPublishedAfterFreeze {
        root: ExternalRoot,
        epoch: u64,
    },
    CancelNotRequested(TaskId),
    CompletedResultWins(TaskId),
    ResultNotRetained(TaskId),
    NonTerminalTask(TaskId),
    TerminalTask(TaskId),
    InvalidLockOrder {
        previous: LockDomain,
        next: LockDomain,
    },
    Invariant(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum LockDomain {
    RegistryEpoch = 0,
    HeapAllocator = 1,
    TaskTableAndQueues = 2,
    AdapterLocal = 3,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum ExternalRoot {
    WorkerStack(WorkerId),
    TaskFrame(TaskId),
    RetainedResult(TaskId),
    Timer(TaskId),
    NativeHandle(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RootNode {
    published_in_epoch: u64,
    target: Option<usize>,
}

#[derive(Debug, Default)]
struct ExternalRootModel {
    nodes: BTreeMap<usize, RootNode>,
    roots: BTreeMap<ExternalRoot, usize>,
    next_node: usize,
    snapshots: BTreeMap<u64, BTreeSet<usize>>,
}

impl ExternalRootModel {
    fn allocate(&mut self) -> usize {
        let node = self.next_node;
        self.next_node += 1;
        self.nodes.insert(
            node,
            RootNode {
                published_in_epoch: 0,
                target: None,
            },
        );
        node
    }

    fn publish(
        &mut self,
        root: ExternalRoot,
        epoch: u64,
        target: Option<usize>,
    ) -> Result<usize, ModelError> {
        let node = self.next_node;
        self.next_node += 1;
        self.nodes.insert(
            node,
            RootNode {
                published_in_epoch: epoch,
                target,
            },
        );
        self.roots.insert(root, node);
        Ok(node)
    }

    fn validate_frozen_snapshot(&self, frozen_epoch: u64) -> Result<(), ModelError> {
        for (root, node) in &self.roots {
            let published = self
                .nodes
                .get(node)
                .expect("live root node")
                .published_in_epoch;
            if published > frozen_epoch {
                return Err(ModelError::RootPublishedAfterFreeze {
                    root: *root,
                    epoch: frozen_epoch,
                });
            }
        }
        Ok(())
    }

    fn snapshot(&self, frozen_epoch: u64) -> Result<BTreeSet<usize>, ModelError> {
        self.validate_frozen_snapshot(frozen_epoch)?;
        let mut visited = BTreeSet::new();
        let mut pending = self.roots.values().copied().collect::<Vec<_>>();
        while let Some(node) = pending.pop() {
            if !visited.insert(node) {
                continue;
            }
            if let Some(target) = self.nodes.get(&node).expect("live root node").target {
                pending.push(target);
            }
        }
        Ok(visited)
    }

    fn mark(&mut self, frozen_epoch: u64) -> Result<BTreeSet<usize>, ModelError> {
        let reachable = self.snapshot(frozen_epoch)?;
        self.snapshots.insert(frozen_epoch, reachable.clone());
        Ok(reachable)
    }

    fn sweep(&mut self, frozen_epoch: u64) -> Result<usize, ModelError> {
        let reachable = self
            .snapshots
            .get(&frozen_epoch)
            .cloned()
            .ok_or(ModelError::Invariant("sweep without a frozen snapshot"))?;
        self.validate_frozen_snapshot(frozen_epoch)?;
        let unreachable = self
            .nodes
            .keys()
            .copied()
            .filter(|node| !reachable.contains(node))
            .collect::<Vec<_>>();
        for node in &unreachable {
            self.nodes.remove(node);
        }
        self.roots.retain(|_, node| !unreachable.contains(node));
        Ok(unreachable.len())
    }
}

fn check_lock_order(domains: &[LockDomain]) -> Result<(), ModelError> {
    for pair in domains.windows(2) {
        if pair[0] >= pair[1] {
            return Err(ModelError::InvalidLockOrder {
                previous: pair[0],
                next: pair[1],
            });
        }
    }
    Ok(())
}

impl RegistryModel {
    fn new() -> Self {
        Self {
            workers: BTreeMap::new(),
            deferred_starts: BTreeSet::new(),
            epoch: 0,
            phase: EpochPhase::Idle,
        }
    }

    fn phase(&self) -> EpochPhase {
        self.phase
    }

    fn active_epoch(&self) -> bool {
        matches!(
            self.phase,
            EpochPhase::Requested
                | EpochPhase::Rendezvous
                | EpochPhase::Frozen
                | EpochPhase::MarkSweep
        )
    }

    fn begin_start(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        if self.workers.contains_key(&worker) {
            return Err(ModelError::InvalidWorkerTransition {
                from: self.workers[&worker].state,
                to: WorkerState::Starting,
            });
        }
        self.workers.insert(
            worker,
            WorkerRecord {
                state: WorkerState::Starting,
                roots: 0,
            },
        );
        Ok(())
    }

    fn publish_worker(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        let record = self
            .workers
            .get(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if record.state != WorkerState::Starting {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: WorkerState::Managed,
            });
        }
        if self.active_epoch() {
            if !self.deferred_starts.insert(worker) {
                return Err(ModelError::DeferredStartAlreadyExists(worker));
            }
            return Ok(());
        }
        self.workers.get_mut(&worker).expect("worker").state = WorkerState::Managed;
        Ok(())
    }

    fn fail_start(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        let record = self
            .workers
            .get(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if record.state != WorkerState::Starting {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: WorkerState::Exiting,
            });
        }
        if record.roots != 0 {
            return Err(ModelError::RootLeak {
                worker,
                roots: record.roots,
            });
        }
        self.workers.remove(&worker);
        self.deferred_starts.remove(&worker);
        Ok(())
    }

    fn set_roots(&mut self, worker: WorkerId, roots: usize) -> Result<(), ModelError> {
        let record = self
            .workers
            .get_mut(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if !matches!(record.state, WorkerState::Managed | WorkerState::ParkedGc) {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: record.state,
            });
        }
        record.roots = roots;
        Ok(())
    }

    fn enter_native(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        self.transition_worker(
            worker,
            &[WorkerState::Managed],
            WorkerState::NativeQuiescent,
        )
    }

    fn leave_native(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        if self.active_epoch() {
            return Err(ModelError::InvalidWorkerTransition {
                from: WorkerState::NativeQuiescent,
                to: WorkerState::Managed,
            });
        }
        self.transition_worker(
            worker,
            &[WorkerState::NativeQuiescent],
            WorkerState::Managed,
        )
    }

    fn enter_idle(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        self.transition_worker(worker, &[WorkerState::Managed], WorkerState::IdleQuiescent)
    }

    fn leave_idle(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        if self.active_epoch() {
            return Err(ModelError::InvalidWorkerTransition {
                from: WorkerState::IdleQuiescent,
                to: WorkerState::Managed,
            });
        }
        self.transition_worker(worker, &[WorkerState::IdleQuiescent], WorkerState::Managed)
    }

    fn park_for_gc(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        if self.phase != EpochPhase::Rendezvous {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Rendezvous,
            });
        }
        self.transition_worker(worker, &[WorkerState::Managed], WorkerState::ParkedGc)
    }

    fn begin_exit(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        let record = self
            .workers
            .get(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if record.roots != 0 {
            return Err(ModelError::RootLeak {
                worker,
                roots: record.roots,
            });
        }
        if self.active_epoch() && record.state != WorkerState::ParkedGc {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: WorkerState::Exiting,
            });
        }
        if record.state == WorkerState::Starting {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: WorkerState::Exiting,
            });
        }
        self.workers.get_mut(&worker).expect("worker").state = WorkerState::Exiting;
        Ok(())
    }

    fn reap_exiting(&mut self, worker: WorkerId) -> Result<(), ModelError> {
        let record = self
            .workers
            .get(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if record.state != WorkerState::Exiting || record.roots != 0 {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to: WorkerState::Exiting,
            });
        }
        self.workers.remove(&worker);
        Ok(())
    }

    fn transition_worker(
        &mut self,
        worker: WorkerId,
        from: &[WorkerState],
        to: WorkerState,
    ) -> Result<(), ModelError> {
        let record = self
            .workers
            .get_mut(&worker)
            .ok_or(ModelError::UnknownWorker(worker))?;
        if !from.contains(&record.state) {
            return Err(ModelError::InvalidWorkerTransition {
                from: record.state,
                to,
            });
        }
        record.state = to;
        Ok(())
    }

    fn request_collection(&mut self, proposed_epoch: u64) -> Result<u64, ModelError> {
        if !self.active_epoch() {
            self.epoch = proposed_epoch;
            self.phase = EpochPhase::Requested;
        }
        Ok(self.epoch)
    }

    fn begin_rendezvous(&mut self) -> Result<(), ModelError> {
        if self.phase != EpochPhase::Requested {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Rendezvous,
            });
        }
        self.phase = EpochPhase::Rendezvous;
        Ok(())
    }

    fn all_workers_accounted(&self) -> bool {
        self.workers.values().all(|record| {
            matches!(
                record.state,
                WorkerState::Starting
                    | WorkerState::ParkedGc
                    | WorkerState::NativeQuiescent
                    | WorkerState::IdleQuiescent
                    | WorkerState::Exiting
            )
        })
    }

    fn freeze(&mut self) -> Result<(), ModelError> {
        if self.phase != EpochPhase::Rendezvous {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Frozen,
            });
        }
        if !self.all_workers_accounted() {
            return Err(ModelError::RendezvousIncomplete);
        }
        self.phase = EpochPhase::Frozen;
        Ok(())
    }

    fn begin_mark_sweep(&mut self) -> Result<(), ModelError> {
        if self.phase != EpochPhase::Frozen {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::MarkSweep,
            });
        }
        self.phase = EpochPhase::MarkSweep;
        Ok(())
    }

    fn resume_parked_workers(&mut self) {
        let parked = self
            .workers
            .iter()
            .filter_map(|(worker, record)| {
                (record.state == WorkerState::ParkedGc).then_some(*worker)
            })
            .collect::<Vec<_>>();
        for worker in parked {
            self.workers.get_mut(&worker).expect("worker").state = WorkerState::Managed;
        }
    }

    fn finish_epoch(&mut self) -> Result<(), ModelError> {
        if self.phase != EpochPhase::MarkSweep {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Complete,
            });
        }
        self.resume_parked_workers();
        self.phase = EpochPhase::Complete;
        self.promote_deferred_starts();
        Ok(())
    }

    fn abort_epoch(&mut self) -> Result<(), ModelError> {
        if !matches!(
            self.phase,
            EpochPhase::Requested | EpochPhase::Rendezvous | EpochPhase::Frozen
        ) {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Abort,
            });
        }
        self.resume_parked_workers();
        self.phase = EpochPhase::Abort;
        self.promote_deferred_starts();
        Ok(())
    }

    fn watchdog_timeout(&mut self) -> Result<(), ModelError> {
        if self.phase == EpochPhase::MarkSweep {
            return Err(ModelError::InvalidEpochTransition {
                from: self.phase,
                to: EpochPhase::Abort,
            });
        }
        self.abort_epoch()
    }

    fn promote_deferred_starts(&mut self) {
        for worker in std::mem::take(&mut self.deferred_starts) {
            if let Some(record) = self.workers.get_mut(&worker)
                && record.state == WorkerState::Starting
            {
                record.state = WorkerState::Managed;
            }
        }
    }

    fn park_all_managed(&mut self) {
        let managed = self
            .workers
            .iter()
            .filter_map(|(worker, record)| {
                (record.state == WorkerState::Managed).then_some(*worker)
            })
            .collect::<Vec<_>>();
        for worker in managed {
            self.park_for_gc(worker).expect("managed worker parks");
        }
    }

    fn assert_invariants(&self) {
        for (worker, record) in &self.workers {
            if record.state == WorkerState::Starting {
                assert_eq!(record.roots, 0, "starting worker {worker} has roots");
            }
            if matches!(
                record.state,
                WorkerState::NativeQuiescent | WorkerState::IdleQuiescent | WorkerState::Exiting
            ) {
                assert_eq!(
                    record.roots, 0,
                    "quiescent/exiting worker {worker} has live roots"
                );
            }
        }
        for worker in &self.deferred_starts {
            assert_eq!(
                self.workers.get(worker).map(|record| record.state),
                Some(WorkerState::Starting)
            );
        }
        if matches!(self.phase, EpochPhase::Frozen | EpochPhase::MarkSweep) {
            assert!(
                self.all_workers_accounted(),
                "collection advanced with a managed mutator"
            );
        }
    }
}

#[derive(Clone, Debug)]
struct TaskRecord {
    generation: TaskGeneration,
    state: TaskState,
    parent: Option<TaskId>,
    children: BTreeSet<TaskId>,
    waiter: Option<TaskId>,
    waiting_on: Option<WakeSource>,
    wake_pending: bool,
    cancel_requested: bool,
    admission_ticket: bool,
    result_retained: bool,
    running_on: Option<WorkerId>,
    terminal_publications: u8,
    cleanup_count: u8,
}

#[derive(Debug)]
struct SchedulerModel {
    tasks: BTreeMap<TaskId, TaskRecord>,
    ready: VecDeque<TaskId>,
    queued: BTreeMap<TaskId, TaskGeneration>,
    timers: BTreeMap<TaskId, u64>,
    admission_limit: usize,
    next_task: TaskId,
}

impl SchedulerModel {
    fn new(admission_limit: usize) -> Self {
        assert!(admission_limit > 0);
        Self {
            tasks: BTreeMap::new(),
            ready: VecDeque::new(),
            queued: BTreeMap::new(),
            timers: BTreeMap::new(),
            admission_limit,
            next_task: 1,
        }
    }

    fn create_task(&mut self, parent: Option<TaskId>) -> Result<TaskId, ModelError> {
        if let Some(parent) = parent
            && !self.tasks.contains_key(&parent)
        {
            return Err(ModelError::UnknownTask(parent));
        }
        let task = self.next_task;
        self.next_task += 1;
        self.tasks.insert(
            task,
            TaskRecord {
                generation: TASK_GENERATION,
                state: TaskState::New,
                parent,
                children: BTreeSet::new(),
                waiter: None,
                waiting_on: None,
                wake_pending: false,
                cancel_requested: false,
                admission_ticket: false,
                result_retained: false,
                running_on: None,
                terminal_publications: 0,
                cleanup_count: 0,
            },
        );
        if let Some(parent) = parent {
            self.tasks
                .get_mut(&parent)
                .expect("checked parent")
                .children
                .insert(task);
        }
        Ok(task)
    }

    fn admit(&mut self, task: TaskId) -> Result<(), ModelError> {
        if self.admitted_count() >= self.admission_limit {
            return Err(ModelError::AdmissionFull {
                limit: self.admission_limit,
            });
        }
        let generation = {
            let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
            if record.state != TaskState::New || record.admission_ticket {
                return Err(ModelError::InvalidTaskTransition {
                    from: record.state,
                    to: TaskState::Runnable,
                });
            }
            record.generation
        };
        self.enqueue(task, generation)?;
        let record = self.tasks.get_mut(&task).expect("task");
        record.state = TaskState::Runnable;
        record.admission_ticket = true;
        Ok(())
    }

    fn create_admitted(&mut self, parent: Option<TaskId>) -> Result<TaskId, ModelError> {
        let task = self.create_task(parent)?;
        if let Err(error) = self.admit(task) {
            self.discard_subtree(task);
            return Err(error);
        }
        Ok(task)
    }

    fn set_waiter(&mut self, child: TaskId, waiter: TaskId) -> Result<(), ModelError> {
        if !self.tasks.contains_key(&child) {
            return Err(ModelError::UnknownTask(child));
        }
        if !self.tasks.contains_key(&waiter) {
            return Err(ModelError::UnknownTask(waiter));
        }
        self.tasks.get_mut(&child).expect("child").waiter = Some(waiter);
        Ok(())
    }

    fn enqueue(&mut self, task: TaskId, generation: TaskGeneration) -> Result<(), ModelError> {
        if self.queued.contains_key(&task) {
            return Err(ModelError::DuplicateQueueEntry(task));
        }
        if self.ready.len() >= self.admission_limit {
            return Err(ModelError::QueueCapacityExceeded {
                capacity: self.admission_limit,
            });
        }
        self.queued.insert(task, generation);
        self.ready.push_back(task);
        Ok(())
    }

    fn claim(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
        worker: WorkerId,
    ) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state != TaskState::Runnable {
            return Err(ModelError::InvalidTaskTransition {
                from: record.state,
                to: TaskState::Running,
            });
        }
        if self
            .tasks
            .values()
            .any(|record| record.running_on == Some(worker))
        {
            return Err(ModelError::WorkerBusy(worker));
        }
        if !self.queued.contains_key(&task) {
            return Err(ModelError::Invariant("runnable task has no queue entry"));
        }
        let index = self
            .ready
            .iter()
            .position(|candidate| *candidate == task)
            .ok_or(ModelError::Invariant("queue map and deque disagree"))?;
        self.ready.remove(index);
        self.queued.remove(&task);
        let record = self.tasks.get_mut(&task).expect("task");
        record.state = TaskState::Running;
        record.running_on = Some(worker);
        Ok(())
    }

    fn yield_running(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state != TaskState::Running {
            return Err(ModelError::InvalidTaskTransition {
                from: record.state,
                to: TaskState::Runnable,
            });
        }
        self.enqueue(task, generation)?;
        let record = self.tasks.get_mut(&task).expect("task");
        record.state = TaskState::Runnable;
        record.running_on = None;
        record.wake_pending = false;
        Ok(())
    }

    fn wake(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<WakeOutcome, ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        match record.state {
            TaskState::Waiting => {
                self.enqueue(task, generation)?;
                let record = self.tasks.get_mut(&task).expect("task");
                record.state = TaskState::Runnable;
                record.waiting_on = None;
                record.wake_pending = false;
                Ok(WakeOutcome::Requeued)
            }
            TaskState::Running => {
                let record = self.tasks.get_mut(&task).expect("task");
                if record.wake_pending {
                    Ok(WakeOutcome::Coalesced)
                } else {
                    record.wake_pending = true;
                    Ok(WakeOutcome::NotificationRecorded)
                }
            }
            TaskState::Runnable => Ok(WakeOutcome::Coalesced),
            TaskState::Complete | TaskState::Cancelled => Ok(WakeOutcome::TerminalIgnored),
            TaskState::New => Err(ModelError::InvalidTaskTransition {
                from: TaskState::New,
                to: TaskState::Runnable,
            }),
        }
    }

    fn poll_pending(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
        source: Option<WakeSource>,
    ) -> Result<PollDisposition, ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state != TaskState::Running {
            return Err(ModelError::InvalidTaskTransition {
                from: record.state,
                to: TaskState::Waiting,
            });
        }
        if record.wake_pending {
            self.enqueue(task, generation)?;
            let record = self.tasks.get_mut(&task).expect("task");
            record.state = TaskState::Runnable;
            record.running_on = None;
            record.wake_pending = false;
            return Ok(PollDisposition::RequeuedFromPendingWake);
        }
        let source = source.ok_or(ModelError::MissingWakeSource)?;
        let record = self.tasks.get_mut(&task).expect("task");
        record.state = TaskState::Waiting;
        record.running_on = None;
        record.waiting_on = Some(source);
        Ok(PollDisposition::Parked)
    }

    fn complete(&mut self, task: TaskId, generation: TaskGeneration) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state != TaskState::Running {
            return Err(ModelError::InvalidTaskTransition {
                from: record.state,
                to: TaskState::Complete,
            });
        }
        let (waiter, waiter_generation) = {
            let record = self.tasks.get_mut(&task).expect("task");
            record.state = TaskState::Complete;
            record.running_on = None;
            record.wake_pending = false;
            record.waiting_on = None;
            record.result_retained = true;
            record.terminal_publications += 1;
            let waiter = record.waiter;
            let waiter_generation = waiter
                .and_then(|id| self.tasks.get(&id))
                .map(|record| record.generation);
            (waiter, waiter_generation)
        };
        self.timers.remove(&task);
        if let (Some(waiter), Some(waiter_generation)) = (waiter, waiter_generation) {
            self.wake(waiter, waiter_generation)?;
        }
        Ok(())
    }

    fn request_cancel(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<CancelOutcome, ModelError> {
        let record = self
            .tasks
            .get_mut(&task)
            .ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if matches!(record.state, TaskState::Complete | TaskState::Cancelled) {
            return Ok(CancelOutcome::TerminalIgnored);
        }
        if record.cancel_requested {
            return Ok(CancelOutcome::AlreadyRequested);
        }
        record.cancel_requested = true;
        Ok(CancelOutcome::Requested)
    }

    fn finish_cancel(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state == TaskState::Complete {
            return Err(ModelError::CompletedResultWins(task));
        }
        if !record.cancel_requested {
            return Err(ModelError::CancelNotRequested(task));
        }
        if record.state == TaskState::Cancelled {
            return Err(ModelError::TerminalTask(task));
        }
        if record.state == TaskState::Runnable {
            self.remove_from_ready(task);
        }
        let (waiter, waiter_generation) = {
            let record = self.tasks.get_mut(&task).expect("task");
            record.state = TaskState::Cancelled;
            record.running_on = None;
            record.waiting_on = None;
            record.wake_pending = false;
            record.result_retained = false;
            record.cleanup_count += 1;
            let waiter = record.waiter;
            let waiter_generation = waiter
                .and_then(|id| self.tasks.get(&id))
                .map(|record| record.generation);
            (waiter, waiter_generation)
        };
        self.timers.remove(&task);
        if let (Some(waiter), Some(waiter_generation)) = (waiter, waiter_generation) {
            self.wake(waiter, waiter_generation)?;
        }
        Ok(())
    }

    fn consume_result(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<(), ModelError> {
        let record = self
            .tasks
            .get_mut(&task)
            .ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if record.state != TaskState::Complete || !record.result_retained {
            return Err(ModelError::ResultNotRetained(task));
        }
        record.result_retained = false;
        Ok(())
    }

    fn reap_terminal(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
    ) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if !matches!(record.state, TaskState::Complete | TaskState::Cancelled) {
            return Err(ModelError::NonTerminalTask(task));
        }
        if record.result_retained {
            return Err(ModelError::ResultNotRetained(task));
        }
        if let Some(parent) = record.parent
            && let Some(parent) = self.tasks.get_mut(&parent)
        {
            parent.children.remove(&task);
        }
        self.remove_from_ready(task);
        self.timers.remove(&task);
        self.tasks.remove(&task);
        Ok(())
    }

    fn set_timer(
        &mut self,
        task: TaskId,
        generation: TaskGeneration,
        deadline: u64,
    ) -> Result<(), ModelError> {
        let record = self.tasks.get(&task).ok_or(ModelError::UnknownTask(task))?;
        if record.generation != generation {
            return Err(ModelError::StaleGeneration {
                task,
                expected: record.generation,
                actual: generation,
            });
        }
        if !record.admission_ticket
            || matches!(record.state, TaskState::Complete | TaskState::Cancelled)
        {
            return Err(ModelError::InvalidTaskTransition {
                from: record.state,
                to: record.state,
            });
        }
        self.timers.insert(task, deadline);
        Ok(())
    }

    fn next_timer(&self) -> Option<(u64, TaskId)> {
        self.timers
            .iter()
            .map(|(task, deadline)| (*deadline, *task))
            .min()
    }

    fn remove_from_ready(&mut self, task: TaskId) {
        if let Some(index) = self.ready.iter().position(|candidate| *candidate == task) {
            self.ready.remove(index);
        }
        self.queued.remove(&task);
    }

    fn discard_subtree(&mut self, root: TaskId) -> usize {
        let mut removed = BTreeSet::new();
        let mut stack = vec![root];
        while let Some(task) = stack.pop() {
            let Some(record) = self.tasks.get(&task) else {
                continue;
            };
            if removed.insert(task) {
                stack.extend(record.children.iter().copied());
            }
        }
        for task in &removed {
            self.remove_from_ready(*task);
            self.timers.remove(task);
        }
        for task in &removed {
            if let Some(record) = self.tasks.get(task)
                && let Some(parent) = record.parent
                && !removed.contains(&parent)
                && let Some(parent) = self.tasks.get_mut(&parent)
            {
                parent.children.remove(task);
            }
        }
        for task in &removed {
            self.tasks.remove(task);
        }
        removed.len()
    }

    fn admitted_count(&self) -> usize {
        self.tasks
            .values()
            .filter(|record| record.admission_ticket)
            .count()
    }

    fn task_state(&self, task: TaskId) -> Option<TaskState> {
        self.tasks.get(&task).map(|record| record.state)
    }

    fn task_ids(&self) -> Vec<TaskId> {
        self.tasks.keys().copied().collect()
    }

    fn ids_in_state(&self, state: TaskState) -> Vec<TaskId> {
        self.tasks
            .iter()
            .filter_map(|(task, record)| (record.state == state).then_some(*task))
            .collect()
    }

    fn ids_with_cancel_request(&self) -> Vec<TaskId> {
        self.tasks
            .iter()
            .filter_map(|(task, record)| {
                (record.cancel_requested
                    && !matches!(record.state, TaskState::Complete | TaskState::Cancelled))
                .then_some(*task)
            })
            .collect()
    }

    fn ids_with_retained_result(&self) -> Vec<TaskId> {
        self.tasks
            .iter()
            .filter_map(|(task, record)| {
                (record.state == TaskState::Complete && record.result_retained).then_some(*task)
            })
            .collect()
    }

    fn assert_invariants(&self) {
        assert_eq!(
            self.ready.len(),
            self.queued.len(),
            "ready deque and queue map differ"
        );
        assert!(
            self.admitted_count() <= self.admission_limit,
            "admission limit exceeded"
        );
        let mut running_by_worker = BTreeMap::new();
        for (task, record) in &self.tasks {
            assert!(
                record.terminal_publications <= 1,
                "task {task} published terminal state more than once"
            );
            assert!(
                record.cleanup_count <= 1,
                "task {task} ran cleanup more than once"
            );
            if record.state == TaskState::Runnable {
                assert_eq!(
                    self.queued.get(task).copied(),
                    Some(record.generation),
                    "runnable task {task} is absent from queue"
                );
            } else {
                assert!(
                    !self.queued.contains_key(task),
                    "non-runnable task {task} remains queued"
                );
            }
            if record.state == TaskState::Running {
                let worker = record.running_on.expect("running task has no worker");
                assert!(
                    running_by_worker.insert(worker, *task).is_none(),
                    "worker {worker} owns two running tasks"
                );
            } else {
                assert!(
                    record.running_on.is_none(),
                    "non-running task {task} owns a worker"
                );
            }
            if record.state == TaskState::Waiting {
                assert!(
                    record.waiting_on.is_some(),
                    "waiting task {task} has no wake source"
                );
            } else {
                assert!(
                    record.waiting_on.is_none(),
                    "non-waiting task {task} retains a wake source"
                );
            }
            if record.wake_pending {
                assert_eq!(
                    record.state,
                    TaskState::Running,
                    "only a running task may hold a pending wake"
                );
            }
            assert_eq!(
                record.state == TaskState::Complete,
                record.terminal_publications == 1,
                "task {task} terminal publication disagrees with state"
            );
            if record.result_retained {
                assert_eq!(
                    record.state,
                    TaskState::Complete,
                    "only a complete task may retain a result"
                );
            }
            if record.state == TaskState::Cancelled {
                assert_eq!(
                    record.cleanup_count, 1,
                    "cancelled task {task} did not clean up exactly once"
                );
            } else {
                assert_eq!(
                    record.cleanup_count, 0,
                    "live task {task} already cleaned up"
                );
            }
            if record.state == TaskState::New {
                assert!(
                    !record.admission_ticket,
                    "new task {task} already consumed admission"
                );
            }
            if record.state != TaskState::New && record.state != TaskState::Cancelled {
                assert!(
                    record.admission_ticket,
                    "admitted state without an admission ticket for task {task}"
                );
            }
            if let Some(parent) = record.parent {
                let parent_record = self.tasks.get(&parent).expect("live parent");
                assert!(
                    parent_record.children.contains(task),
                    "task {task} is missing from parent {parent}"
                );
            }
            if let Some(waiter) = record.waiter {
                let waiter_record = self.tasks.get(&waiter).expect("live waiter");
                assert!(
                    waiter_record.children.contains(task),
                    "waiter {waiter} does not own child {task}"
                );
            }
        }
        for task in &self.ready {
            assert!(
                self.queued.contains_key(task),
                "queue entry {task} is absent from queue map"
            );
        }
        let unique_ready = self.ready.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(
            unique_ready.len(),
            self.ready.len(),
            "duplicate task in ready queue"
        );
        for task in self.timers.keys() {
            let record = self.tasks.get(task).expect("timer task exists");
            assert!(
                record.admission_ticket
                    && !matches!(record.state, TaskState::Complete | TaskState::Cancelled),
                "terminal or unadmitted task {task} retains a timer"
            );
        }
    }
}

fn state_index(model: &SchedulerModel, state: TaskState, chooser: usize) -> Option<TaskId> {
    let ids = model.ids_in_state(state);
    (!ids.is_empty()).then(|| ids[chooser % ids.len()])
}

fn all_nonterminal(model: &SchedulerModel) -> Vec<TaskId> {
    model
        .tasks
        .iter()
        .filter_map(|(task, record)| {
            (!matches!(record.state, TaskState::Complete | TaskState::Cancelled)).then_some(*task)
        })
        .collect()
}

fn cleanup_all(model: &mut SchedulerModel) {
    for task in model.ids_with_retained_result() {
        model
            .consume_result(task, TASK_GENERATION)
            .expect("complete result");
    }
    for task in all_nonterminal(model) {
        let _ = model.request_cancel(task, TASK_GENERATION);
        let _ = model.finish_cancel(task, TASK_GENERATION);
    }
    for task in model.task_ids() {
        if matches!(
            model.task_state(task),
            Some(TaskState::Complete | TaskState::Cancelled)
        ) {
            let _ = model.reap_terminal(task, TASK_GENERATION);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn index(&mut self, length: usize) -> usize {
        (self.next() as usize) % length
    }
}

#[test]
fn lock_order_rejects_a_reverse_acquisition() {
    assert!(
        check_lock_order(&[
            LockDomain::RegistryEpoch,
            LockDomain::HeapAllocator,
            LockDomain::TaskTableAndQueues,
            LockDomain::AdapterLocal,
        ])
        .is_ok()
    );
    assert_eq!(
        check_lock_order(&[LockDomain::TaskTableAndQueues, LockDomain::HeapAllocator]),
        Err(ModelError::InvalidLockOrder {
            previous: LockDomain::TaskTableAndQueues,
            next: LockDomain::HeapAllocator,
        })
    );
}

#[test]
fn failed_worker_start_is_not_published() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.fail_start(1).expect("failed start");
    assert!(registry.workers.is_empty());
    assert_eq!(registry.phase(), EpochPhase::Idle);
}

#[test]
fn worker_starting_during_epoch_joins_after_completion() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.publish_worker(1).expect("publish");
    assert_eq!(registry.request_collection(7), Ok(7));
    registry.begin_rendezvous().expect("rendezvous");
    registry.park_for_gc(1).expect("park");

    registry.begin_start(2).expect("start second");
    registry.publish_worker(2).expect("defer second");
    assert_eq!(registry.workers[&2].state, WorkerState::Starting);

    registry.freeze().expect("freeze");
    registry.begin_mark_sweep().expect("mark");
    registry.finish_epoch().expect("complete");
    assert_eq!(registry.workers[&1].state, WorkerState::Managed);
    assert_eq!(registry.workers[&2].state, WorkerState::Managed);
    registry.assert_invariants();
}

#[test]
fn concurrent_collection_requests_coalesce_to_one_epoch() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.publish_worker(1).expect("publish");
    assert_eq!(registry.request_collection(11), Ok(11));
    assert_eq!(registry.request_collection(12), Ok(11));
    registry.begin_rendezvous().expect("rendezvous");
    assert_eq!(registry.request_collection(13), Ok(11));
    registry.abort_epoch().expect("abort");
    assert_eq!(registry.request_collection(14), Ok(14));
}

#[test]
fn frozen_root_snapshot_follows_task_frame_to_retained_result() {
    let mut roots = ExternalRootModel::default();
    let value = roots
        .publish(ExternalRoot::RetainedResult(8), 4, None)
        .expect("retained value");
    let frame = roots
        .publish(ExternalRoot::TaskFrame(7), 4, Some(value))
        .expect("frame root");
    let garbage = roots.allocate();

    let reachable = roots.mark(4).expect("mark frozen roots");
    assert!(
        reachable.contains(&value),
        "task frame value was not marked"
    );
    assert!(
        reachable.contains(&frame),
        "retained result was not followed through its task frame"
    );
    assert!(!reachable.contains(&garbage), "unrooted garbage was marked");
}

#[test]
fn root_published_after_freeze_aborts_sweep() {
    let mut roots = ExternalRootModel::default();
    let frame = roots
        .publish(ExternalRoot::WorkerStack(1), 7, None)
        .expect("worker root");
    roots
        .publish(ExternalRoot::Timer(3), 7, Some(frame))
        .expect("timer root");
    roots.mark(7).expect("mark");
    roots
        .publish(ExternalRoot::NativeHandle(99), 8, None)
        .expect("late native root");

    assert_eq!(
        roots.sweep(7),
        Err(ModelError::RootPublishedAfterFreeze {
            root: ExternalRoot::NativeHandle(99),
            epoch: 7,
        })
    );
}

#[test]
fn native_quiescent_worker_accounts_for_rendezvous() {
    let mut registry = RegistryModel::new();
    for worker in [1, 2] {
        registry.begin_start(worker).expect("start");
        registry.publish_worker(worker).expect("publish");
    }
    registry.request_collection(8).expect("request");
    registry.begin_rendezvous().expect("rendezvous");
    registry.park_for_gc(1).expect("park worker");
    registry.enter_native(2).expect("native worker");
    registry.freeze().expect("freeze");
    registry.begin_mark_sweep().expect("mark");
    registry.finish_epoch().expect("complete");
    assert_eq!(registry.workers[&1].state, WorkerState::Managed);
    assert_eq!(registry.workers[&2].state, WorkerState::NativeQuiescent);
    registry.leave_native(2).expect("native return");
    registry.assert_invariants();
}

#[test]
fn watchdog_aborts_and_never_sweeps_an_incomplete_rendezvous() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.publish_worker(1).expect("publish");
    registry.request_collection(9).expect("request");
    registry.begin_rendezvous().expect("rendezvous");
    registry.watchdog_timeout().expect("abort");
    assert_eq!(registry.phase(), EpochPhase::Abort);
    assert_eq!(registry.workers[&1].state, WorkerState::Managed);
    assert_eq!(
        registry.begin_mark_sweep(),
        Err(ModelError::InvalidEpochTransition {
            from: EpochPhase::Abort,
            to: EpochPhase::MarkSweep,
        })
    );
}

#[test]
fn sweep_requires_frozen_roots_from_every_worker() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.publish_worker(1).expect("publish");
    registry.request_collection(10).expect("request");
    registry.begin_rendezvous().expect("rendezvous");
    assert_eq!(registry.freeze(), Err(ModelError::RendezvousIncomplete));
    registry.park_for_gc(1).expect("park");
    registry.freeze().expect("freeze");
    registry.begin_mark_sweep().expect("mark");
    registry.finish_epoch().expect("complete");
    assert_eq!(registry.phase(), EpochPhase::Complete);
}

#[test]
fn worker_exit_requires_root_discharge() {
    let mut registry = RegistryModel::new();
    registry.begin_start(1).expect("start");
    registry.publish_worker(1).expect("publish");
    registry.set_roots(1, 1).expect("roots");
    assert_eq!(
        registry.begin_exit(1),
        Err(ModelError::RootLeak {
            worker: 1,
            roots: 1
        })
    );
    registry.set_roots(1, 0).expect("discharge");
    registry.begin_exit(1).expect("exit");
    registry.reap_exiting(1).expect("reap");
    assert!(registry.workers.is_empty());
}

#[test]
fn budget_yields_at_the_limit_and_resets_only_on_new_dispatch() {
    let mut budget = PollBudgetModel::new_dispatch();
    assert_eq!(budget.remaining, WORK_BUDGET_UNITS);
    assert_eq!(budget.charge(127), ChargeOutcome::Continue);
    assert_eq!(budget.remaining, 1);
    assert_eq!(budget.charge(1), ChargeOutcome::Yield);
    assert_eq!(budget.remaining, 0);
    assert_eq!(budget.charge(1), ChargeOutcome::Yield);

    let fresh = PollBudgetModel::new_dispatch();
    assert_eq!(fresh.remaining_after_self_wake(), WORK_BUDGET_UNITS);
    assert_eq!(fresh.remaining_after_ready_await(), WORK_BUDGET_UNITS);
}

#[test]
fn self_wake_and_ready_await_do_not_reset_the_budget() {
    let mut budget = PollBudgetModel::new_dispatch();
    assert_eq!(budget.charge(10), ChargeOutcome::Continue);
    assert_eq!(budget.remaining_after_self_wake(), WORK_BUDGET_UNITS - 10);
    assert_eq!(budget.remaining_after_ready_await(), WORK_BUDGET_UNITS - 10);
    let redispatch = PollBudgetModel::new_dispatch();
    assert_eq!(redispatch.remaining, WORK_BUDGET_UNITS);
}

#[test]
fn two_workers_can_own_distinct_running_tasks_but_only_one_claim_wins() {
    let mut scheduler = SchedulerModel::new(8);
    let first = scheduler.create_admitted(None).expect("first");
    let second = scheduler.create_admitted(None).expect("second");
    scheduler
        .claim(first, TASK_GENERATION, 1)
        .expect("claim first");
    scheduler
        .claim(second, TASK_GENERATION, 2)
        .expect("claim second");
    assert_eq!(scheduler.tasks[&first].running_on, Some(1));
    assert_eq!(scheduler.tasks[&second].running_on, Some(2));
    assert_eq!(
        scheduler.claim(first, TASK_GENERATION, 2),
        Err(ModelError::InvalidTaskTransition {
            from: TaskState::Running,
            to: TaskState::Running,
        })
    );
    assert_eq!(
        scheduler.claim(second, TASK_GENERATION + 1, 1),
        Err(ModelError::StaleGeneration {
            task: second,
            expected: TASK_GENERATION,
            actual: TASK_GENERATION + 1,
        })
    );
    scheduler.assert_invariants();
}

#[test]
fn wake_during_running_is_consumed_once_when_poll_returns_pending() {
    let mut scheduler = SchedulerModel::new(4);
    let task = scheduler.create_admitted(None).expect("task");
    scheduler.claim(task, TASK_GENERATION, 1).expect("claim");
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::NotificationRecorded)
    );
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::Coalesced)
    );
    assert_eq!(
        scheduler.poll_pending(task, TASK_GENERATION, Some(WakeSource::Channel(17))),
        Ok(PollDisposition::RequeuedFromPendingWake)
    );
    assert_eq!(scheduler.ready.len(), 1);
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::Coalesced)
    );
    scheduler.assert_invariants();
}

#[test]
fn pending_requires_a_registered_wake_source() {
    let mut scheduler = SchedulerModel::new(4);
    let task = scheduler.create_admitted(None).expect("task");
    scheduler.claim(task, TASK_GENERATION, 1).expect("claim");
    assert_eq!(
        scheduler.poll_pending(task, TASK_GENERATION, None),
        Err(ModelError::MissingWakeSource)
    );
    assert_eq!(
        scheduler.poll_pending(task, TASK_GENERATION, Some(WakeSource::Timer(42))),
        Ok(PollDisposition::Parked)
    );
    assert_eq!(scheduler.task_state(task), Some(TaskState::Waiting));
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::Requeued)
    );
    assert_eq!(scheduler.task_state(task), Some(TaskState::Runnable));
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::Coalesced)
    );
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION + 1),
        Err(ModelError::StaleGeneration {
            task,
            expected: TASK_GENERATION,
            actual: TASK_GENERATION + 1,
        })
    );
    scheduler.assert_invariants();
}

#[test]
fn yield_requeues_once_and_preserves_admission() {
    let mut scheduler = SchedulerModel::new(2);
    let task = scheduler.create_admitted(None).expect("task");
    let admitted = scheduler.admitted_count();
    scheduler.claim(task, TASK_GENERATION, 1).expect("claim");
    scheduler
        .yield_running(task, TASK_GENERATION)
        .expect("yield");
    assert_eq!(scheduler.ready.len(), 1);
    assert_eq!(scheduler.task_state(task), Some(TaskState::Runnable));
    assert_eq!(scheduler.admitted_count(), admitted);
    scheduler.claim(task, TASK_GENERATION, 2).expect("reclaim");
    scheduler.assert_invariants();
}

#[test]
fn completed_result_is_retained_until_the_single_consumer() {
    let mut scheduler = SchedulerModel::new(4);
    let task = scheduler.create_admitted(None).expect("task");
    scheduler.claim(task, TASK_GENERATION, 1).expect("claim");
    scheduler.complete(task, TASK_GENERATION).expect("complete");
    assert!(scheduler.tasks[&task].result_retained);
    assert_eq!(
        scheduler.wake(task, TASK_GENERATION),
        Ok(WakeOutcome::TerminalIgnored)
    );
    scheduler
        .consume_result(task, TASK_GENERATION)
        .expect("consume");
    assert!(!scheduler.tasks[&task].result_retained);
    assert_eq!(
        scheduler.consume_result(task, TASK_GENERATION),
        Err(ModelError::ResultNotRetained(task))
    );
    scheduler
        .reap_terminal(task, TASK_GENERATION)
        .expect("reap");
    assert_eq!(scheduler.admitted_count(), 0);
    scheduler.assert_invariants();
}

#[test]
fn newly_created_task_can_be_cancelled_before_admission() {
    let mut scheduler = SchedulerModel::new(2);
    let task = scheduler.create_task(None).expect("new task");
    assert_eq!(
        scheduler.request_cancel(task, TASK_GENERATION),
        Ok(CancelOutcome::Requested)
    );
    scheduler
        .finish_cancel(task, TASK_GENERATION)
        .expect("cancel new task");
    assert_eq!(scheduler.task_state(task), Some(TaskState::Cancelled));
    assert_eq!(scheduler.admitted_count(), 0);
    scheduler
        .reap_terminal(task, TASK_GENERATION)
        .expect("reap");
    scheduler.assert_invariants();
}

#[test]
fn terminal_completion_wins_over_late_cancellation() {
    let mut scheduler = SchedulerModel::new(4);
    let task = scheduler.create_admitted(None).expect("task");
    scheduler.claim(task, TASK_GENERATION, 1).expect("claim");
    assert_eq!(
        scheduler.request_cancel(task, TASK_GENERATION),
        Ok(CancelOutcome::Requested)
    );
    scheduler.complete(task, TASK_GENERATION).expect("complete");
    assert_eq!(
        scheduler.finish_cancel(task, TASK_GENERATION),
        Err(ModelError::CompletedResultWins(task))
    );
    assert_eq!(scheduler.task_state(task), Some(TaskState::Complete));
    assert_eq!(scheduler.tasks[&task].terminal_publications, 1);
    scheduler.assert_invariants();
}

#[test]
fn queue_saturation_preserves_existing_wake_reservations() {
    let mut scheduler = SchedulerModel::new(4);
    let tasks = (0..4)
        .map(|_| scheduler.create_admitted(None).expect("task"))
        .collect::<Vec<_>>();
    for (worker, task) in tasks.iter().copied().enumerate() {
        scheduler
            .claim(task, TASK_GENERATION, worker as u64)
            .expect("claim");
        scheduler.wake(task, TASK_GENERATION).expect("wake");
        assert_eq!(
            scheduler.poll_pending(
                task,
                TASK_GENERATION,
                Some(WakeSource::Channel(worker as u64))
            ),
            Ok(PollDisposition::RequeuedFromPendingWake)
        );
    }
    assert_eq!(scheduler.ready.len(), 4);
    assert_eq!(
        scheduler.create_admitted(None),
        Err(ModelError::AdmissionFull { limit: 4 })
    );
    for task in tasks {
        scheduler.claim(task, TASK_GENERATION, 10).expect("drain");
        scheduler.complete(task, TASK_GENERATION).expect("complete");
        scheduler
            .consume_result(task, TASK_GENERATION)
            .expect("consume");
        scheduler
            .reap_terminal(task, TASK_GENERATION)
            .expect("reap");
    }
    assert_eq!(scheduler.admitted_count(), 0);
    scheduler
        .create_admitted(None)
        .expect("new admission after drain");
    scheduler.assert_invariants();
}

#[test]
fn nested_child_timer_survives_parent_waiting_on_child() {
    let mut scheduler = SchedulerModel::new(8);
    let parent = scheduler.create_admitted(None).expect("parent");
    let child = scheduler.create_admitted(Some(parent)).expect("child");
    scheduler.set_waiter(child, parent).expect("waiter edge");
    scheduler
        .claim(child, TASK_GENERATION, 1)
        .expect("claim child");
    assert_eq!(
        scheduler.poll_pending(child, TASK_GENERATION, Some(WakeSource::Timer(99))),
        Ok(PollDisposition::Parked)
    );
    scheduler
        .set_timer(child, TASK_GENERATION, 99)
        .expect("timer");
    scheduler
        .claim(parent, TASK_GENERATION, 2)
        .expect("claim parent");
    assert_eq!(
        scheduler.poll_pending(parent, TASK_GENERATION, Some(WakeSource::Child(child))),
        Ok(PollDisposition::Parked)
    );
    assert_eq!(scheduler.next_timer(), Some((99, child)));
    scheduler.assert_invariants();
}

#[test]
fn removing_parent_discards_every_child_state_and_queue_reference() {
    let mut scheduler = SchedulerModel::new(16);
    let parent = scheduler.create_admitted(None).expect("parent");
    scheduler
        .claim(parent, TASK_GENERATION, 1)
        .expect("claim parent");

    let new_child = scheduler.create_task(Some(parent)).expect("new child");

    let runnable = scheduler
        .create_admitted(Some(parent))
        .expect("runnable child");
    let waiting = scheduler
        .create_admitted(Some(parent))
        .expect("waiting child");
    scheduler
        .claim(waiting, TASK_GENERATION, 2)
        .expect("claim waiting");
    scheduler
        .poll_pending(waiting, TASK_GENERATION, Some(WakeSource::Timer(500)))
        .expect("park waiting");
    scheduler
        .set_timer(waiting, TASK_GENERATION, 500)
        .expect("timer");

    let complete = scheduler
        .create_admitted(Some(parent))
        .expect("complete child");
    scheduler
        .claim(complete, TASK_GENERATION, 3)
        .expect("claim complete");
    scheduler
        .complete(complete, TASK_GENERATION)
        .expect("complete child");

    assert_eq!(scheduler.task_state(new_child), Some(TaskState::New));
    assert_eq!(scheduler.task_state(runnable), Some(TaskState::Runnable));
    assert_eq!(scheduler.task_state(waiting), Some(TaskState::Waiting));
    assert_eq!(scheduler.task_state(complete), Some(TaskState::Complete));

    assert_eq!(scheduler.discard_subtree(parent), 5);
    assert!(scheduler.tasks.is_empty());
    assert!(scheduler.ready.is_empty());
    assert!(scheduler.queued.is_empty());
    assert!(scheduler.timers.is_empty());
    assert_eq!(scheduler.admitted_count(), 0);
    scheduler.assert_invariants();
}

#[test]
fn seeded_task_transitions_keep_all_invariants() {
    for seed in 0..256_u64 {
        let mut scheduler = SchedulerModel::new(32);
        let mut random = SplitMix64::new(seed ^ 0xa5a5_5a5a_0123_4567);
        for _ in 0..8 {
            scheduler.create_admitted(None).expect("initial task");
        }
        for step in 0..512_u64 {
            match random.index(10) {
                0 => {
                    if let Some(task) =
                        state_index(&scheduler, TaskState::Runnable, random.index(64))
                    {
                        let busy = scheduler
                            .tasks
                            .values()
                            .filter_map(|record| record.running_on)
                            .collect::<BTreeSet<_>>();
                        let free = (0..4_u64)
                            .filter(|worker| !busy.contains(worker))
                            .collect::<Vec<_>>();
                        if !free.is_empty() {
                            let worker = free[random.index(free.len())];
                            scheduler
                                .claim(task, TASK_GENERATION, worker)
                                .expect("claim runnable");
                        }
                    }
                }
                1 => {
                    let ids = scheduler.task_ids();
                    if !ids.is_empty() {
                        let task = ids[random.index(ids.len())];
                        let _ = scheduler.wake(task, TASK_GENERATION);
                    }
                }
                2 => {
                    if let Some(task) =
                        state_index(&scheduler, TaskState::Running, random.index(64))
                    {
                        let source = match random.index(5) {
                            0 => WakeSource::Child(1),
                            1 => WakeSource::Timer(step),
                            2 => WakeSource::Channel(step),
                            3 => WakeSource::Native(step),
                            _ => WakeSource::Admission,
                        };
                        let _ = scheduler.poll_pending(task, TASK_GENERATION, Some(source));
                    }
                }
                3 => {
                    if let Some(task) =
                        state_index(&scheduler, TaskState::Running, random.index(64))
                    {
                        let _ = scheduler.yield_running(task, TASK_GENERATION);
                    }
                }
                4 => {
                    if random.index(3) == 0
                        && let Some(task) =
                            state_index(&scheduler, TaskState::Running, random.index(64))
                    {
                        let _ = scheduler.complete(task, TASK_GENERATION);
                    }
                }
                5 => {
                    let live = all_nonterminal(&scheduler);
                    if !live.is_empty() {
                        let task = live[random.index(live.len())];
                        let _ = scheduler.request_cancel(task, TASK_GENERATION);
                    }
                }
                6 => {
                    let requested = scheduler.ids_with_cancel_request();
                    if !requested.is_empty() {
                        let task = requested[random.index(requested.len())];
                        let _ = scheduler.finish_cancel(task, TASK_GENERATION);
                    }
                }
                7 => {
                    let waiting = scheduler.ids_in_state(TaskState::Waiting);
                    if !waiting.is_empty() {
                        let task = waiting[random.index(waiting.len())];
                        let _ = scheduler.set_timer(task, TASK_GENERATION, 1_000 + step);
                    }
                }
                8 => {
                    let _ = scheduler.create_admitted(None);
                }
                _ => {
                    let retained = scheduler.ids_with_retained_result();
                    if !retained.is_empty() {
                        let task = retained[random.index(retained.len())];
                        let _ = scheduler.consume_result(task, TASK_GENERATION);
                        let _ = scheduler.reap_terminal(task, TASK_GENERATION);
                    }
                }
            }
            scheduler.assert_invariants();
        }
        cleanup_all(&mut scheduler);
        scheduler.assert_invariants();
        assert!(scheduler.tasks.is_empty());
        assert!(scheduler.ready.is_empty());
        assert!(scheduler.queued.is_empty());
        assert!(scheduler.timers.is_empty());
        assert_eq!(scheduler.admitted_count(), 0);
    }
}

#[test]
fn seeded_worker_and_epoch_transitions_keep_all_invariants() {
    for seed in 0..256_u64 {
        let mut registry = RegistryModel::new();
        let mut random = SplitMix64::new(seed ^ 0x1234_5678_9abc_def0);
        for worker in 0..4 {
            registry.begin_start(worker).expect("start");
            registry.publish_worker(worker).expect("publish");
        }
        let mut next_worker = 4;
        let mut next_epoch = 1;
        for _ in 0..256 {
            match random.index(9) {
                0 if registry.phase() == EpochPhase::Idle => {
                    registry
                        .request_collection(next_epoch)
                        .expect("request collection");
                    next_epoch += 1;
                }
                1 if registry.phase() == EpochPhase::Requested => {
                    registry.begin_rendezvous().expect("rendezvous");
                }
                2 if registry.phase() == EpochPhase::Rendezvous => {
                    registry.park_all_managed();
                    registry.freeze().expect("freeze");
                }
                3 if registry.phase() == EpochPhase::Frozen => {
                    registry.begin_mark_sweep().expect("mark/sweep");
                }
                4 if registry.phase() == EpochPhase::MarkSweep => {
                    registry.finish_epoch().expect("complete");
                }
                5 if matches!(
                    registry.phase(),
                    EpochPhase::Requested | EpochPhase::Rendezvous | EpochPhase::Frozen
                ) =>
                {
                    registry.abort_epoch().expect("abort");
                }
                6 => {
                    registry.begin_start(next_worker).expect("start churn");
                    registry.publish_worker(next_worker).expect("publish churn");
                    next_worker += 1;
                }
                7 => {
                    let managed = registry
                        .workers
                        .iter()
                        .filter_map(|(worker, record)| {
                            (record.state == WorkerState::Managed).then_some(*worker)
                        })
                        .collect::<Vec<_>>();
                    if !managed.is_empty() {
                        let worker = managed[random.index(managed.len())];
                        if random.index(2) == 0 {
                            registry.set_roots(worker, random.index(3)).expect("roots");
                            registry.set_roots(worker, 0).expect("transfer roots");
                            registry.enter_native(worker).expect("native");
                        } else {
                            registry.enter_idle(worker).expect("idle");
                        }
                    }
                }
                _ if !registry.active_epoch() => {
                    let quiescent = registry
                        .workers
                        .iter()
                        .filter_map(|(worker, record)| {
                            matches!(
                                record.state,
                                WorkerState::NativeQuiescent | WorkerState::IdleQuiescent
                            )
                            .then_some((*worker, record.state))
                        })
                        .collect::<Vec<_>>();
                    if !quiescent.is_empty() {
                        let (worker, state) = quiescent[random.index(quiescent.len())];
                        match state {
                            WorkerState::NativeQuiescent => {
                                registry.leave_native(worker).expect("leave native");
                            }
                            WorkerState::IdleQuiescent => {
                                registry.leave_idle(worker).expect("leave idle");
                            }
                            _ => unreachable!(),
                        }
                    }
                }
                _ => {}
            }
            registry.assert_invariants();
        }

        match registry.phase() {
            EpochPhase::Requested => registry.begin_rendezvous().expect("finish requested"),
            EpochPhase::Rendezvous => registry.park_all_managed(),
            _ => {}
        }
        if registry.phase() == EpochPhase::Rendezvous {
            registry.freeze().expect("finish rendezvous");
        }
        if registry.phase() == EpochPhase::Frozen {
            registry.begin_mark_sweep().expect("finish frozen");
        }
        if registry.phase() == EpochPhase::MarkSweep {
            registry.finish_epoch().expect("finish mark/sweep");
        }
        if matches!(
            registry.phase(),
            EpochPhase::Requested | EpochPhase::Rendezvous | EpochPhase::Frozen
        ) {
            registry.abort_epoch().expect("final abort");
        }

        let quiescent = registry
            .workers
            .iter()
            .filter_map(|(worker, record)| {
                matches!(
                    record.state,
                    WorkerState::NativeQuiescent | WorkerState::IdleQuiescent
                )
                .then_some((*worker, record.state))
            })
            .collect::<Vec<_>>();
        for (worker, state) in quiescent {
            match state {
                WorkerState::NativeQuiescent => {
                    registry.leave_native(worker).expect("drain native");
                }
                WorkerState::IdleQuiescent => {
                    registry.leave_idle(worker).expect("drain idle");
                }
                _ => unreachable!(),
            }
        }
        for worker in registry.workers.keys().copied().collect::<Vec<_>>() {
            registry.set_roots(worker, 0).expect("clear roots");
            registry.begin_exit(worker).expect("exit");
            registry.reap_exiting(worker).expect("reap");
        }
        registry.assert_invariants();
        assert!(registry.workers.is_empty());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LocalAdmission {
    Local,
    Injector,
}

/// Reference queue policy for P3 model testing, not a public ordering guarantee.
///
/// Owners pop the newest local entry, thieves take the oldest peer entry, and a
/// steal examines at most the requested number of peer deques. These choices
/// keep local work-first progress and make stealing deterministic in the model.
#[derive(Debug)]
struct WorkStealingModel {
    locals: BTreeMap<WorkerId, VecDeque<TaskId>>,
    injector: VecDeque<TaskId>,
    local_capacity: usize,
    injector_capacity: usize,
}

impl WorkStealingModel {
    fn new(local_capacity: usize, injector_capacity: usize) -> Self {
        assert!(local_capacity > 0);
        assert!(injector_capacity > 0);
        Self {
            locals: BTreeMap::new(),
            injector: VecDeque::new(),
            local_capacity,
            injector_capacity,
        }
    }

    fn register_worker(&mut self, worker: WorkerId) {
        assert!(
            self.locals.insert(worker, VecDeque::new()).is_none(),
            "worker registered twice"
        );
    }

    fn contains(&self, task: TaskId) -> bool {
        self.injector.contains(&task) || self.locals.values().any(|queue| queue.contains(&task))
    }

    fn admit_for(&mut self, worker: WorkerId, task: TaskId) -> Result<LocalAdmission, ModelError> {
        if !self.locals.contains_key(&worker) {
            return Err(ModelError::UnknownWorker(worker));
        }
        if self.contains(task) {
            return Err(ModelError::DuplicateQueueEntry(task));
        }
        let local = self.locals.get_mut(&worker).expect("checked worker");
        if local.len() < self.local_capacity {
            local.push_back(task);
            return Ok(LocalAdmission::Local);
        }
        if self.injector.len() == self.injector_capacity {
            return Err(ModelError::QueueCapacityExceeded {
                capacity: self.injector_capacity,
            });
        }
        self.injector.push_back(task);
        Ok(LocalAdmission::Injector)
    }

    fn owner_take(&mut self, worker: WorkerId) -> Option<TaskId> {
        self.locals.get_mut(&worker)?.pop_back()
    }

    fn injector_take(&mut self) -> Option<TaskId> {
        self.injector.pop_front()
    }

    fn steal(
        &mut self,
        thief: WorkerId,
        victims: &[WorkerId],
        probes: usize,
    ) -> Result<Option<TaskId>, ModelError> {
        if probes == 0 {
            return Ok(None);
        }
        if !self.locals.contains_key(&thief) {
            return Err(ModelError::UnknownWorker(thief));
        }
        let mut examined = 0;
        for victim in victims {
            if examined == probes {
                break;
            }
            if !self.locals.contains_key(victim) {
                return Err(ModelError::UnknownWorker(*victim));
            }
            if *victim == thief {
                continue;
            }
            examined += 1;
            if let Some(task) = self
                .locals
                .get_mut(victim)
                .expect("checked victim")
                .pop_front()
            {
                self.assert_no_duplicates();
                return Ok(Some(task));
            }
        }
        self.assert_no_duplicates();
        Ok(None)
    }

    fn assert_no_duplicates(&self) {
        let mut seen = BTreeSet::new();
        for task in self.injector.iter().chain(self.locals.values().flatten()) {
            assert!(seen.insert(*task), "task {task} appears in two queues");
        }
    }
}

#[test]
fn work_stealing_prefers_local_and_falls_back_to_the_bounded_injector() {
    let mut queues = WorkStealingModel::new(2, 2);
    queues.register_worker(1);
    assert_eq!(queues.admit_for(1, 10), Ok(LocalAdmission::Local));
    assert_eq!(queues.admit_for(1, 11), Ok(LocalAdmission::Local));
    assert_eq!(queues.admit_for(1, 12), Ok(LocalAdmission::Injector));
    assert_eq!(queues.locals[&1], VecDeque::from([10, 11]));
    assert_eq!(queues.injector, VecDeque::from([12]));

    assert_eq!(queues.owner_take(1), Some(11));
    assert_eq!(queues.owner_take(1), Some(10));
    assert_eq!(queues.owner_take(1), None);
    assert_eq!(queues.injector_take(), Some(12));
    queues.assert_no_duplicates();
}

#[test]
fn a_steal_takes_one_oldest_entry_without_disturbing_the_rest() {
    let mut queues = WorkStealingModel::new(4, 2);
    queues.register_worker(1);
    queues.register_worker(2);
    for task in [20, 21, 22] {
        assert_eq!(queues.admit_for(2, task), Ok(LocalAdmission::Local));
    }

    assert_eq!(queues.steal(1, &[2], 2), Ok(Some(20)));
    assert_eq!(queues.locals[&2], VecDeque::from([21, 22]));
    assert_eq!(queues.owner_take(2), Some(22));
    assert_eq!(queues.owner_take(2), Some(21));
    assert_eq!(queues.owner_take(2), None);
    queues.assert_no_duplicates();
}

#[test]
fn finite_steal_probes_stop_before_later_victims_and_never_duplicate_work() {
    let mut queues = WorkStealingModel::new(2, 1);
    for worker in 1..=4 {
        queues.register_worker(worker);
    }
    assert_eq!(queues.admit_for(4, 30), Ok(LocalAdmission::Local));

    assert_eq!(queues.steal(1, &[2, 3, 4], 2), Ok(None));
    assert_eq!(queues.locals[&4], VecDeque::from([30]));
    assert_eq!(queues.steal(1, &[2, 3, 4], 3), Ok(Some(30)));
    assert_eq!(queues.owner_take(4), None);
    assert_eq!(queues.steal(2, &[1, 3, 4], 3), Ok(None));
    queues.assert_no_duplicates();
}
