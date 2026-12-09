use std::alloc::{Layout, alloc, dealloc};
use std::collections::{BTreeMap, VecDeque};
use std::ptr;
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::reactor::{Completion, GLOBAL_INBOX, MAX_COMPLETIONS, PostError};
use crate::scheduler::{ParkGate, ParkOutcome, WorkStealingQueues};
use crate::worker::WorkerId;
use crate::{RootEntry, runtime_failure};

pub(crate) type SqliteConnectionCleanup = fn(u64);

const MAX_TASKS: usize = 65_536;
const MAX_TASK_PAYLOAD: usize = 1_048_576;
const MAX_POLLS_PER_AWAIT: usize = 1_000_000;
const IDLE_PARK_FALLBACK: Duration = Duration::from_millis(100);
const MIN_IDLE_GC_DELAY: Duration = Duration::from_secs(1);
const STEAL_PROBES: usize = 2;
#[cfg_attr(not(test), allow(dead_code))]
const MAX_TIMERS: usize = MAX_TASKS;

const TASK_JOIN_SPEC_MAGIC: u64 = 0x5343_4154_544f_4a31;
const TASK_JOIN_SPEC_VERSION: u64 = 1;
const TASK_JOIN_MODE_JOIN2: u64 = 0;
const TASK_JOIN_MODE_TRY_JOIN2: u64 = 1;
const TASK_JOIN_MODE_TIMEOUT: u64 = 2;
const TASK_JOIN_READY: i32 = 0;
const TASK_JOIN_CANCELLED: i32 = 1;
const TASK_JOIN_TIMEOUT: i32 = 2;
const TASK_JOIN_LIMIT: i32 = 4;
const TASK_JOIN_FAILURE: i32 = 6;
const TASK_ERROR_CANCELLED: u32 = 0;
const TASK_ERROR_TIMEOUT: u32 = 1;
const TASK_ERROR_INVALID_TIMEOUT: u32 = 2;
const TASK_ERROR_LIMIT: u32 = 3;
const TASK_RESULT_ERR: u32 = 0;
const TASK_RESULT_OK: u32 = 1;

const TIME_SLEEP_UNFINISHED: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct TaskJoinSpec {
    magic: u64,
    version: u64,
    mode: u64,
    flags: u64,
    timeout_ms: i64,
    result_offset: u64,
    result_size: u64,
    outer_payload_offset: u64,
    inner_payload_offset: u64,
    first_field_offset: u64,
    first_field_size: u64,
    second_field_offset: u64,
    second_field_size: u64,
    first_ok_offset: u64,
    first_ok_size: u64,
    first_err_offset: u64,
    first_err_size: u64,
    second_ok_offset: u64,
    second_ok_size: u64,
    second_err_offset: u64,
    second_err_size: u64,
    first_output_offset: u64,
    first_output_size: u64,
    second_output_offset: u64,
    second_output_size: u64,
    error_output_offset: u64,
    error_output_size: u64,
}

pub const TASK_STATUS_READY: i32 = 0;
pub const TASK_STATUS_PENDING: i32 = 1;
/// The poll exhausted its per-poll work budget but the task stays runnable.
///
/// Declared here as well as in `scatto-abi` because the conformance and CLI
/// harnesses compile the runtime standalone with `rustc` and only
/// `--extern getrandom`. Both definitions must stay equal; see the ABI `0.15.0`
/// checklist in `MULTICORE-INTEGRATION-PLAN.md`.
pub const TASK_STATUS_YIELD: i32 = 2;
/// Internal failure status used by the resumable await handoff.
pub const TASK_STATUS_FAILURE: i32 = 3;
/// The running task observed a cooperative cancellation request at a safe
/// checkpoint and reached the terminal `Cancelled` state.
pub const TASK_STATUS_CANCELLED: i32 = 5;
pub const TASK_CHECKPOINT_CONTINUE: i32 = 0;
pub const TASK_CHECKPOINT_YIELD: i32 = 1;
pub const TASK_CHECKPOINT_CANCELLED: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    New,
    Runnable,
    Running,
    Waiting,
    Complete,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaiterError {
    InvalidParent,
    InvalidChild,
    InvalidState,
    SelfWait,
    Cycle,
    MultipleWaiters,
    QueueFull,
    ChildNotComplete,
}

struct AlignedPayload {
    pointer: usize,
    layout: Layout,
}

impl AlignedPayload {
    fn copy_from(source: *const u8, size: usize, align: usize) -> Option<Self> {
        if !align.is_power_of_two() || align > 64 || size > MAX_TASK_PAYLOAD {
            return None;
        }
        let layout = Layout::from_size_align(size.max(1), align).ok()?;
        let pointer = unsafe { alloc(layout) };
        if pointer.is_null() {
            return None;
        }
        if size != 0 {
            if source.is_null() {
                unsafe { dealloc(pointer, layout) };
                return None;
            }
            unsafe { ptr::copy_nonoverlapping(source, pointer, size) };
        }
        Some(Self {
            pointer: pointer as usize,
            layout,
        })
    }

    fn as_ptr(&self) -> *mut u8 {
        self.pointer as *mut u8
    }
}

impl Drop for AlignedPayload {
    fn drop(&mut self) {
        unsafe { dealloc(self.pointer as *mut u8, self.layout) };
    }
}

#[derive(Clone, Copy)]
pub(crate) enum NativeTaskContext {
    Http(u64),
    Process(u64),
}

struct TaskRecord {
    generation: u32,
    state: TaskState,
    dispatch_owner: Option<WorkerId>,
    poll: usize,
    payload: AlignedPayload,
    payload_size: usize,
    payload_align: usize,
    root_descriptor: usize,
    result_binding: Option<ResultBinding>,
    queued: bool,
    notified: bool,
    cancel_requested: bool,
    waiter: Option<i64>,
    waiting_on: Option<i64>,
    await_destination: Option<AwaitDestination>,
    // One monotonic wake timer and one cancellation deadline may be attached
    // to a task. Public sleep and timeout operations use this bounded table.
    timer: Option<(Instant, u64)>,
    deadline: Option<(Instant, u64)>,
    poll_count: u64,
    // Status posted by the reactor for a waiting task (M4.3a). The poll reads it
    // after the wake; generation checks keep stale completions out.
    reactor_status: Option<u32>,
    // Native adapter state released when the task record is removed, even if a
    // cancellation or timeout means the generated poll never runs again.
    native_context: Option<NativeTaskContext>,
    // Adapter-owned work may complete without a timer. The synchronous await
    // driver must wait on the reactor inbox instead of treating it as lost wake.
    awaiting_external: bool,
    http_server_context: Option<crate::http_server::TaskContext>,
    owned_http_sessions: Vec<i64>,
    owned_http_streams: Vec<i64>,
    owned_sqlite_connections: Vec<(u64, SqliteConnectionCleanup)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AwaitDestination {
    child: i64,
    offset: usize,
    size: usize,
}

impl TaskRecord {
    fn entry(&self) -> Option<RootEntry> {
        (self.root_descriptor != 0 && self.payload_size != 0).then_some(RootEntry {
            address: self.payload.pointer,
            descriptor: self.root_descriptor,
        })
    }
}

static NEXT_RESULT_BINDING: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResultBinding {
    token: u64,
    offset: usize,
    size: usize,
}

impl ResultBinding {
    fn new(offset: usize, size: usize) -> Option<Self> {
        offset.checked_add(size)?;
        let token = NEXT_RESULT_BINDING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let token = if token == 0 {
            NEXT_RESULT_BINDING.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        } else {
            token
        };
        Some(Self {
            token,
            offset,
            size,
        })
    }

    fn is_valid_for(self, payload_size: usize) -> bool {
        self.size == 0
            || self
                .offset
                .checked_add(self.size)
                .is_some_and(|end| end <= payload_size)
    }
}

struct PollRequest {
    output: *mut u8,
    binding: Option<ResultBinding>,
    copy_result: bool,
}

impl PollRequest {
    fn new(output: *mut u8, offset: usize, size: usize) -> Self {
        let binding = if size != 0 && output.is_null() {
            None
        } else {
            ResultBinding::new(offset, size)
        };
        Self {
            output,
            binding,
            copy_result: true,
        }
    }

    fn internal() -> Self {
        Self {
            output: ptr::null_mut(),
            binding: None,
            copy_result: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScheduleResult {
    Enqueued,
    Coalesced,
    AlreadyTerminal,
    InvalidHandle,
    InvalidState,
    QueueFull,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CancelResult {
    Cancelled,
    Invalid,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
enum TimerResult {
    Armed,
    Replaced,
    InvalidHandle,
    InvalidState,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimerKind {
    Wake,
    Deadline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TimerEntry {
    handle: i64,
    kind: TimerKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimerWakeError {
    QueueFull,
}

/// Outcome of applying one reactor completion to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletionOutcome {
    Applied,
    Deferred,
    Stale,
    AlreadyTerminal,
    InvalidHandle,
}

struct TaskTable {
    slots: Vec<Option<Box<TaskRecord>>>,
    generations: Vec<u32>,
    active: BTreeMap<WorkerId, Vec<i64>>,
    runnable: VecDeque<i64>,
    deferred_reactor_completions: VecDeque<Completion>,
    stealing: Option<WorkStealingQueues>,
    steal_cursor: usize,
    current_worker: WorkerId,
    activity_generation: u64,
    queue_capacity: usize,
    queue_high_water: usize,
    timers: BTreeMap<(Instant, u64), TimerEntry>,
    #[cfg_attr(not(test), allow(dead_code))]
    next_timer_sequence: u64,
    live: usize,
    pending_server_cleanups: Vec<crate::http_server::TaskContext>,
    pending_http_session_cleanups: Vec<i64>,
    pending_http_stream_cleanups: Vec<i64>,
    pending_sqlite_connection_cleanups: Vec<(u64, SqliteConnectionCleanup)>,
    pending_process_cleanups: Vec<u64>,
}

impl TaskTable {
    const fn new() -> Self {
        Self {
            slots: Vec::new(),
            generations: Vec::new(),
            active: BTreeMap::new(),
            runnable: VecDeque::new(),
            deferred_reactor_completions: VecDeque::new(),
            stealing: None,
            steal_cursor: 0,
            current_worker: 1,
            activity_generation: 0,
            queue_capacity: MAX_TASKS,
            queue_high_water: 0,
            timers: BTreeMap::new(),
            next_timer_sequence: 0,
            live: 0,
            pending_server_cleanups: Vec::new(),
            pending_http_session_cleanups: Vec::new(),
            pending_http_stream_cleanups: Vec::new(),
            pending_sqlite_connection_cleanups: Vec::new(),
            pending_process_cleanups: Vec::new(),
        }
    }

    #[cfg(test)]
    fn with_queue_capacity(capacity: usize) -> Self {
        let mut table = Self::new();
        table.queue_capacity = capacity;
        table
    }

    #[cfg(test)]
    fn with_work_stealing(local_capacity: usize) -> Self {
        let total_capacity = local_capacity * 2;
        let mut queues =
            WorkStealingQueues::with_total_capacity(local_capacity, local_capacity, total_capacity)
                .expect("non-zero scheduler capacities");
        queues.register_worker(1).expect("owner worker");
        let mut table = Self::new();
        table.stealing = Some(queues);
        table.queue_capacity = total_capacity;
        table
    }

    fn runnable_len(&self) -> usize {
        self.stealing
            .as_ref()
            .map_or_else(|| self.runnable.len(), WorkStealingQueues::total_len)
    }

    fn runnable_is_empty(&self) -> bool {
        self.runnable_len() == 0
    }

    fn mark_activity(&mut self) {
        self.activity_generation = self.activity_generation.wrapping_add(1);
    }

    fn ensure_worker_queue(&mut self, worker: WorkerId) {
        let Some(queues) = &mut self.stealing else {
            return;
        };
        if !queues.contains_worker(worker)
            && let Err(error) = queues.register_worker(worker)
        {
            runtime_failure(&format!(
                "scatto runtime: scheduler worker registration failed: {error:?}\n"
            ));
        }
    }

    fn push_runnable(&mut self, handle: i64) {
        let worker = self.current_worker;
        if let Some(queues) = &mut self.stealing {
            if queues.admit_for(worker, handle).is_err() {
                runtime_failure("scatto runtime: scheduler queue admission failed\n");
            }
        } else {
            self.runnable.push_back(handle);
        }
        let len = self.runnable_len();
        self.queue_high_water = self.queue_high_water.max(len);
        self.mark_activity();
    }

    fn pop_runnable(&mut self) -> Option<i64> {
        if let Some(queues) = &mut self.stealing {
            let worker = self.current_worker;
            if let Some(handle) = queues.owner_take(worker) {
                return Some(handle);
            }
            if let Some(handle) = queues.injector_take() {
                return Some(handle);
            }
            let probes = queues.steal_probe_limit(worker).min(STEAL_PROBES);
            match queues.steal_round_robin(worker, probes, &mut self.steal_cursor) {
                Ok(handle) => handle,
                Err(error) => runtime_failure(&format!(
                    "scatto runtime: scheduler steal failed: {error:?}\n"
                )),
            }
        } else {
            self.runnable.pop_front()
        }
    }

    fn remove_runnable(&mut self, handle: i64) {
        if let Some(queues) = &mut self.stealing {
            if queues.remove(handle).is_none() {
                runtime_failure("scatto runtime: missing scheduler queue entry\n");
            }
            self.mark_activity();
            return;
        }
        let Some(index) = self.runnable.iter().position(|queued| *queued == handle) else {
            runtime_failure("scatto runtime: missing runnable queue entry\n");
        };
        self.runnable.remove(index);
        self.mark_activity();
    }

    fn active_contains(&self, handle: i64) -> bool {
        self.active.values().any(|stack| stack.contains(&handle))
    }

    fn active_top(&self, worker: WorkerId) -> Option<i64> {
        self.active
            .get(&worker)
            .and_then(|stack| stack.last().copied())
    }

    fn push_active(&mut self, worker: WorkerId, handle: i64) -> bool {
        if self.active_contains(handle) {
            return false;
        }
        self.active.entry(worker).or_default().push(handle);
        true
    }

    fn pop_active(&mut self, worker: WorkerId, handle: i64) -> bool {
        let Some(stack) = self.active.get_mut(&worker) else {
            return false;
        };
        if stack.last().copied() != Some(handle) {
            return false;
        }
        stack.pop();
        if stack.is_empty() {
            self.active.remove(&worker);
        }
        true
    }

    fn insert(&mut self, mut record: TaskRecord) -> Option<i64> {
        if self.live >= MAX_TASKS {
            return None;
        }
        let (index, generation) = if let Some(index) = self.slots.iter().position(Option::is_none) {
            let generation = self.generations[index].wrapping_add(1).max(1);
            self.generations[index] = generation;
            (index, generation)
        } else {
            if self.slots.len() >= MAX_TASKS {
                return None;
            }
            self.slots.push(None);
            self.generations.push(1);
            (self.slots.len() - 1, 1)
        };
        record.generation = generation;
        self.slots[index] = Some(Box::new(record));
        self.live += 1;
        let slot = u32::try_from(index).ok()?.checked_add(1)?;
        Some((i64::from(generation) << 32) | i64::from(slot))
    }

    fn enqueue_first(&mut self, handle: i64) -> ScheduleResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return ScheduleResult::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return ScheduleResult::InvalidHandle;
        };
        if record.generation != generation {
            return ScheduleResult::InvalidHandle;
        }
        match record.state {
            TaskState::New if !record.queued => {}
            TaskState::Complete | TaskState::Cancelled => {
                return ScheduleResult::AlreadyTerminal;
            }
            _ => return ScheduleResult::InvalidState,
        }
        if self.runnable_len() >= self.queue_capacity {
            return ScheduleResult::QueueFull;
        }

        let Some(record) = self.slots[index].as_deref_mut() else {
            return ScheduleResult::InvalidState;
        };
        record.state = TaskState::Runnable;
        record.queued = true;
        record.notified = false;
        self.push_runnable(handle);
        ScheduleResult::Enqueued
    }

    fn publish_wake(&mut self, handle: i64) -> ScheduleResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return ScheduleResult::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return ScheduleResult::InvalidHandle;
        };
        if record.generation != generation {
            return ScheduleResult::InvalidHandle;
        }
        match record.state {
            TaskState::Complete | TaskState::Cancelled => ScheduleResult::AlreadyTerminal,
            TaskState::New => ScheduleResult::InvalidState,
            TaskState::Runnable => {
                if record.queued {
                    ScheduleResult::Coalesced
                } else {
                    ScheduleResult::InvalidState
                }
            }
            TaskState::Running => {
                let Some(record) = self.slots[index].as_deref_mut() else {
                    return ScheduleResult::InvalidState;
                };
                record.notified = true;
                self.clear_timer(handle);
                ScheduleResult::Coalesced
            }
            TaskState::Waiting => {
                if self.active_contains(handle) {
                    let Some(record) = self.slots[index].as_deref_mut() else {
                        return ScheduleResult::InvalidState;
                    };
                    record.state = TaskState::Running;
                    record.notified = false;
                    self.clear_timer(handle);
                    return ScheduleResult::Coalesced;
                }
                if self.runnable_len() >= self.queue_capacity {
                    return ScheduleResult::QueueFull;
                }
                let Some(record) = self.slots[index].as_deref_mut() else {
                    return ScheduleResult::InvalidState;
                };
                record.state = TaskState::Runnable;
                record.queued = true;
                record.notified = false;
                self.clear_timer(handle);
                self.push_runnable(handle);
                ScheduleResult::Enqueued
            }
        }
    }

    /// Applies one reactor completion with a generation check.
    ///
    /// A completion for a different generation, an unknown handle or a terminal
    /// task is discarded without touching managed state, so a stale completion
    /// can never write a freed frame.
    fn apply_reactor_completion(
        &mut self,
        handle: i64,
        generation: u32,
        status: u32,
    ) -> CompletionOutcome {
        let Some((index, slot_generation)) = Self::slot(handle) else {
            return CompletionOutcome::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return CompletionOutcome::InvalidHandle;
        };
        if record.generation != slot_generation {
            return CompletionOutcome::InvalidHandle;
        }
        if slot_generation != generation {
            return CompletionOutcome::Stale;
        }
        match record.state {
            TaskState::Complete | TaskState::Cancelled => CompletionOutcome::AlreadyTerminal,
            TaskState::New => CompletionOutcome::Stale,
            TaskState::Runnable | TaskState::Running | TaskState::Waiting => {
                match self.publish_wake(handle) {
                    ScheduleResult::QueueFull => return CompletionOutcome::Deferred,
                    ScheduleResult::Enqueued | ScheduleResult::Coalesced => {}
                    ScheduleResult::AlreadyTerminal => return CompletionOutcome::AlreadyTerminal,
                    ScheduleResult::InvalidHandle | ScheduleResult::InvalidState => {
                        return CompletionOutcome::Stale;
                    }
                }
                if let Some(record) = self.slots[index].as_deref_mut() {
                    record.reactor_status = Some(status);
                }
                CompletionOutcome::Applied
            }
        }
    }

    fn drain_deferred_reactor_completions(&mut self) -> i32 {
        let mut applied = 0;
        while let Some(completion) = self.deferred_reactor_completions.front().copied() {
            match self.apply_reactor_completion(
                completion.handle,
                completion.generation,
                completion.status,
            ) {
                CompletionOutcome::Deferred => break,
                CompletionOutcome::Applied => applied += 1,
                CompletionOutcome::Stale
                | CompletionOutcome::AlreadyTerminal
                | CompletionOutcome::InvalidHandle => {}
            }
            self.deferred_reactor_completions.pop_front();
        }
        applied
    }

    fn requeue_yield(&mut self, handle: i64) -> ScheduleResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return ScheduleResult::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return ScheduleResult::InvalidHandle;
        };
        if record.generation != generation {
            return ScheduleResult::InvalidHandle;
        }
        if record.state != TaskState::Running
            || record.queued
            || record.dispatch_owner != Some(self.current_worker)
        {
            return ScheduleResult::InvalidState;
        }
        if self.runnable_len() >= self.queue_capacity {
            return ScheduleResult::QueueFull;
        }

        let Some(record) = self.slots[index].as_deref_mut() else {
            return ScheduleResult::InvalidState;
        };
        // Yield is runnable, not Waiting: the waiter edge and any retained
        // terminal result stay exactly as they were.
        record.state = TaskState::Runnable;
        record.dispatch_owner = None;
        record.queued = true;
        record.notified = false;
        self.push_runnable(handle);
        ScheduleResult::Enqueued
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn arm_timer(&mut self, handle: i64, deadline: Instant) -> TimerResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return TimerResult::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return TimerResult::InvalidHandle;
        };
        if record.generation != generation {
            return TimerResult::InvalidHandle;
        }
        if !matches!(record.state, TaskState::Running | TaskState::Waiting) {
            return TimerResult::InvalidState;
        }
        let replaced = record.timer.is_some();
        if !replaced && self.timers.len() >= MAX_TIMERS {
            return TimerResult::Limit;
        }

        self.clear_timer(handle);
        let sequence = self.next_timer_sequence;
        self.next_timer_sequence = self.next_timer_sequence.wrapping_add(1);
        let key = (deadline, sequence);
        let Some(record) = self.slots[index].as_deref_mut() else {
            return TimerResult::InvalidHandle;
        };
        record.timer = Some(key);
        self.timers.insert(
            key,
            TimerEntry {
                handle,
                kind: TimerKind::Wake,
            },
        );
        self.mark_activity();
        if replaced {
            TimerResult::Replaced
        } else {
            TimerResult::Armed
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn arm_deadline(&mut self, handle: i64, deadline: Instant) -> TimerResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return TimerResult::InvalidHandle;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return TimerResult::InvalidHandle;
        };
        if record.generation != generation {
            return TimerResult::InvalidHandle;
        }
        if !matches!(
            record.state,
            TaskState::New | TaskState::Runnable | TaskState::Running | TaskState::Waiting
        ) {
            return TimerResult::InvalidState;
        }
        let replaced = record.deadline.is_some();
        if !replaced && self.timers.len() >= MAX_TIMERS {
            return TimerResult::Limit;
        }

        self.clear_deadline(handle);
        let sequence = self.next_timer_sequence;
        self.next_timer_sequence = self.next_timer_sequence.wrapping_add(1);
        let key = (deadline, sequence);
        let Some(record) = self.slots[index].as_deref_mut() else {
            return TimerResult::InvalidHandle;
        };
        record.deadline = Some(key);
        self.timers.insert(
            key,
            TimerEntry {
                handle,
                kind: TimerKind::Deadline,
            },
        );
        self.mark_activity();
        if replaced {
            TimerResult::Replaced
        } else {
            TimerResult::Armed
        }
    }

    fn clear_timer(&mut self, handle: i64) {
        let timer = self
            .record_mut(handle)
            .and_then(|record| record.timer.take());
        if let Some(timer) = timer {
            self.timers.remove(&timer);
            self.mark_activity();
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn clear_deadline(&mut self, handle: i64) {
        let deadline = self
            .record_mut(handle)
            .and_then(|record| record.deadline.take());
        if let Some(deadline) = deadline {
            self.timers.remove(&deadline);
            self.mark_activity();
        }
    }

    fn deliver_due_timers(&mut self, now: Instant) -> Result<usize, TimerWakeError> {
        let mut woken = 0usize;
        while let Some((&key, &entry)) = self.timers.iter().next() {
            if key.0 > now {
                break;
            }
            self.timers.remove(&key);
            self.mark_activity();
            let result = match entry.kind {
                TimerKind::Wake => self.publish_wake(entry.handle),
                TimerKind::Deadline => {
                    let state = self.record(entry.handle).map(|record| record.state);
                    if !matches!(
                        state,
                        Some(
                            TaskState::New
                                | TaskState::Running
                                | TaskState::Waiting
                                | TaskState::Runnable
                        )
                    ) {
                        if let Some(record) = self.record_mut(entry.handle)
                            && record.deadline == Some(key)
                        {
                            record.deadline = None;
                        }
                        continue;
                    }
                    if let Some(record) = self.record_mut(entry.handle)
                        && record.deadline == Some(key)
                    {
                        record.cancel_requested = true;
                    }
                    match state {
                        Some(TaskState::Waiting) => self.publish_wake(entry.handle),
                        Some(TaskState::New) => {
                            if let Some(record) = self.record_mut(entry.handle)
                                && record.deadline == Some(key)
                            {
                                record.deadline = None;
                            }
                            ScheduleResult::Coalesced
                        }
                        Some(TaskState::Running | TaskState::Runnable) => {
                            if let Some(record) = self.record_mut(entry.handle)
                                && record.deadline == Some(key)
                            {
                                record.deadline = None;
                            }
                            ScheduleResult::Coalesced
                        }
                        _ => ScheduleResult::InvalidState,
                    }
                }
            };
            match result {
                ScheduleResult::Enqueued => {
                    if let Some(record) = self.record_mut(entry.handle)
                        && entry.kind == TimerKind::Deadline
                        && record.deadline == Some(key)
                    {
                        record.deadline = None;
                    }
                    woken = woken.saturating_add(1);
                }
                ScheduleResult::Coalesced
                | ScheduleResult::AlreadyTerminal
                | ScheduleResult::InvalidHandle
                | ScheduleResult::InvalidState => {
                    if let Some(record) = self.record_mut(entry.handle)
                        && entry.kind == TimerKind::Deadline
                        && record.deadline == Some(key)
                    {
                        record.deadline = None;
                    }
                }
                ScheduleResult::QueueFull => {
                    // `publish_wake` is transactional on saturation. Restore
                    // the due entry so the next scheduler turn retries it
                    // instead of losing the only wake.
                    self.timers.insert(key, entry);
                    return Err(TimerWakeError::QueueFull);
                }
            }
        }
        Ok(woken)
    }

    fn attach_waiter(&mut self, parent: i64, child: i64) -> Result<(), WaiterError> {
        if parent == child {
            return Err(WaiterError::SelfWait);
        }
        // A task that is on the active poll stack is a caller of this one, so
        // waiting on it would deadlock rather than form a resumable edge. The
        // `waiting_on` walk below cannot see that relationship because the
        // nested poll sets `Waiting` without recording an edge.
        if self.active_contains(child) {
            return Err(WaiterError::Cycle);
        }
        let Some((parent_index, parent_generation)) = Self::slot(parent) else {
            return Err(WaiterError::InvalidParent);
        };
        let Some((child_index, child_generation)) = Self::slot(child) else {
            return Err(WaiterError::InvalidChild);
        };
        let Some(parent_record) = self.slots.get(parent_index).and_then(Option::as_deref) else {
            return Err(WaiterError::InvalidParent);
        };
        if parent_record.generation != parent_generation {
            return Err(WaiterError::InvalidParent);
        }
        let Some(child_record) = self.slots.get(child_index).and_then(Option::as_deref) else {
            return Err(WaiterError::InvalidChild);
        };
        if child_record.generation != child_generation {
            return Err(WaiterError::InvalidChild);
        }
        if parent_record.waiting_on == Some(child) && child_record.waiter == Some(parent) {
            return Ok(());
        }
        if parent_record.state != TaskState::Running || parent_record.waiting_on.is_some() {
            return Err(WaiterError::InvalidState);
        }
        match child_record.state {
            TaskState::New if !child_record.queued => {}
            TaskState::Runnable if child_record.queued => {}
            TaskState::Running | TaskState::Waiting => {}
            _ => return Err(WaiterError::InvalidState),
        }
        if child_record.waiter.is_some() {
            return Err(WaiterError::MultipleWaiters);
        }

        let mut cursor = child_record.waiting_on;
        let mut steps = 0usize;
        while let Some(current) = cursor {
            if current == parent {
                return Err(WaiterError::Cycle);
            }
            steps = steps.saturating_add(1);
            if steps > self.live {
                return Err(WaiterError::Cycle);
            }
            let Some(record) = self.record(current) else {
                return Err(WaiterError::InvalidChild);
            };
            cursor = record.waiting_on;
        }

        let enqueue = child_record.state == TaskState::New;
        if enqueue {
            if self.runnable_len() >= self.queue_capacity {
                return Err(WaiterError::QueueFull);
            }
            if self.enqueue_first(child) != ScheduleResult::Enqueued {
                return Err(WaiterError::InvalidState);
            }
        }
        let Some(parent_record) = self.slots[parent_index].as_deref_mut() else {
            return Err(WaiterError::InvalidParent);
        };
        parent_record.state = TaskState::Waiting;
        parent_record.waiting_on = Some(child);
        let Some(child_record) = self.slots[child_index].as_deref_mut() else {
            return Err(WaiterError::InvalidChild);
        };
        child_record.waiter = Some(parent);
        Ok(())
    }

    fn retain_completion(&mut self, handle: i64) -> Result<Option<i64>, WaiterError> {
        let Some((child_index, generation)) = Self::slot(handle) else {
            return Err(WaiterError::InvalidChild);
        };
        let Some(record) = self.slots.get(child_index).and_then(Option::as_deref) else {
            return Err(WaiterError::InvalidChild);
        };
        if record.generation != generation || record.state != TaskState::Running {
            return Err(WaiterError::InvalidState);
        }
        let Some(parent) = record.waiter else {
            let Some(record) = self.slots[child_index].as_deref_mut() else {
                return Err(WaiterError::InvalidChild);
            };
            record.state = TaskState::Complete;
            record.dispatch_owner = None;
            return Ok(None);
        };
        let Some((parent_index, parent_generation)) = Self::slot(parent) else {
            return Err(WaiterError::InvalidParent);
        };
        let Some(parent_record) = self.slots.get(parent_index).and_then(Option::as_deref) else {
            return Err(WaiterError::InvalidParent);
        };
        if parent_record.generation != parent_generation
            || parent_record.state != TaskState::Waiting
            || parent_record.waiting_on != Some(handle)
        {
            return Err(WaiterError::InvalidParent);
        }
        // Reserve the wake before any mutation. Without this check the child
        // would be marked `Complete` with both edges cleared, and a full
        // runnable queue would then leave the parent `Waiting` forever with no
        // edge to re-create the wake.
        if self.runnable_len() >= self.queue_capacity {
            return Err(WaiterError::QueueFull);
        }

        let Some(record) = self.slots[child_index].as_deref_mut() else {
            return Err(WaiterError::InvalidChild);
        };
        record.state = TaskState::Complete;
        record.dispatch_owner = None;
        record.result_binding = None;
        record.waiter = None;
        let Some(parent_record) = self.slots[parent_index].as_deref_mut() else {
            return Err(WaiterError::InvalidParent);
        };
        parent_record.waiting_on = None;
        match self.publish_wake(parent) {
            ScheduleResult::Enqueued | ScheduleResult::Coalesced => Ok(Some(parent)),
            ScheduleResult::QueueFull => Err(WaiterError::QueueFull),
            ScheduleResult::InvalidHandle | ScheduleResult::InvalidState => {
                Err(WaiterError::InvalidParent)
            }
            ScheduleResult::AlreadyTerminal => Err(WaiterError::InvalidParent),
        }
    }

    /// # Safety
    ///
    /// `output` must be null for zero bytes or point to a writable region of
    /// `size` bytes. The child must be a retained completion produced by
    /// `retain_completion`.
    unsafe fn consume_waiter_result(
        &mut self,
        parent: i64,
        child: i64,
        output: *mut u8,
        offset: usize,
        size: usize,
    ) -> Result<(), WaiterError> {
        let Some((child_index, generation)) = Self::slot(child) else {
            return Err(WaiterError::InvalidChild);
        };
        let Some(record) = self.slots.get(child_index).and_then(Option::as_deref) else {
            return Err(WaiterError::InvalidChild);
        };
        if record.generation != generation
            || record.state != TaskState::Complete
            || record.waiter.is_some()
        {
            return Err(WaiterError::ChildNotComplete);
        }
        let end = offset.checked_add(size).ok_or(WaiterError::InvalidChild)?;
        if end > record.payload_size || (size != 0 && output.is_null()) {
            return Err(WaiterError::InvalidChild);
        }
        let Some(parent_record) = self.record(parent) else {
            return Err(WaiterError::InvalidParent);
        };
        if parent_record.state != TaskState::Running || parent_record.waiting_on.is_some() {
            return Err(WaiterError::InvalidParent);
        }
        if size != 0 {
            // SAFETY: Both ranges are validated above and belong to live
            // allocations: output is caller-owned writable storage while the
            // task-table lock is held, and the child payload is retained.
            unsafe {
                ptr::copy_nonoverlapping(record.payload.as_ptr().add(offset), output, size);
            }
        }
        self.remove(child);
        Ok(())
    }

    fn clear_await_destination(&mut self, parent: i64) {
        if let Some(record) = self.record_mut(parent) {
            record.await_destination = None;
        }
    }

    fn consume_awaited_result(
        &mut self,
        parent: i64,
        child: i64,
        offset: usize,
        size: usize,
    ) -> Result<(), WaiterError> {
        let Some((child_index, child_generation)) = Self::slot(child) else {
            return Err(WaiterError::InvalidChild);
        };
        let Some((parent_index, parent_generation)) = Self::slot(parent) else {
            return Err(WaiterError::InvalidParent);
        };
        let (child_pointer, child_payload_size) = {
            let Some(child_record) = self.slots.get(child_index).and_then(Option::as_deref) else {
                return Err(WaiterError::InvalidChild);
            };
            if child_record.generation != child_generation {
                return Err(WaiterError::InvalidChild);
            }
            if child_record.state != TaskState::Complete || child_record.waiter.is_some() {
                return Err(WaiterError::ChildNotComplete);
            }
            (child_record.payload.as_ptr(), child_record.payload_size)
        };
        if size > child_payload_size {
            return Err(WaiterError::InvalidChild);
        }
        let parent_pointer = {
            let Some(parent_record) = self.slots.get(parent_index).and_then(Option::as_deref)
            else {
                return Err(WaiterError::InvalidParent);
            };
            if parent_record.generation != parent_generation
                || parent_record.state != TaskState::Running
                || parent_record.waiting_on.is_some()
            {
                return Err(WaiterError::InvalidParent);
            }
            let Some(destination) = parent_record.await_destination else {
                return Err(WaiterError::InvalidParent);
            };
            if destination.child != child
                || destination.offset != offset
                || destination.size != size
            {
                return Err(WaiterError::InvalidParent);
            }
            let end = offset.checked_add(size).ok_or(WaiterError::InvalidParent)?;
            if end > parent_record.payload_size {
                return Err(WaiterError::InvalidParent);
            }
            parent_record.payload.as_ptr()
        };
        if size == 0 || child_pointer.is_null() || parent_pointer.is_null() {
            if size != 0 {
                return Err(WaiterError::InvalidChild);
            }
        } else {
            // SAFETY: The child result starts at payload offset zero and both
            // ranges were validated while the task-table lock is held. Both
            // payloads stay allocated until the child is removed below.
            unsafe {
                ptr::copy_nonoverlapping(child_pointer, parent_pointer.add(offset), size);
            }
        }
        let Some(parent_record) = self.slots[parent_index].as_deref_mut() else {
            return Err(WaiterError::InvalidParent);
        };
        parent_record.await_destination = None;
        self.remove(child);
        Ok(())
    }

    fn cancel_task(&mut self, handle: i64) -> CancelResult {
        let Some((index, generation)) = Self::slot(handle) else {
            return CancelResult::Invalid;
        };
        let Some(record) = self.slots.get(index).and_then(Option::as_deref) else {
            return CancelResult::Invalid;
        };
        if record.generation != generation {
            return CancelResult::Invalid;
        }
        if record.state == TaskState::Running || self.active_contains(handle) {
            if let Some(record) = self.record_mut(handle) {
                record.cancel_requested = true;
            }
            return CancelResult::Running;
        }
        if matches!(record.state, TaskState::Complete | TaskState::Cancelled) {
            return CancelResult::Invalid;
        }
        if record.waiter.is_some() {
            return CancelResult::Invalid;
        }

        let mut chain = Vec::new();
        let mut current = Some(handle);
        while let Some(candidate) = current {
            if chain.contains(&candidate) {
                return CancelResult::Invalid;
            }
            let Some(record) = self.record(candidate) else {
                return CancelResult::Invalid;
            };
            if record.state == TaskState::Running || self.active_contains(candidate) {
                return CancelResult::Running;
            }
            if matches!(record.state, TaskState::Complete | TaskState::Cancelled) {
                return CancelResult::Invalid;
            }
            chain.push(candidate);
            current = record.waiting_on;
        }
        for pair in chain.windows(2) {
            let Some(child) = self.record(pair[1]) else {
                return CancelResult::Invalid;
            };
            if child.waiter != Some(pair[0]) {
                return CancelResult::Invalid;
            }
        }
        for candidate in chain {
            if let Some(record) = self.record_mut(candidate) {
                record.state = TaskState::Cancelled;
                record.dispatch_owner = None;
            }
            self.remove(candidate);
        }
        self.mark_activity();
        CancelResult::Cancelled
    }

    fn dequeue_next(&mut self) -> Option<i64> {
        let worker = self.current_worker;
        let handle = self.pop_runnable()?;
        let Some(record) = self.record_mut(handle) else {
            runtime_failure("scatto runtime: missing queued task\n");
        };
        if !record.queued || record.state != TaskState::Runnable || record.dispatch_owner.is_some()
        {
            runtime_failure("scatto runtime: invalid queued task state\n");
        }
        record.queued = false;
        record.state = TaskState::Running;
        record.dispatch_owner = Some(worker);
        record.poll_count = record.poll_count.saturating_add(1);
        Some(handle)
    }

    fn claim_dispatch(&self, worker: WorkerId, handle: i64) -> bool {
        self.record(handle).is_some_and(|record| {
            record.state == TaskState::Running
                && record.dispatch_owner == Some(worker)
                && !record.queued
        })
    }

    #[cfg(test)]
    fn active_stack(&self, worker: WorkerId) -> Option<&[i64]> {
        self.active.get(&worker).map(Vec::as_slice)
    }

    #[cfg(test)]
    fn unregister_worker(&mut self, worker: WorkerId) -> bool {
        if self
            .active
            .get(&worker)
            .is_some_and(|stack| !stack.is_empty())
        {
            return false;
        }
        let Some(queues) = &self.stealing else {
            return true;
        };
        let Some(handles) = queues.local_handles(worker) else {
            return false;
        };
        if handles.iter().any(|handle| {
            !self.record(*handle).is_some_and(|record| {
                record.state == TaskState::Runnable
                    && record.queued
                    && record.dispatch_owner.is_none()
            })
        }) {
            return false;
        }

        let Some(queues) = &mut self.stealing else {
            return true;
        };
        if queues.transfer_worker_to_injector(worker).is_err() {
            return false;
        }
        self.active.remove(&worker);
        self.mark_activity();
        true
    }

    #[cfg(test)]
    fn insert_active_for_test(&mut self, worker: WorkerId, handle: i64) {
        if !self.push_active(worker, handle) {
            runtime_failure("scatto runtime: duplicate active test task\n");
        }
    }

    fn remove_queued(&mut self, handle: i64) {
        self.remove_runnable(handle);
    }

    fn slot(handle: i64) -> Option<(usize, u32)> {
        if handle <= 0 {
            return None;
        }
        let raw = handle as u64;
        let slot = u32::try_from(raw & 0xffff_ffff).ok()?;
        let generation = u32::try_from(raw >> 32).ok()?;
        if slot == 0 || generation == 0 {
            return None;
        }
        Some((slot as usize - 1, generation))
    }

    fn record(&self, handle: i64) -> Option<&TaskRecord> {
        let (index, generation) = Self::slot(handle)?;
        let record = self.slots.get(index)?.as_deref()?;
        (record.generation == generation).then_some(record)
    }

    fn record_mut(&mut self, handle: i64) -> Option<&mut TaskRecord> {
        let (index, generation) = Self::slot(handle)?;
        let record = self.slots.get_mut(index)?.as_deref_mut()?;
        (record.generation == generation).then_some(record)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn cancellation_requested(&self, handle: i64) -> Option<bool> {
        self.record(handle).map(|record| record.cancel_requested)
    }

    fn checkpoint_cancellation(
        &mut self,
        handle: i64,
        now: impl FnOnce() -> Instant,
    ) -> Option<bool> {
        let record = self.record_mut(handle)?;
        if record.cancel_requested {
            return Some(true);
        }
        let Some(deadline) = record.deadline else {
            return Some(false);
        };
        if now() < deadline.0 {
            return Some(false);
        }
        record.deadline = None;
        record.cancel_requested = true;
        self.timers.remove(&deadline);
        Some(true)
    }

    fn next_timer_deadline(&self) -> Option<Instant> {
        self.timers.keys().next().map(|key| key.0)
    }

    fn wait_deadline(&self, root: i64) -> Option<Instant> {
        let mut deadline: Option<Instant> = None;
        let mut current = Some(root);
        while let Some(handle) = current {
            let record = self.record(handle)?;
            for candidate in [
                record.timer.map(|timer| timer.0),
                record.deadline.map(|deadline| deadline.0),
            ]
            .into_iter()
            .flatten()
            {
                deadline = Some(deadline.map_or(candidate, |earliest| earliest.min(candidate)));
            }
            current = record.waiting_on;
        }
        deadline
    }

    fn expects_reactor_completion(&self, root: i64) -> bool {
        let mut current = Some(root);
        while let Some(handle) = current {
            let Some(record) = self.record(handle) else {
                return false;
            };
            if record.native_context.is_some() {
                return true;
            }
            if record.awaiting_external {
                return true;
            }
            current = record.waiting_on;
        }
        false
    }

    fn remove(&mut self, handle: i64) -> Option<Box<TaskRecord>> {
        let root = self.remove_one(handle)?;
        let mut next = self.owned_destination(&root, handle);
        while let Some(child) = next {
            let Some(record) = self.remove_one(child) else {
                break;
            };
            next = self.owned_destination(&record, child);
        }
        Some(root)
    }

    fn owned_destination(&self, record: &TaskRecord, handle: i64) -> Option<i64> {
        let child = record.await_destination?.child;
        if child == handle {
            return None;
        }
        self.record(child).and_then(|child_record| {
            (child_record.waiter.is_none() && !self.active_contains(child)).then_some(child)
        })
    }

    fn register_sqlite_connection(
        &mut self,
        owner: i64,
        connection: u64,
        cleanup: SqliteConnectionCleanup,
    ) -> bool {
        if owner <= 0 || connection == 0 || !self.active_contains(owner) {
            return false;
        }
        let Some(record) = self.record_mut(owner) else {
            return false;
        };
        if record.state != TaskState::Running
            || record
                .owned_sqlite_connections
                .iter()
                .any(|(owned, _)| *owned == connection)
        {
            return false;
        }
        record.owned_sqlite_connections.push((connection, cleanup));
        true
    }

    fn take_sqlite_connection(&mut self, owner: i64, connection: u64) -> bool {
        if owner <= 0 || connection == 0 || !self.active_contains(owner) {
            return false;
        }
        let Some(record) = self.record_mut(owner) else {
            return false;
        };
        if record.state != TaskState::Running {
            return false;
        }
        let Some(index) = record
            .owned_sqlite_connections
            .iter()
            .position(|(owned, _)| *owned == connection)
        else {
            return false;
        };
        record.owned_sqlite_connections.swap_remove(index);
        true
    }

    fn queue_sqlite_connection_cleanup(&mut self, owner: i64) {
        let owned = self
            .record_mut(owner)
            .map(|record| std::mem::take(&mut record.owned_sqlite_connections))
            .unwrap_or_default();
        self.pending_sqlite_connection_cleanups.extend(owned);
    }

    fn remove_one(&mut self, handle: i64) -> Option<Box<TaskRecord>> {
        let (index, generation) = Self::slot(handle)?;
        let mut record = self.slots.get_mut(index)?.take()?;
        if record.generation != generation {
            self.slots[index] = Some(record);
            return None;
        }
        match record.native_context {
            Some(NativeTaskContext::Http(context)) => {
                if let Some(stream) = crate::http::release_request_for_task(context) {
                    self.pending_http_stream_cleanups.push(stream);
                }
            }
            Some(NativeTaskContext::Process(context)) => {
                self.pending_process_cleanups.push(context)
            }
            None => {}
        }
        if let Some(context) = record.http_server_context.take() {
            self.pending_server_cleanups.push(context);
        }
        self.pending_http_session_cleanups
            .append(&mut record.owned_http_sessions);
        self.pending_http_stream_cleanups
            .append(&mut record.owned_http_streams);
        self.pending_sqlite_connection_cleanups
            .append(&mut record.owned_sqlite_connections);
        if record.queued {
            self.remove_queued(handle);
        }
        for timer in [record.timer.take(), record.deadline.take()]
            .into_iter()
            .flatten()
        {
            self.timers.remove(&timer);
        }
        if let Some(parent) = record.waiter {
            let parent_is_active = self.active_contains(parent);
            let can_enqueue = self.runnable_len() < self.queue_capacity;
            let mut wake_parent = false;
            if let Some(parent_record) = self.record_mut(parent)
                && parent_record.waiting_on == Some(handle)
            {
                parent_record.waiting_on = None;
                if parent_is_active {
                    parent_record.state = TaskState::Running;
                } else if parent_record.state == TaskState::Waiting {
                    if !can_enqueue {
                        runtime_failure("scatto runtime: waiter wake queue is full\n");
                    }
                    parent_record.state = TaskState::Runnable;
                    parent_record.queued = true;
                    parent_record.notified = false;
                    wake_parent = true;
                }
            }
            if wake_parent {
                self.push_runnable(parent);
            }
        }
        if let Some(child) = record.waiting_on
            && let Some(child_record) = self.record_mut(child)
            && child_record.waiter == Some(handle)
        {
            child_record.waiter = None;
        }
        self.live = self.live.saturating_sub(1);
        Some(record)
    }

    fn roots(&self, roots: &mut Vec<RootEntry>) {
        for record in self.slots.iter().filter_map(Option::as_deref) {
            if let Some(entry) = record.entry() {
                roots.push(entry);
            }
        }
    }
}

static TASKS: Mutex<TaskTable> = Mutex::new(TaskTable::new());
static PARK_GATE: ParkGate = ParkGate::new();

#[derive(Clone, Copy)]
struct IdleParkRequest {
    generation: u64,
    deadline: Option<Instant>,
}

fn with_tasks<T>(operation: impl FnOnce(&mut TaskTable) -> T) -> T {
    crate::worker::claim_managed_thread();
    crate::worker::safepoint();
    let worker = crate::worker::current_worker_id().unwrap_or(1);
    let mut guard: MutexGuard<'static, TaskTable> = TASKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.current_worker = worker;
    guard.ensure_worker_queue(worker);
    let before = guard.activity_generation;
    let result = operation(&mut guard);
    let cleanups = std::mem::take(&mut guard.pending_server_cleanups);
    let session_cleanups = std::mem::take(&mut guard.pending_http_session_cleanups);
    let stream_cleanups = std::mem::take(&mut guard.pending_http_stream_cleanups);
    let sqlite_connection_cleanups = std::mem::take(&mut guard.pending_sqlite_connection_cleanups);
    let process_cleanups = std::mem::take(&mut guard.pending_process_cleanups);
    let changed = guard.activity_generation != before;
    drop(guard);
    if changed {
        PARK_GATE.notify();
    }
    for context in cleanups {
        crate::http_server::cleanup_task_context(context);
    }
    for handle in stream_cleanups {
        crate::http::cleanup_owned_stream(handle);
    }
    for handle in session_cleanups {
        crate::http::cleanup_owned_session(handle);
    }
    for (handle, cleanup) in sqlite_connection_cleanups {
        cleanup(handle);
    }
    for context in process_cleanups {
        crate::process_bridge::release(context);
    }
    result
}

pub(crate) fn set_http_server_context(handle: i64, context: crate::http_server::TaskContext) {
    with_tasks(|tasks| {
        if let Some(record) = tasks.record_mut(handle) {
            record.http_server_context = Some(context);
        }
    });
}

pub(crate) fn clear_http_server_context(handle: i64) {
    if handle == 0 {
        return;
    }
    with_tasks(|tasks| {
        if let Some(record) = tasks.record_mut(handle) {
            record.http_server_context = None;
        }
    });
}

pub(crate) fn register_http_session(owner: i64, session: i64) -> bool {
    with_tasks(|tasks| {
        if !tasks.active_contains(owner) {
            return false;
        }
        let Some(record) = tasks.record_mut(owner) else {
            return false;
        };
        if record.state != TaskState::Running || record.owned_http_sessions.contains(&session) {
            return false;
        }
        record.owned_http_sessions.push(session);
        true
    })
}

pub(crate) fn clear_http_session(owner: i64, session: i64) {
    with_tasks(|tasks| {
        if let Some(record) = tasks.record_mut(owner) {
            record.owned_http_sessions.retain(|owned| *owned != session);
        }
    });
}

pub(crate) fn register_http_stream(owner: i64, stream: i64) -> bool {
    with_tasks(|tasks| {
        if !tasks.active_contains(owner) {
            return false;
        }
        let Some(record) = tasks.record_mut(owner) else {
            return false;
        };
        if record.state != TaskState::Running || record.owned_http_streams.contains(&stream) {
            return false;
        }
        record.owned_http_streams.push(stream);
        true
    })
}

pub(crate) fn clear_http_stream(owner: i64, stream: i64) {
    with_tasks(|tasks| {
        if let Some(record) = tasks.record_mut(owner) {
            record.owned_http_streams.retain(|owned| *owned != stream);
        }
    });
}

pub(crate) fn register_sqlite_connection(
    owner: i64,
    connection: u64,
    cleanup: SqliteConnectionCleanup,
) -> bool {
    with_tasks(|tasks| tasks.register_sqlite_connection(owner, connection, cleanup))
}

pub(crate) fn take_sqlite_connection(owner: i64, connection: u64) -> bool {
    with_tasks(|tasks| tasks.take_sqlite_connection(owner, connection))
}

pub(crate) fn notify_scheduler_wakeup() {
    PARK_GATE.notify();
}

/// Removes a test worker from task scheduling before its OS thread exits.
///
/// A failed transfer leaves the worker registered and its local queue intact;
/// the worker guard treats that as a fatal shutdown invariant violation.
#[cfg(test)]
pub(crate) fn unregister_test_worker(worker: WorkerId) -> bool {
    with_tasks(|tasks| tasks.unregister_worker(worker))
}

fn idle_park_request(tasks: &TaskTable) -> Option<IdleParkRequest> {
    // Snapshot the generation before checking the predicates. Any event after
    // the checks increments it; an event before the checks is observed below.
    let generation = PARK_GATE.generation();
    if crate::worker::gc_stop_requested()
        || !tasks.runnable_is_empty()
        || !tasks.deferred_reactor_completions.is_empty()
        || GLOBAL_INBOX.has_pending()
    {
        return None;
    }
    Some(IdleParkRequest {
        generation,
        deadline: tasks.next_timer_deadline(),
    })
}

fn park_worker_until_event(request: IdleParkRequest) -> ParkOutcome {
    let deadline = request.deadline;
    let timeout = deadline
        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(IDLE_PARK_FALLBACK);
    PARK_GATE.park_until(request.generation, timeout)
}

#[cfg(test)]
fn install_test_work_stealing(
    workers: &[WorkerId],
    local_capacity: usize,
) -> Result<(), crate::scheduler::QueueError> {
    with_tasks(|tasks| {
        if tasks.live != 0 || !tasks.runnable_is_empty() || !tasks.timers.is_empty() {
            runtime_failure("scatto runtime: scheduler installed over live tasks\n");
        }
        let total_capacity = local_capacity
            .checked_mul(2)
            .unwrap_or_else(|| runtime_failure("scatto runtime: scheduler capacity overflow\n"));
        let mut queues =
            WorkStealingQueues::with_total_capacity(local_capacity, local_capacity, total_capacity)
                .unwrap_or_else(|| {
                    runtime_failure("scatto runtime: invalid test scheduler capacity\n")
                });
        for worker in workers {
            queues.register_worker(*worker)?;
        }
        tasks.stealing = Some(queues);
        tasks.queue_capacity = total_capacity;
        tasks.steal_cursor = 0;
        Ok(())
    })
}

#[cfg(test)]
fn clear_test_work_stealing() {
    with_tasks(|tasks| {
        if tasks.live != 0 || !tasks.runnable_is_empty() || !tasks.timers.is_empty() {
            runtime_failure("scatto runtime: clearing scheduler with live tasks\n");
        }
        tasks.stealing = None;
        tasks.queue_capacity = MAX_TASKS;
        tasks.steal_cursor = 0;
    });
}

#[unsafe(no_mangle)]
/// Posts one reactor completion from any thread without touching the task table.
///
/// Returns `0` on success, `1` when the bounded inbox is full and `2` for an
/// invalid target. The managed thread later drains it with
/// `scatto_rt_reactor_drain` under `with_tasks`.
pub extern "C" fn scatto_rt_reactor_post(handle: i64, generation: u32, status: u32) -> i32 {
    match GLOBAL_INBOX.post(Completion {
        handle,
        generation,
        status,
    }) {
        Ok(()) => {
            notify_scheduler_wakeup();
            0
        }
        Err(PostError::Full) => 1,
        Err(PostError::InvalidTarget) => 2,
    }
}

pub(crate) fn reactor_generation(handle: i64) -> Option<u32> {
    TaskTable::slot(handle).map(|(_, generation)| generation)
}

#[unsafe(no_mangle)]
/// Drains reactor completions and settles the matching tasks under a
/// generation check; stale, terminal and unknown-target completions are
/// discarded. Returns the number of completions applied.
pub extern "C" fn scatto_rt_reactor_drain() -> i32 {
    with_tasks(|tasks| {
        if tasks.deferred_reactor_completions.is_empty() {
            let mut completions = Vec::new();
            GLOBAL_INBOX.drain(MAX_COMPLETIONS, &mut completions);
            tasks.deferred_reactor_completions.extend(completions);
        }
        if tasks.deferred_reactor_completions.is_empty() {
            0
        } else {
            tasks.drain_deferred_reactor_completions()
        }
    })
}

pub(crate) fn root_snapshot() -> Vec<RootEntry> {
    with_tasks(|tasks| {
        let mut roots = Vec::with_capacity(tasks.live);
        tasks.roots(&mut roots);
        roots
    })
}

fn poll_task(poll: usize, payload: *mut u8) -> i32 {
    if poll == 0 {
        return 3;
    }
    // SAFETY: The compiler emits this C-ABI callback for the matching payload.
    let poll: unsafe extern "C" fn(*mut u8) -> i32 = unsafe { std::mem::transmute(poll) };
    unsafe { poll(payload) }
}

fn arm_current_timer_until(deadline: Instant) -> TimerResult {
    let Some(handle) = crate::worker::current_task() else {
        return TimerResult::InvalidState;
    };
    with_tasks(|tasks| tasks.arm_timer(handle, deadline))
}

#[cfg_attr(not(test), allow(dead_code))]
fn arm_current_timer(delay: Duration) -> TimerResult {
    let Some(deadline) = Instant::now().checked_add(delay) else {
        return TimerResult::Limit;
    };
    arm_current_timer_until(deadline)
}

/// Native payload for the compiler-recognized `await time.sleep(ms)` task.
/// The first two words are exactly the native layout of
/// `Result<Unit, TaskError>`; the remaining fields are private poll state.
#[repr(C)]
struct TimeSleepPayload {
    result_tag: u32,
    error_tag: u32,
    delay_ms: i64,
    deadline: Option<Instant>,
}

impl TimeSleepPayload {
    fn new(delay_ms: i64) -> Self {
        Self {
            result_tag: TIME_SLEEP_UNFINISHED,
            error_tag: 0,
            delay_ms,
            deadline: None,
        }
    }

    fn complete(&mut self, result: Result<(), u32>) -> i32 {
        (self.result_tag, self.error_tag) = match result {
            Ok(()) => (TASK_RESULT_OK, 0),
            Err(error) => (TASK_RESULT_ERR, error),
        };
        TASK_STATUS_READY
    }
}

fn poll_time_sleep(
    payload: &mut TimeSleepPayload,
    now: Instant,
    arm_timer: impl FnOnce(Instant) -> TimerResult,
) -> i32 {
    if payload.result_tag != TIME_SLEEP_UNFINISHED {
        return TASK_STATUS_FAILURE;
    }
    let deadline = match payload.deadline {
        Some(deadline) => deadline,
        None => {
            let Ok(delay_ms) = u64::try_from(payload.delay_ms) else {
                return payload.complete(Err(TASK_ERROR_INVALID_TIMEOUT));
            };
            let Some(deadline) = now.checked_add(Duration::from_millis(delay_ms)) else {
                return payload.complete(Err(TASK_ERROR_INVALID_TIMEOUT));
            };
            deadline
        }
    };
    if now >= deadline {
        return payload.complete(Ok(()));
    }

    // Keep the original deadline if the scheduler wakes this task early.
    match arm_timer(deadline) {
        TimerResult::Armed | TimerResult::Replaced => {
            payload.deadline = Some(deadline);
            TASK_STATUS_PENDING
        }
        TimerResult::InvalidHandle | TimerResult::InvalidState | TimerResult::Limit => {
            payload.complete(Err(TASK_ERROR_LIMIT))
        }
    }
}

unsafe extern "C" fn time_sleep_poll(frame: *mut u8) -> i32 {
    if frame.is_null() {
        return TASK_STATUS_FAILURE;
    }
    // SAFETY: `scatto_rt_time_sleep` creates this task with a copied,
    // `align_of::<TimeSleepPayload>()`-aligned payload of exactly this type;
    // task-table polling preserves that allocation until this callback ends.
    let payload = unsafe { &mut *frame.cast::<TimeSleepPayload>() };
    poll_time_sleep(payload, Instant::now(), arm_current_timer_until)
}

/// Creates the lazy monotonic sleep task consumed by `await time.sleep(ms)`.
///
/// The timer is armed by the first poll, not by task creation. A zero delay
/// completes immediately; invalid and overflowing delays complete as a typed
/// `TaskError.InvalidTimeout`. A zero handle is reserved for runtime task
/// admission or allocation failure.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_time_sleep(delay_ms: i64) -> i64 {
    let payload = TimeSleepPayload::new(delay_ms);
    // SAFETY: the matching native poll uses this exact layout and the
    // constructor copies the payload before returning. The native Instant
    // has no managed references, so this frame needs no root descriptor.
    unsafe {
        task_new_with_context(
            time_sleep_poll as *const () as usize,
            ptr::addr_of!(payload).cast::<u8>(),
            std::mem::size_of::<TimeSleepPayload>(),
            std::mem::align_of::<TimeSleepPayload>(),
            0,
            None,
            false,
        )
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn set_current_deadline(delay: Duration) -> TimerResult {
    let Some(handle) = crate::worker::current_task() else {
        return TimerResult::InvalidState;
    };
    let Some(deadline) = Instant::now().checked_add(delay) else {
        return TimerResult::Limit;
    };
    with_tasks(|tasks| tasks.arm_deadline(handle, deadline))
}

pub(crate) fn arm_task_deadline(handle: i64, timeout_ms: u64) -> bool {
    let Some(deadline) = Instant::now().checked_add(Duration::from_millis(timeout_ms)) else {
        return false;
    };
    with_tasks(|tasks| {
        matches!(
            tasks.arm_deadline(handle, deadline),
            TimerResult::Armed | TimerResult::Replaced
        )
    })
}

#[unsafe(no_mangle)]
/// Creates a lazy runtime task from an aligned compiler payload copy.
///
/// # Safety
///
/// A non-zero `payload_size` requires `payload` to reference that many readable
/// bytes. `poll` must be a valid C-ABI callback and `root_descriptor` either
/// zero or a valid compiler root descriptor.
pub unsafe extern "C" fn scatto_rt_task_new(
    poll: usize,
    payload: *const u8,
    payload_size: usize,
    payload_align: usize,
    root_descriptor: usize,
) -> i64 {
    unsafe {
        task_new_with_context(
            poll,
            payload,
            payload_size,
            payload_align,
            root_descriptor,
            None,
            false,
        )
    }
}

/// Creates a task with runtime-private native adapter state.
///
/// # Safety
///
/// The same requirements as [`scatto_rt_task_new`] apply.
pub(crate) unsafe fn task_new_with_context(
    poll: usize,
    payload: *const u8,
    payload_size: usize,
    payload_align: usize,
    root_descriptor: usize,
    native_context: Option<NativeTaskContext>,
    awaiting_external: bool,
) -> i64 {
    crate::worker::claim_managed_thread();
    if poll == 0 || payload_size > MAX_TASK_PAYLOAD {
        return 0;
    }
    if root_descriptor != 0
        && !crate::validate_task_root_descriptor(root_descriptor, payload_size, payload_align)
    {
        return 0;
    }
    let Some(payload) = AlignedPayload::copy_from(payload, payload_size, payload_align) else {
        return 0;
    };
    with_tasks(|tasks| {
        tasks
            .insert(TaskRecord {
                generation: 1,
                state: TaskState::New,
                dispatch_owner: None,
                poll,
                payload,
                payload_size,
                payload_align,
                root_descriptor,
                result_binding: None,
                queued: false,
                notified: false,
                cancel_requested: false,
                waiter: None,
                waiting_on: None,
                await_destination: None,
                timer: None,
                deadline: None,
                poll_count: 0,
                reactor_status: None,
                native_context,
                awaiting_external,
                http_server_context: None,
                owned_http_sessions: Vec::new(),
                owned_http_streams: Vec::new(),
                owned_sqlite_connections: Vec::new(),
            })
            .unwrap_or(0)
    })
}

enum PollOutcome {
    Ready,
    Retained(i64),
    Yielded,
    Cancelled,
    Pending,
    Invalid,
    Failure,
    Terminal,
}

impl PollOutcome {
    const fn status(self) -> i32 {
        match self {
            Self::Ready | Self::Pending => 0,
            Self::Invalid => 1,
            Self::Cancelled => 2,
            // `Yielded` never escapes `task_await`; mapping it to a failure
            // keeps an escape loud rather than silently returning success.
            Self::Yielded | Self::Failure => TASK_STATUS_FAILURE,
            Self::Retained(_) | Self::Terminal => 4,
        }
    }
}

/// Registers a resumable await whose result is copied into the active parent
/// task's frame after the child completes.
///
/// The operation never accepts a raw destination pointer. `parent_result_offset`
/// and `result_size` must name one exact field in the parent's validated frame
/// descriptor.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_task_await_into(
    child: i64,
    parent_result_offset: usize,
    result_size: usize,
) -> i32 {
    crate::worker::claim_managed_thread();
    let Some(parent) = crate::worker::current_task() else {
        return TASK_STATUS_FAILURE;
    };
    if parent == child {
        return TASK_STATUS_FAILURE;
    }

    with_tasks(|tasks| {
        let (parent_state, waiting_on, destination, root_descriptor, payload_size, payload_align) = {
            let Some(record) = tasks.record(parent) else {
                return TASK_STATUS_FAILURE;
            };
            (
                record.state,
                record.waiting_on,
                record.await_destination,
                record.root_descriptor,
                record.payload_size,
                record.payload_align,
            )
        };
        if parent_state != TaskState::Running {
            return TASK_STATUS_FAILURE;
        }
        if let Some(existing) = destination {
            if existing.child != child
                || existing.offset != parent_result_offset
                || existing.size != result_size
            {
                return TASK_STATUS_FAILURE;
            }
            let child_state = match tasks.record(child) {
                Some(record) => record.state,
                None => return TASK_STATUS_FAILURE,
            };
            if child_state == TaskState::Complete {
                return if tasks
                    .consume_awaited_result(parent, child, parent_result_offset, result_size)
                    .is_ok()
                {
                    TASK_STATUS_READY
                } else {
                    TASK_STATUS_FAILURE
                };
            }
            return if waiting_on == Some(child) {
                TASK_STATUS_PENDING
            } else {
                TASK_STATUS_FAILURE
            };
        }
        if waiting_on.is_some()
            || !crate::validate_frame_destination(
                root_descriptor,
                payload_size,
                payload_align,
                parent_result_offset,
                result_size,
            )
        {
            return TASK_STATUS_FAILURE;
        }
        let child_state = match tasks.record(child) {
            Some(record) => record.state,
            None => return TASK_STATUS_FAILURE,
        };
        let new_destination = AwaitDestination {
            child,
            offset: parent_result_offset,
            size: result_size,
        };
        let Some(parent_record) = tasks.record_mut(parent) else {
            return TASK_STATUS_FAILURE;
        };
        parent_record.await_destination = Some(new_destination);

        match child_state {
            TaskState::Complete => {
                if tasks
                    .consume_awaited_result(parent, child, parent_result_offset, result_size)
                    .is_ok()
                {
                    TASK_STATUS_READY
                } else {
                    tasks.clear_await_destination(parent);
                    TASK_STATUS_FAILURE
                }
            }
            TaskState::New | TaskState::Runnable | TaskState::Running | TaskState::Waiting => {
                match tasks.attach_waiter(parent, child) {
                    Ok(()) => TASK_STATUS_PENDING,
                    Err(_) => {
                        tasks.clear_await_destination(parent);
                        TASK_STATUS_FAILURE
                    }
                }
            }
            TaskState::Cancelled => {
                tasks.clear_await_destination(parent);
                TASK_STATUS_FAILURE
            }
        }
    })
}

/// Observes the GC epoch, checks cooperative cancellation and charges one work
/// unit at an async loop checkpoint.
///
/// Returns `0` to continue, `1` when the current poll must return `Yield`, and
/// `2` when the task must terminate as cancelled. Calling this outside a
/// dispatched task is a fail-closed runtime error.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_task_checkpoint() -> i32 {
    let Some(handle) = crate::worker::current_task() else {
        runtime_failure("scatto runtime: checkpoint outside a dispatch\n");
    };
    crate::worker::observe_gc_epoch();
    let cancelled = with_tasks(|tasks| tasks.checkpoint_cancellation(handle, Instant::now));
    match cancelled {
        Some(true) => return TASK_CHECKPOINT_CANCELLED,
        Some(false) => {}
        None => runtime_failure("scatto runtime: checkpoint task is missing\n"),
    }
    if crate::worker::charge_checkpoint() {
        TASK_CHECKPOINT_YIELD
    } else {
        TASK_CHECKPOINT_CONTINUE
    }
}

/// Polls one dispatched task using a validated, task-bound result request.
///
/// # Safety
///
/// A non-zero result size requires `request.output` to reference that many
/// writable bytes. The caller must reuse the same `request` on every resume
/// for a task and keep its output writable until the poll returns
/// [`PollOutcome::Ready`], fails, or the task is otherwise consumed. The
/// request's binding token fixes the result offset and size at first dispatch;
/// every resumed poll must present the identical request.
unsafe fn poll_running(handle: i64, request: &PollRequest) -> PollOutcome {
    let worker = crate::worker::current_worker_id()
        .unwrap_or_else(|| runtime_failure("scatto runtime: poll without a managed worker\n"));
    unsafe { poll_running_for(worker, handle, request, true) }
}

unsafe fn poll_running_with_parent(
    handle: i64,
    request: &PollRequest,
    link_parent: bool,
) -> PollOutcome {
    let worker = crate::worker::current_worker_id()
        .unwrap_or_else(|| runtime_failure("scatto runtime: poll without a managed worker\n"));
    unsafe { poll_running_for(worker, handle, request, link_parent) }
}

unsafe fn poll_running_for(
    worker: WorkerId,
    handle: i64,
    request: &PollRequest,
    link_parent: bool,
) -> PollOutcome {
    let prepared = with_tasks(|tasks| {
        if !tasks.claim_dispatch(worker, handle) {
            return Err(PollOutcome::Invalid);
        }
        let Some(record) = tasks.record_mut(handle) else {
            return Err(PollOutcome::Invalid);
        };
        if request.copy_result {
            let Some(binding) = request.binding else {
                tasks.remove(handle);
                return Err(PollOutcome::Failure);
            };
            if !binding.is_valid_for(record.payload_size) {
                tasks.remove(handle);
                return Err(PollOutcome::Failure);
            }
            match record.result_binding {
                None => record.result_binding = Some(binding),
                Some(bound) if bound == binding => {}
                Some(_) => {
                    tasks.remove(handle);
                    return Err(PollOutcome::Failure);
                }
            }
        }
        Ok(())
    });
    if let Err(outcome) = prepared {
        return outcome;
    }

    let poll = with_tasks(|tasks| {
        if link_parent
            && let Some(parent) = tasks.active_top(worker)
            && tasks.attach_waiter(parent, handle).is_err()
        {
            return Err(PollOutcome::Failure);
        }
        if !tasks.claim_dispatch(worker, handle) {
            return Err(PollOutcome::Invalid);
        }
        let Some(record) = tasks.record(handle) else {
            return Err(PollOutcome::Invalid);
        };
        let poll = (record.poll, record.payload.as_ptr());
        if !tasks.push_active(worker, handle) {
            return Err(PollOutcome::Failure);
        }
        Ok(poll)
    });
    let (poll, payload) = match poll {
        Ok(poll) => poll,
        Err(outcome) => {
            with_tasks(|tasks| {
                tasks.remove(handle);
            });
            return outcome;
        }
    };

    // A callback may await another task or trigger a collection that
    // snapshots task roots, so it must run without the task-table lock.
    crate::worker::begin_dispatch(handle);
    let status = poll_task(poll, payload);
    if !crate::worker::leave_task(handle) {
        runtime_failure("scatto runtime: task context stack underflow\n");
    }

    let (outcome, remove) = with_tasks(|tasks| {
        if !tasks.pop_active(worker, handle) {
            runtime_failure("scatto runtime: lost polling task frame\n");
        }
        match status {
            TASK_STATUS_READY => {
                let retained = tasks
                    .record(handle)
                    .is_some_and(|record| record.waiter.is_some());
                if retained {
                    return match tasks.retain_completion(handle) {
                        Ok(Some(parent)) => {
                            let owned = tasks
                                .record_mut(handle)
                                .map(|record| std::mem::take(&mut record.owned_http_sessions))
                                .unwrap_or_default();
                            tasks.pending_http_session_cleanups.extend(owned);
                            let owned_streams = tasks
                                .record_mut(handle)
                                .map(|record| std::mem::take(&mut record.owned_http_streams))
                                .unwrap_or_default();
                            tasks.pending_http_stream_cleanups.extend(owned_streams);
                            tasks.queue_sqlite_connection_cleanup(handle);
                            (PollOutcome::Retained(parent), false)
                        }
                        Ok(None) => {
                            runtime_failure("scatto runtime: lost retained waiter\n");
                        }
                        // The completion reserved its wake before mutating, so
                        // a full queue here means the runtime cannot preserve
                        // progress. Fail closed instead of stranding the
                        // parent as `Waiting`.
                        Err(WaiterError::QueueFull) => {
                            runtime_failure("scatto runtime: waiter wake queue is full\n");
                        }
                        Err(_) => (PollOutcome::Failure, true),
                    };
                }
                let (owned, owned_streams) = {
                    let Some(record) = tasks.record_mut(handle) else {
                        return (PollOutcome::Invalid, true);
                    };
                    if request.copy_result {
                        let Some(binding) = record.result_binding else {
                            runtime_failure("scatto runtime: missing bound task result request\n");
                        };
                        if request.binding != Some(binding) {
                            runtime_failure("scatto runtime: mismatched task result request\n");
                        }
                        if binding.size > 0 {
                            debug_assert!(binding.is_valid_for(record.payload_size));
                            // SAFETY: The request output and result range were
                            // validated and bound before the first poll. The caller
                            // reuses the same request, and the payload record remains
                            // live until after this copy.
                            unsafe {
                                ptr::copy(
                                    record.payload.as_ptr().add(binding.offset),
                                    request.output,
                                    binding.size,
                                );
                            }
                        }
                    }
                    record.state = TaskState::Complete;
                    record.dispatch_owner = None;
                    (
                        std::mem::take(&mut record.owned_http_sessions),
                        std::mem::take(&mut record.owned_http_streams),
                    )
                };
                tasks.pending_http_session_cleanups.extend(owned);
                tasks.pending_http_stream_cleanups.extend(owned_streams);
                tasks.queue_sqlite_connection_cleanup(handle);
                // Complete is retained only for a structured waiter. Without
                // one, no later operation can consume this record.
                (PollOutcome::Ready, true)
            }
            TASK_STATUS_PENDING => {
                let notified = {
                    let Some(record) = tasks.record_mut(handle) else {
                        return (PollOutcome::Invalid, true);
                    };
                    record.state = TaskState::Waiting;
                    record.dispatch_owner = None;
                    let notified = record.notified;
                    record.notified = false;
                    notified
                };
                if notified {
                    match tasks.publish_wake(handle) {
                        ScheduleResult::Enqueued => {}
                        _ => runtime_failure("scatto runtime: failed to requeue notified task\n"),
                    }
                }
                (PollOutcome::Pending, false)
            }
            TASK_STATUS_YIELD => match tasks.requeue_yield(handle) {
                ScheduleResult::Enqueued => (PollOutcome::Yielded, false),
                ScheduleResult::QueueFull => {
                    runtime_failure("scatto runtime: yield queue is full\n");
                }
                ScheduleResult::InvalidHandle
                | ScheduleResult::Coalesced
                | ScheduleResult::AlreadyTerminal
                | ScheduleResult::InvalidState => {
                    runtime_failure("scatto runtime: invalid yield state\n");
                }
            },
            TASK_STATUS_CANCELLED => {
                let Some(record) = tasks.record_mut(handle) else {
                    return (PollOutcome::Invalid, true);
                };
                if !record.cancel_requested {
                    return (PollOutcome::Failure, true);
                }
                record.state = TaskState::Cancelled;
                record.dispatch_owner = None;
                (PollOutcome::Cancelled, true)
            }
            _ => (PollOutcome::Failure, true),
        }
    });
    if remove {
        with_tasks(|tasks| {
            tasks.remove(handle);
        });
    }
    outcome
}

#[unsafe(no_mangle)]
/// Drives a task to completion in the sequential M4.1 executor.
///
/// # Safety
///
/// A non-zero `result_size` requires `output` to reference that many writable
/// bytes. The task payload holds the result at `result_offset`.
pub unsafe extern "C" fn scatto_rt_task_await(
    handle: i64,
    output: *mut u8,
    result_offset: usize,
    result_size: usize,
) -> i32 {
    enum AwaitStep {
        Dispatch(i64),
        Park(IdleParkRequest),
        Retry,
    }

    let mut polls = 0usize;
    let request = PollRequest::new(output, result_offset, result_size);
    let internal_request = PollRequest::internal();
    loop {
        if polls >= MAX_POLLS_PER_AWAIT {
            with_tasks(|tasks| {
                tasks.remove(handle);
            });
            return 3;
        }
        let _ = scatto_rt_reactor_drain();
        let step = with_tasks(|tasks| {
            let now = Instant::now();
            if tasks.deliver_due_timers(now).is_err() {
                return Err((PollOutcome::Failure, true));
            }
            let state = match tasks.record_mut(handle) {
                Some(record) => (record.state, record.queued),
                None => return Err((PollOutcome::Invalid, false)),
            };
            match state {
                (TaskState::Complete | TaskState::Cancelled, _) => {
                    return Err((PollOutcome::Terminal, false));
                }
                (TaskState::Waiting, _) => {
                    if tasks.runnable_is_empty() {
                        let deadline = tasks.next_timer_deadline();
                        if deadline.is_none() && !tasks.expects_reactor_completion(handle) {
                            return Err((PollOutcome::Failure, true));
                        }
                        return Ok(match idle_park_request(tasks) {
                            Some(mut request) => {
                                request.deadline = match (request.deadline, deadline) {
                                    (Some(left), Some(right)) => Some(left.min(right)),
                                    (Some(deadline), None) | (None, Some(deadline)) => {
                                        Some(deadline)
                                    }
                                    (None, None) => None,
                                };
                                AwaitStep::Park(request)
                            }
                            None => AwaitStep::Retry,
                        });
                    }
                }
                (TaskState::New, false) => match tasks.enqueue_first(handle) {
                    ScheduleResult::Enqueued => {}
                    ScheduleResult::AlreadyTerminal => {
                        return Err((PollOutcome::Terminal, false));
                    }
                    ScheduleResult::InvalidHandle => {
                        return Err((PollOutcome::Invalid, false));
                    }
                    ScheduleResult::InvalidState | ScheduleResult::Coalesced => {
                        return Err((PollOutcome::Invalid, true));
                    }
                    ScheduleResult::QueueFull => {
                        return Err((PollOutcome::Failure, true));
                    }
                },
                (TaskState::Runnable, true) => {}
                (TaskState::Runnable, false) | (TaskState::New, true) => {
                    return Err((PollOutcome::Failure, true));
                }
                (TaskState::Running, _) => {
                    return Err((PollOutcome::Invalid, false));
                }
            }
            let Some(next) = tasks.dequeue_next() else {
                return Err((PollOutcome::Failure, true));
            };
            Ok(AwaitStep::Dispatch(next))
        });
        let next = match step {
            Ok(AwaitStep::Park(request)) => {
                // The task-table lock has been released and suspended task
                // frames are registered roots. Recheck timers and pending
                // reactor completions after collecting.
                if request.deadline.is_some_and(|deadline| {
                    deadline.saturating_duration_since(Instant::now()) >= MIN_IDLE_GC_DELAY
                }) && crate::collect_idle_heap()
                {
                    continue;
                }
                let _ = park_worker_until_event(request);
                continue;
            }
            Ok(AwaitStep::Retry) => continue,
            Ok(AwaitStep::Dispatch(next)) => next,
            Err((outcome, remove)) => {
                if remove {
                    with_tasks(|tasks| {
                        tasks.remove(handle);
                    });
                }
                return outcome.status();
            }
        };
        polls += 1;
        let is_root = next == handle;
        let request = if is_root { &request } else { &internal_request };
        match unsafe { poll_running(next, request) } {
            PollOutcome::Ready => {
                if is_root {
                    return 0;
                }
            }
            PollOutcome::Retained(parent) => {
                if is_root {
                    let consumed = with_tasks(|tasks| unsafe {
                        tasks.consume_waiter_result(
                            parent,
                            handle,
                            output,
                            result_offset,
                            result_size,
                        )
                    });
                    if consumed.is_err() {
                        with_tasks(|tasks| {
                            tasks.remove(handle);
                        });
                        return TASK_STATUS_FAILURE;
                    }
                    return 0;
                }
            }
            PollOutcome::Pending | PollOutcome::Yielded => continue,
            outcome => {
                with_tasks(|tasks| {
                    tasks.remove(handle);
                });
                return outcome.status();
            }
        }
    }
}

fn join_spec_field(record: &TaskRecord, offset: u64, size: u64) -> Option<(usize, usize)> {
    let offset = usize::try_from(offset).ok()?;
    let size = usize::try_from(size).ok()?;
    if offset.checked_add(size)? > record.payload_size {
        return None;
    }
    if !crate::validate_frame_destination(
        record.root_descriptor,
        record.payload_size,
        record.payload_align,
        offset,
        size,
    ) {
        return None;
    }
    Some((offset, size))
}

fn validate_join_spec(spec: &TaskJoinSpec) -> bool {
    if spec.magic != TASK_JOIN_SPEC_MAGIC
        || spec.version != TASK_JOIN_SPEC_VERSION
        || spec.flags != 0
    {
        return false;
    }
    let Some(result_end) = spec.result_offset.checked_add(spec.result_size) else {
        return false;
    };
    if spec.result_size == 0 {
        return false;
    }
    let Some(first_out_end) = spec.first_output_offset.checked_add(spec.first_output_size) else {
        return false;
    };
    if result_end == 0 || first_out_end == 0 {
        return false;
    }
    match spec.mode {
        TASK_JOIN_MODE_JOIN2 => {
            let Some(second_out_end) = spec
                .second_output_offset
                .checked_add(spec.second_output_size)
            else {
                return false;
            };
            if spec.outer_payload_offset > spec.result_size
                || spec
                    .first_field_offset
                    .checked_add(spec.first_field_size)
                    .is_none()
                || spec
                    .second_field_offset
                    .checked_add(spec.second_field_size)
                    .is_none()
                || spec
                    .outer_payload_offset
                    .checked_add(spec.first_field_offset)
                    .and_then(|offset| offset.checked_add(spec.first_field_size))
                    .is_none_or(|end| end > spec.result_size)
                || spec
                    .outer_payload_offset
                    .checked_add(spec.second_field_offset)
                    .and_then(|offset| offset.checked_add(spec.second_field_size))
                    .is_none_or(|end| end > spec.result_size)
            {
                return false;
            }
            second_out_end > 0
        }
        TASK_JOIN_MODE_TRY_JOIN2 => {
            let Some(second_out_end) = spec
                .second_output_offset
                .checked_add(spec.second_output_size)
            else {
                return false;
            };
            let Some(error_out_end) = spec.error_output_offset.checked_add(spec.error_output_size)
            else {
                return false;
            };
            let Some(inner_start) = spec
                .outer_payload_offset
                .checked_add(spec.inner_payload_offset)
            else {
                return false;
            };
            if spec.outer_payload_offset > spec.result_size
                || spec.inner_payload_offset > spec.result_size
                || spec
                    .first_ok_offset
                    .checked_add(spec.first_ok_size)
                    .is_none_or(|end| end > spec.first_output_size)
                || spec
                    .first_err_offset
                    .checked_add(spec.first_err_size)
                    .is_none_or(|end| end > spec.first_output_size)
                || spec
                    .second_ok_offset
                    .checked_add(spec.second_ok_size)
                    .is_none_or(|end| end > spec.second_output_size)
                || spec
                    .second_err_offset
                    .checked_add(spec.second_err_size)
                    .is_none_or(|end| end > spec.second_output_size)
                || inner_start
                    .checked_add(spec.first_field_offset)
                    .and_then(|offset| offset.checked_add(spec.first_field_size))
                    .is_none_or(|end| end > spec.result_size)
                || inner_start
                    .checked_add(spec.second_field_offset)
                    .and_then(|offset| offset.checked_add(spec.second_field_size))
                    .is_none_or(|end| end > spec.result_size)
                || inner_start
                    .checked_add(spec.error_output_size)
                    .is_none_or(|end| end > spec.result_size)
            {
                return false;
            }
            second_out_end > 0 && error_out_end > 0
        }
        TASK_JOIN_MODE_TIMEOUT => {
            spec.second_output_size == 0
                && spec.error_output_size == 0
                && spec.inner_payload_offset == 0
                && first_out_end > 0
        }
        _ => false,
    }
}

fn start_join_tasks(tasks: &mut TaskTable, handles: &[i64]) -> Result<(), i32> {
    let mut new_count = 0usize;
    for handle in handles {
        let Some(record) = tasks.record(*handle) else {
            return Err(TASK_JOIN_FAILURE);
        };
        match record.state {
            TaskState::New => new_count = new_count.saturating_add(1),
            TaskState::Runnable => {}
            TaskState::Running
            | TaskState::Waiting
            | TaskState::Complete
            | TaskState::Cancelled => {
                return Err(TASK_JOIN_FAILURE);
            }
        }
    }
    if tasks
        .runnable_len()
        .checked_add(new_count)
        .is_none_or(|total| total > tasks.queue_capacity)
    {
        return Err(TASK_JOIN_LIMIT);
    }
    for handle in handles {
        if tasks
            .record(*handle)
            .is_some_and(|record| record.state == TaskState::New)
            && tasks.enqueue_first(*handle) != ScheduleResult::Enqueued
        {
            return Err(TASK_JOIN_FAILURE);
        }
    }
    Ok(())
}

fn dispose_join_tasks(tasks: &mut TaskTable, handles: &[i64]) {
    for handle in handles {
        tasks.remove(*handle);
    }
}

fn request_join_cancellation(tasks: &mut TaskTable, handles: &[i64]) {
    for handle in handles {
        if tasks.record(*handle).is_some() {
            let _ = tasks.cancel_task(*handle);
        }
    }
}

#[derive(Clone, Copy)]
enum JoinTerminalCause {
    ApplicationError,
    Cancelled,
    Timeout,
}

fn write_u32(pointer: *mut u8, offset: usize, value: u32) {
    // SAFETY: callers validate the destination range before writing.
    unsafe { ptr::write(pointer.add(offset).cast::<u32>(), value) };
}

fn copy_parent_range(parent: *mut u8, destination: usize, source: usize, size: usize) {
    if size == 0 {
        return;
    }
    // SAFETY: callers validate both ranges against the same parent payload.
    unsafe { ptr::copy(parent.add(source), parent.add(destination), size) };
}

unsafe fn write_join_error(parent: *mut u8, spec: &TaskJoinSpec, tag: u32) {
    let result = spec.result_offset as usize;
    let payload = result + spec.outer_payload_offset as usize;
    write_u32(parent, result, 0);
    write_u32(parent, payload, tag);
}

/// Runs a two-child join, try_join2 or timeout combinator on the N=1 queue.
///
/// The descriptor and every parent-frame destination are validated before any
/// child is started. Both join children are admitted before either is polled.
/// The driver polls the shared bounded queue and copies a ready result into the
/// parent frame immediately, so no raw pointer or child handle escapes.
///
/// # Safety
///
/// `spec` must point to a readable, correctly aligned `TaskJoinSpec`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_task_join(
    first: i64,
    second: i64,
    spec: *const TaskJoinSpec,
) -> i32 {
    crate::worker::claim_managed_thread();
    if spec.is_null() || !spec.is_aligned() {
        return TASK_JOIN_FAILURE;
    }
    let spec = unsafe { ptr::read(spec) };
    if !validate_join_spec(&spec) || first == second && spec.mode != TASK_JOIN_MODE_TIMEOUT {
        return TASK_JOIN_FAILURE;
    }
    let Some(parent) = crate::worker::current_task() else {
        return TASK_JOIN_FAILURE;
    };
    let handle_values = [first, second];
    let handles: &[i64] = if spec.mode == TASK_JOIN_MODE_TIMEOUT {
        &handle_values[..1]
    } else {
        &handle_values
    };
    let (
        payload_pointer,
        _payload_size,
        _payload_align,
        result_range,
        first_range,
        second_range,
        error_range,
    ) = match with_tasks(|tasks| {
        let Some(record) = tasks.record(parent) else {
            return Err(TASK_JOIN_FAILURE);
        };
        if record.state != TaskState::Running {
            return Err(TASK_JOIN_FAILURE);
        }
        let result = join_spec_field(record, spec.result_offset, spec.result_size)
            .ok_or(TASK_JOIN_FAILURE)?;
        let first_output =
            join_spec_field(record, spec.first_output_offset, spec.first_output_size)
                .ok_or(TASK_JOIN_FAILURE)?;
        let second_output =
            join_spec_field(record, spec.second_output_offset, spec.second_output_size)
                .unwrap_or((0, 0));
        let error_output =
            join_spec_field(record, spec.error_output_offset, spec.error_output_size)
                .unwrap_or((0, 0));
        if spec.mode != TASK_JOIN_MODE_TIMEOUT
            && (second_output.1 == 0
                || spec.mode == TASK_JOIN_MODE_TRY_JOIN2 && error_output.1 == 0)
        {
            return Err(TASK_JOIN_FAILURE);
        }
        Ok((
            record.payload.as_ptr(),
            record.payload_size,
            record.payload_align,
            result,
            first_output,
            second_output,
            error_output,
        ))
    }) {
        Ok(values) => values,
        Err(status) => return status,
    };

    if spec.mode == TASK_JOIN_MODE_TIMEOUT {
        if spec.timeout_ms < 0 {
            with_tasks(|tasks| dispose_join_tasks(tasks, handles));
            unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_INVALID_TIMEOUT) };
            return TASK_JOIN_READY;
        }
        if spec.timeout_ms == 0 {
            with_tasks(|tasks| dispose_join_tasks(tasks, handles));
            unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_TIMEOUT) };
            return TASK_JOIN_READY;
        }
    }

    let timeout_deadline = if spec.mode == TASK_JOIN_MODE_TIMEOUT {
        let delay = Duration::from_millis(spec.timeout_ms as u64);
        match Instant::now().checked_add(delay) {
            Some(deadline) => Some(deadline),
            None => {
                with_tasks(|tasks| dispose_join_tasks(tasks, handles));
                unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_INVALID_TIMEOUT) };
                return TASK_JOIN_READY;
            }
        }
    } else {
        None
    };

    if let Err(status) = with_tasks(|tasks| {
        start_join_tasks(tasks, handles).inspect_err(|_| {
            dispose_join_tasks(tasks, handles);
        })
    }) {
        unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_LIMIT) };
        return if status == TASK_JOIN_LIMIT {
            TASK_JOIN_LIMIT
        } else {
            TASK_JOIN_FAILURE
        };
    }

    let first_request = PollRequest::new(
        unsafe { payload_pointer.add(first_range.0) },
        0,
        first_range.1,
    );
    let second_request = if second_range.1 == 0 {
        PollRequest::internal()
    } else {
        PollRequest::new(
            unsafe { payload_pointer.add(second_range.0) },
            0,
            second_range.1,
        )
    };

    let mut first_done = false;
    let mut second_done = spec.mode == TASK_JOIN_MODE_TIMEOUT;
    let mut cancelled = false;
    let mut timed_out = false;
    let mut terminal_cause = None;
    let mut polls = 0usize;

    while !(first_done && second_done) {
        if polls >= MAX_POLLS_PER_AWAIT {
            with_tasks(|tasks| request_join_cancellation(tasks, handles));
            return TASK_JOIN_FAILURE;
        }
        if !cancelled && with_tasks(|tasks| tasks.cancellation_requested(parent)) == Some(true) {
            cancelled = true;
            terminal_cause.get_or_insert(JoinTerminalCause::Cancelled);
            with_tasks(|tasks| request_join_cancellation(tasks, handles));
        }
        if !timed_out && timeout_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            timed_out = true;
            terminal_cause.get_or_insert(JoinTerminalCause::Timeout);
            with_tasks(|tasks| request_join_cancellation(tasks, handles));
        }
        if !first_done && with_tasks(|tasks| tasks.record(first).is_none()) {
            first_done = true;
            terminal_cause.get_or_insert(JoinTerminalCause::Cancelled);
        }
        if !second_done && with_tasks(|tasks| tasks.record(second).is_none()) {
            second_done = true;
            terminal_cause.get_or_insert(JoinTerminalCause::Cancelled);
        }
        if first_done && second_done {
            break;
        }

        let next = with_tasks(|tasks| {
            let _ = tasks.deliver_due_timers(Instant::now());
            tasks.dequeue_next()
        });
        let Some(next) = next else {
            let mut wait: Option<Duration> = None;
            let now = Instant::now();
            if let Some(deadline) = timeout_deadline
                && !timed_out
            {
                wait = Some(deadline.saturating_duration_since(now));
            }
            for handle in [first, second] {
                if let Some(deadline) = with_tasks(|tasks| tasks.wait_deadline(handle)) {
                    let duration = deadline.saturating_duration_since(now);
                    wait = Some(wait.map_or(duration, |current| current.min(duration)));
                }
            }
            let Some(wait) = wait else {
                with_tasks(|tasks| request_join_cancellation(tasks, handles));
                return TASK_JOIN_FAILURE;
            };
            if !wait.is_zero() {
                std::thread::sleep(wait.min(Duration::from_millis(50)));
            }
            continue;
        };
        polls = polls.saturating_add(1);
        let is_first = next == first && !first_done;
        let is_second = next == second && !second_done;
        let request = if is_first {
            &first_request
        } else if is_second {
            &second_request
        } else {
            &PollRequest::internal()
        };
        let outcome = unsafe { poll_running_with_parent(next, request, false) };
        match outcome {
            PollOutcome::Ready => {
                if is_first {
                    first_done = true;
                } else if is_second {
                    second_done = true;
                }
                if spec.mode == TASK_JOIN_MODE_TRY_JOIN2 {
                    // The Result tag is at the start of the child output.
                    // `first_err_offset` points inside the Err payload.
                    let output_range = if is_first { first_range } else { second_range };
                    let tag =
                        unsafe { ptr::read(payload_pointer.add(output_range.0).cast::<u32>()) };
                    if tag == 0 {
                        if terminal_cause.is_none() {
                            terminal_cause = Some(JoinTerminalCause::ApplicationError);
                            let (source, size) = if is_first {
                                (
                                    first_range.0 + spec.first_err_offset as usize,
                                    spec.first_err_size as usize,
                                )
                            } else {
                                (
                                    second_range.0 + spec.second_err_offset as usize,
                                    spec.second_err_size as usize,
                                )
                            };
                            copy_parent_range(payload_pointer, error_range.0, source, size);
                        }
                        with_tasks(|tasks| {
                            let sibling = if is_first { second } else { first };
                            if tasks.record(sibling).is_some() {
                                let _ = tasks.cancel_task(sibling);
                            }
                        });
                    }
                }
            }
            PollOutcome::Cancelled => {
                if is_first {
                    first_done = true;
                } else if is_second {
                    second_done = true;
                }
                terminal_cause.get_or_insert(JoinTerminalCause::Cancelled);
            }
            PollOutcome::Pending | PollOutcome::Yielded | PollOutcome::Retained(_) => {}
            PollOutcome::Invalid | PollOutcome::Failure | PollOutcome::Terminal => {
                with_tasks(|tasks| request_join_cancellation(tasks, handles));
                return TASK_JOIN_FAILURE;
            }
        }
    }

    if matches!(terminal_cause, Some(JoinTerminalCause::ApplicationError))
        && spec.mode == TASK_JOIN_MODE_TRY_JOIN2
    {
        let inner = result_range.0 + spec.outer_payload_offset as usize;
        write_u32(payload_pointer, result_range.0, 1);
        write_u32(payload_pointer, inner, 0);
        copy_parent_range(
            payload_pointer,
            inner + spec.inner_payload_offset as usize,
            error_range.0,
            error_range.1,
        );
        return TASK_JOIN_READY;
    }
    if matches!(terminal_cause, Some(JoinTerminalCause::Timeout)) {
        unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_TIMEOUT) };
        return TASK_JOIN_TIMEOUT;
    }
    if matches!(terminal_cause, Some(JoinTerminalCause::Cancelled)) {
        unsafe { write_join_error(payload_pointer, &spec, TASK_ERROR_CANCELLED) };
        return TASK_JOIN_CANCELLED;
    }

    match spec.mode {
        TASK_JOIN_MODE_JOIN2 => {
            write_u32(payload_pointer, result_range.0, 1);
            copy_parent_range(
                payload_pointer,
                result_range.0
                    + spec.outer_payload_offset as usize
                    + spec.first_field_offset as usize,
                first_range.0,
                spec.first_field_size as usize,
            );
            copy_parent_range(
                payload_pointer,
                result_range.0
                    + spec.outer_payload_offset as usize
                    + spec.second_field_offset as usize,
                second_range.0,
                spec.second_field_size as usize,
            );
            TASK_JOIN_READY
        }
        TASK_JOIN_MODE_TIMEOUT => {
            write_u32(payload_pointer, result_range.0, 1);
            copy_parent_range(
                payload_pointer,
                result_range.0 + spec.outer_payload_offset as usize,
                first_range.0,
                spec.first_field_size as usize,
            );
            TASK_JOIN_READY
        }
        TASK_JOIN_MODE_TRY_JOIN2 => {
            let inner = result_range.0 + spec.outer_payload_offset as usize;
            write_u32(payload_pointer, result_range.0, 1);
            write_u32(payload_pointer, inner, 1);
            copy_parent_range(
                payload_pointer,
                inner + spec.inner_payload_offset as usize + spec.first_field_offset as usize,
                first_range.0 + spec.first_ok_offset as usize,
                spec.first_ok_size as usize,
            );
            copy_parent_range(
                payload_pointer,
                inner + spec.inner_payload_offset as usize + spec.second_field_offset as usize,
                second_range.0 + spec.second_ok_offset as usize,
                spec.second_ok_size as usize,
            );
            TASK_JOIN_READY
        }
        _ => TASK_JOIN_FAILURE,
    }
}

#[unsafe(no_mangle)]
/// Cancels a task that has not started execution.
pub extern "C" fn scatto_rt_task_cancel(handle: i64) -> i32 {
    with_tasks(|tasks| match tasks.cancel_task(handle) {
        CancelResult::Cancelled => 0,
        CancelResult::Invalid => 1,
        CancelResult::Running => 2,
    })
}

#[cfg(test)]
pub(crate) fn task_state(handle: i64) -> Option<TaskState> {
    with_tasks(|tasks| tasks.record(handle).map(|record| record.state))
}

#[cfg(test)]
pub(crate) fn cancellation_requested(handle: i64) -> Option<bool> {
    with_tasks(|tasks| tasks.cancellation_requested(handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_lock;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
    use std::sync::mpsc;
    use std::thread::ThreadId;
    use std::time::{Duration, Instant};

    struct WorkStealingTestGuard;

    impl Drop for WorkStealingTestGuard {
        fn drop(&mut self) {
            clear_test_work_stealing();
            PARK_GATE.notify();
        }
    }

    struct TestWorkerScope {
        stop: Arc<AtomicBool>,
        start: Option<mpsc::Sender<()>>,
        worker: Option<std::thread::JoinHandle<usize>>,
        tasks: Vec<i64>,
    }

    struct TestWorkerEntry {
        start: Option<mpsc::Sender<()>>,
        worker: Option<std::thread::JoinHandle<usize>>,
    }

    struct TestWorkerGroup {
        stop: Arc<AtomicBool>,
        workers: Vec<TestWorkerEntry>,
        tasks: Vec<i64>,
    }

    impl TestWorkerGroup {
        fn new(stop: Arc<AtomicBool>) -> Self {
            Self {
                stop,
                workers: Vec::new(),
                tasks: Vec::new(),
            }
        }

        fn spawn(&mut self) -> WorkerId {
            let (ready, worker, start) = spawn_test_worker(Arc::clone(&self.stop));
            self.workers.push(TestWorkerEntry {
                start: Some(start),
                worker: Some(worker),
            });
            ready
                .recv_timeout(Duration::from_secs(2))
                .expect("test worker registration deadline")
        }

        fn start_all(&mut self) {
            for entry in &mut self.workers {
                entry
                    .start
                    .take()
                    .expect("test worker start sender")
                    .send(())
                    .expect("start test worker");
            }
        }

        fn stop_and_join(&mut self) -> Vec<usize> {
            for entry in &mut self.workers {
                if let Some(start) = entry.start.take() {
                    let _ = start.send(());
                }
            }
            self.stop.store(true, Ordering::Release);
            PARK_GATE.notify();
            self.workers
                .iter_mut()
                .map(|entry| {
                    entry
                        .worker
                        .take()
                        .expect("test worker join handle")
                        .join()
                        .expect("test worker exits")
                })
                .collect()
        }
    }

    impl Drop for TestWorkerGroup {
        fn drop(&mut self) {
            for entry in &mut self.workers {
                if let Some(start) = entry.start.take() {
                    let _ = start.send(());
                }
            }
            self.stop.store(true, Ordering::Release);
            PARK_GATE.notify();
            for entry in &mut self.workers {
                if let Some(worker) = entry.worker.take() {
                    let _ = worker.join();
                }
            }
            with_tasks(|tasks| {
                for handle in &self.tasks {
                    if tasks.record(*handle).is_some() {
                        let _ = tasks.remove(*handle);
                    }
                }
            });
        }
    }

    impl TestWorkerScope {
        fn new(
            stop: Arc<AtomicBool>,
            start: mpsc::Sender<()>,
            worker: std::thread::JoinHandle<usize>,
        ) -> Self {
            Self {
                stop,
                start: Some(start),
                worker: Some(worker),
                tasks: Vec::new(),
            }
        }

        fn start(&mut self) {
            self.start
                .take()
                .expect("test worker start sender")
                .send(())
                .expect("start helper worker");
        }

        fn stop_and_join(&mut self) -> usize {
            if let Some(start) = self.start.take() {
                let _ = start.send(());
            }
            self.stop.store(true, Ordering::Release);
            PARK_GATE.notify();
            self.worker
                .take()
                .expect("test worker join handle")
                .join()
                .expect("helper worker exits cleanly")
        }
    }

    impl Drop for TestWorkerScope {
        fn drop(&mut self) {
            if let Some(start) = self.start.take() {
                let _ = start.send(());
            }
            if let Some(worker) = self.worker.take() {
                self.stop.store(true, Ordering::Release);
                PARK_GATE.notify();
                let _ = worker.join();
            }
            with_tasks(|tasks| {
                for handle in &self.tasks {
                    if tasks.record(*handle).is_some() {
                        let _ = tasks.remove(*handle);
                    }
                }
            });
        }
    }

    fn wait_for(condition: impl Fn() -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        condition()
    }

    fn run_test_worker_loop(stop: &AtomicBool, done: impl Fn() -> bool) -> usize {
        let internal_request = PollRequest::internal();
        let mut polls = 0usize;
        while !stop.load(Ordering::Acquire) && !done() {
            let _ = scatto_rt_reactor_drain();
            let (next, park_request) = with_tasks(|tasks| {
                if tasks.deliver_due_timers(Instant::now()).is_err() {
                    runtime_failure("scatto runtime: worker-loop timer delivery failed\n");
                }
                match tasks.dequeue_next() {
                    Some(handle) => (Some(handle), None),
                    None => (None, idle_park_request(tasks)),
                }
            });
            if let Some(handle) = next {
                polls = polls.saturating_add(1);
                let _ = unsafe { poll_running(handle, &internal_request) };
            } else if let Some(request) = park_request {
                let _ = park_worker_until_event(request);
            }
        }
        polls
    }

    fn stop_test_worker(stop: &Arc<AtomicBool>, handle: std::thread::JoinHandle<usize>) -> usize {
        stop.store(true, Ordering::Release);
        PARK_GATE.notify();
        handle.join().expect("worker loop")
    }

    #[derive(Default)]
    struct BarrierFixture {
        parties: usize,
        arrived: AtomicUsize,
        polls: AtomicUsize,
        completed: AtomicUsize,
        overlap: AtomicBool,
        timed_out: AtomicBool,
        active_ownership_ok: AtomicBool,
        threads: Mutex<Vec<ThreadId>>,
        workers: Mutex<Vec<WorkerId>>,
    }

    impl BarrierFixture {
        fn new() -> Self {
            Self::with_parties(2)
        }

        fn with_parties(parties: usize) -> Self {
            Self {
                parties,
                active_ownership_ok: AtomicBool::new(true),
                ..Self::default()
            }
        }

        fn arrive(&self) {
            self.polls.fetch_add(1, Ordering::SeqCst);
            let worker = crate::worker::current_worker_id().expect("managed worker");
            let handle = crate::worker::current_task().expect("active task");
            let active_ok = with_tasks(|tasks| {
                tasks
                    .active_stack(worker)
                    .and_then(|stack| stack.last().copied())
                    == Some(handle)
            });
            if !active_ok {
                self.active_ownership_ok.store(false, Ordering::SeqCst);
            }
            self.workers.lock().unwrap().push(worker);
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());

            self.arrived.fetch_add(1, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.arrived.load(Ordering::SeqCst) < self.parties {
                if Instant::now() >= deadline {
                    self.timed_out.store(true, Ordering::SeqCst);
                    return;
                }
                std::hint::spin_loop();
            }
            self.overlap.store(true, Ordering::SeqCst);
            self.completed.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct BarrierPayload {
        fixture: *const BarrierFixture,
    }

    unsafe extern "C" fn barrier_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live barrier fixture into
        // this task's aligned payload for the duration of the test.
        let payload = unsafe { &*frame.cast::<BarrierPayload>() };
        let fixture = unsafe { &*payload.fixture };
        fixture.arrive();
        TASK_STATUS_READY
    }

    struct CountPoll {
        polls: AtomicUsize,
        workers: Mutex<Vec<WorkerId>>,
    }

    struct ContendedTaskPoll {
        barrier: *const BarrierFixture,
        polls: AtomicUsize,
        worker: Mutex<Option<WorkerId>>,
    }

    struct ContendedTaskPayload {
        fixture: *const ContendedTaskPoll,
    }

    struct CountPayload {
        fixture: *const CountPoll,
    }

    unsafe extern "C" fn count_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live count fixture into
        // this task's aligned payload for the duration of the test.
        let payload = unsafe { &*frame.cast::<CountPayload>() };
        let fixture = unsafe { &*payload.fixture };
        fixture.polls.fetch_add(1, Ordering::SeqCst);
        fixture
            .workers
            .lock()
            .unwrap()
            .push(crate::worker::current_worker_id().expect("managed worker"));
        TASK_STATUS_READY
    }

    unsafe extern "C" fn contended_task_poll(frame: *mut u8) -> i32 {
        // SAFETY: the test keeps each boxed fixture alive until both worker
        // threads have joined, and the barrier fixture outlives every task.
        let payload = unsafe { &*frame.cast::<ContendedTaskPayload>() };
        let fixture = unsafe { &*payload.fixture };
        let worker = crate::worker::current_worker_id().expect("managed worker");
        fixture.polls.fetch_add(1, Ordering::SeqCst);
        *fixture.worker.lock().unwrap() = Some(worker);
        // SAFETY: the pointer was created from the live barrier box owned by
        // this test and remains valid through the worker join.
        unsafe { &*fixture.barrier }.arrive();
        TASK_STATUS_READY
    }

    struct TimerFixture {
        polls: AtomicUsize,
        started: Mutex<Option<Instant>>,
        completed_after: Mutex<Option<Duration>>,
    }

    struct TimerPayload {
        fixture: *const TimerFixture,
    }

    unsafe extern "C" fn timer_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live timer fixture into
        // this task's aligned payload for the duration of the test.
        let payload = unsafe { &*frame.cast::<TimerPayload>() };
        let fixture = unsafe { &*payload.fixture };
        if fixture.polls.fetch_add(1, Ordering::SeqCst) == 0 {
            *fixture.started.lock().unwrap() = Some(Instant::now());
            assert_eq!(
                arm_current_timer(Duration::from_millis(30)),
                TimerResult::Armed
            );
            return TASK_STATUS_PENDING;
        }
        let started = fixture.started.lock().unwrap().expect("timer start");
        *fixture.completed_after.lock().unwrap() = Some(started.elapsed());
        TASK_STATUS_READY
    }

    unsafe extern "C" fn long_timer_poll(_frame: *mut u8) -> i32 {
        assert_eq!(
            arm_current_timer(Duration::from_secs(30)),
            TimerResult::Armed
        );
        TASK_STATUS_PENDING
    }

    struct CancelFixture {
        started: AtomicBool,
        completed: AtomicBool,
        checkpoint_result: std::sync::atomic::AtomicI32,
    }

    struct CancelPayload {
        fixture: *const CancelFixture,
    }

    unsafe extern "C" fn cancellable_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live cancellation fixture
        // into this task's aligned payload for the duration of the test.
        let payload = unsafe { &*frame.cast::<CancelPayload>() };
        let fixture = unsafe { &*payload.fixture };
        fixture.started.store(true, Ordering::SeqCst);
        loop {
            match scatto_rt_task_checkpoint() {
                TASK_CHECKPOINT_CONTINUE => std::hint::spin_loop(),
                TASK_CHECKPOINT_YIELD => return TASK_STATUS_YIELD,
                TASK_CHECKPOINT_CANCELLED => {
                    fixture
                        .checkpoint_result
                        .store(TASK_CHECKPOINT_CANCELLED, Ordering::SeqCst);
                    fixture.completed.store(true, Ordering::SeqCst);
                    return TASK_STATUS_CANCELLED;
                }
                other => {
                    fixture.checkpoint_result.store(other, Ordering::SeqCst);
                    fixture.completed.store(true, Ordering::SeqCst);
                    return TASK_STATUS_FAILURE;
                }
            }
        }
    }

    struct GcFixture {
        started: AtomicBool,
        completed: AtomicBool,
        entered_epoch: std::sync::atomic::AtomicU64,
        observed_epoch: std::sync::atomic::AtomicU64,
    }

    struct GcPayload {
        fixture: *const GcFixture,
    }

    unsafe extern "C" fn gc_waiting_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live GC fixture into this
        // task's aligned payload for the duration of the test.
        let payload = unsafe { &*frame.cast::<GcPayload>() };
        let fixture = unsafe { &*payload.fixture };
        let entered = crate::current_gc_epoch();
        fixture.entered_epoch.store(entered, Ordering::SeqCst);
        fixture.started.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(2);
        while crate::current_gc_epoch() == entered {
            if Instant::now() >= deadline {
                return TASK_STATUS_FAILURE;
            }
            crate::worker::observe_gc_epoch();
            std::hint::spin_loop();
        }
        fixture
            .observed_epoch
            .store(crate::current_gc_epoch(), Ordering::SeqCst);
        fixture.completed.store(true, Ordering::SeqCst);
        TASK_STATUS_READY
    }

    struct BatchBenchCounter {
        polls: AtomicUsize,
        main_worker: WorkerId,
        helper_worker: Option<WorkerId>,
        main_seen: AtomicBool,
        helper_seen: AtomicBool,
    }

    struct BatchBenchPayload {
        counter: *const BatchBenchCounter,
    }

    unsafe extern "C" fn benchmark_batch_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the pointer to a live benchmark counter into
        // this task's aligned payload; the counter outlives every worker join.
        let payload = unsafe { &*frame.cast::<BatchBenchPayload>() };
        let counter = unsafe { &*payload.counter };
        counter.polls.fetch_add(1, Ordering::SeqCst);
        let worker = crate::worker::current_worker_id().expect("benchmark managed worker");
        if worker == counter.main_worker {
            counter.main_seen.store(true, Ordering::SeqCst);
        }
        if counter.helper_worker == Some(worker) {
            counter.helper_seen.store(true, Ordering::SeqCst);
        }
        TASK_STATUS_READY
    }

    #[derive(Clone, Copy)]
    enum MixedKind {
        Timer,
        Cpu,
        Cancelled,
    }

    struct MixedBenchFixture {
        timer_polls: Mutex<Vec<usize>>,
        timer_started: Mutex<Vec<Option<Instant>>>,
        timer_latency_ns: Mutex<Vec<u64>>,
        timers_completed: AtomicUsize,
        cpu_remaining: AtomicUsize,
        cpu_completed: AtomicUsize,
        cpu_polls: AtomicUsize,
        cancel_handle: AtomicI64,
        cancel_result: AtomicI32,
        cancel_started: AtomicBool,
        cancel_completed: AtomicBool,
        cancel_requested_at: Mutex<Option<Instant>>,
        cancel_latency_ns: Mutex<Option<u64>>,
    }

    struct MixedPayload {
        fixture: *const MixedBenchFixture,
        kind: MixedKind,
        index: usize,
    }

    unsafe extern "C" fn mixed_bench_poll(frame: *mut u8) -> i32 {
        // SAFETY: task_new copied the complete mixed-workload payload into a
        // live aligned task allocation; its fixture outlives every poll.
        let payload = unsafe { &*frame.cast::<MixedPayload>() };
        let fixture = unsafe { &*payload.fixture };
        match payload.kind {
            MixedKind::Timer => {
                let poll = {
                    let mut polls = fixture.timer_polls.lock().unwrap();
                    let poll = polls[payload.index];
                    polls[payload.index] = poll.saturating_add(1);
                    poll
                };
                if poll == 0 {
                    fixture.timer_started.lock().unwrap()[payload.index] = Some(Instant::now());
                    assert_eq!(
                        arm_current_timer(Duration::from_millis(25)),
                        TimerResult::Armed
                    );
                    return TASK_STATUS_PENDING;
                }
                let started =
                    fixture.timer_started.lock().unwrap()[payload.index].expect("timer start");
                fixture.timer_latency_ns.lock().unwrap()[payload.index] =
                    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
                fixture.timers_completed.fetch_add(1, Ordering::SeqCst);
                if payload.index == 0 {
                    *fixture.cancel_requested_at.lock().unwrap() = Some(Instant::now());
                    let status =
                        scatto_rt_task_cancel(fixture.cancel_handle.load(Ordering::SeqCst));
                    fixture.cancel_result.store(status, Ordering::SeqCst);
                    if status == 0 {
                        fixture.cancel_completed.store(true, Ordering::SeqCst);
                    }
                }
                TASK_STATUS_READY
            }
            MixedKind::Cpu => {
                fixture.cpu_polls.fetch_add(1, Ordering::SeqCst);
                for _ in 0..128 {
                    if fixture
                        .cpu_remaining
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                            remaining.checked_sub(1)
                        })
                        .is_err()
                    {
                        fixture.cpu_completed.fetch_add(1, Ordering::SeqCst);
                        return TASK_STATUS_READY;
                    }
                    match scatto_rt_task_checkpoint() {
                        TASK_CHECKPOINT_CONTINUE => {}
                        TASK_CHECKPOINT_YIELD => return TASK_STATUS_YIELD,
                        TASK_CHECKPOINT_CANCELLED => return TASK_STATUS_CANCELLED,
                        _ => return TASK_STATUS_FAILURE,
                    }
                }
                TASK_STATUS_YIELD
            }
            MixedKind::Cancelled => {
                fixture.cancel_started.store(true, Ordering::SeqCst);
                loop {
                    match scatto_rt_task_checkpoint() {
                        TASK_CHECKPOINT_CONTINUE => std::hint::spin_loop(),
                        TASK_CHECKPOINT_YIELD => return TASK_STATUS_YIELD,
                        TASK_CHECKPOINT_CANCELLED => {
                            let requested = fixture.cancel_requested_at.lock().unwrap();
                            if let Some(requested) = *requested {
                                *fixture.cancel_latency_ns.lock().unwrap() = Some(
                                    u64::try_from(requested.elapsed().as_nanos())
                                        .unwrap_or(u64::MAX),
                                );
                            }
                            fixture.cancel_completed.store(true, Ordering::SeqCst);
                            return TASK_STATUS_CANCELLED;
                        }
                        _ => return TASK_STATUS_FAILURE,
                    }
                }
            }
        }
    }

    fn new_pointer_task(poll: usize, fixture: *const u8) -> i64 {
        let payload = fixture as usize;
        let bytes = payload.to_ne_bytes();
        // SAFETY: the byte slice is valid for this call and task_new copies it
        // before returning; zero root metadata covers a non-managed pointer.
        let handle = unsafe {
            scatto_rt_task_new(
                poll,
                bytes.as_ptr(),
                bytes.len(),
                std::mem::align_of::<usize>(),
                0,
            )
        };
        assert_ne!(handle, 0);
        handle
    }

    fn new_mixed_task(fixture: *const MixedBenchFixture, kind: MixedKind, index: usize) -> i64 {
        let payload = MixedPayload {
            fixture,
            kind,
            index,
        };
        let payload_bytes = unsafe {
            // SAFETY: MixedPayload is plain data and the returned byte slice
            // covers exactly the initialized bytes of this stack value.
            std::slice::from_raw_parts(
                (&payload as *const MixedPayload).cast::<u8>(),
                std::mem::size_of::<MixedPayload>(),
            )
        };
        // SAFETY: the payload bytes and alignment describe MixedPayload, and
        // zero root metadata covers the raw fixture pointer it contains.
        let handle = unsafe {
            scatto_rt_task_new(
                mixed_bench_poll as *const () as usize,
                payload_bytes.as_ptr(),
                payload_bytes.len(),
                std::mem::align_of::<MixedPayload>(),
                0,
            )
        };
        assert_ne!(handle, 0);
        handle
    }

    fn percentile(values: &mut [u64], percentile: usize) -> u64 {
        values.sort_unstable();
        let index = values.len().saturating_sub(1).saturating_mul(percentile) / 100;
        values[index]
    }

    fn spawn_test_worker(
        stop: Arc<AtomicBool>,
    ) -> (
        mpsc::Receiver<WorkerId>,
        std::thread::JoinHandle<usize>,
        mpsc::Sender<()>,
    ) {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (start_tx, start_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let worker = crate::worker::begin_test_worker_thread().expect("helper worker");
            ready_tx.send(worker.id()).expect("report helper worker");
            start_rx.recv().expect("start helper worker");
            run_test_worker_loop(&stop, || false)
        });
        (ready_rx, handle, start_tx)
    }

    static RUNNING_HANDLE: AtomicI64 = AtomicI64::new(0);
    static BUDGET_YIELDS: AtomicUsize = AtomicUsize::new(0);
    static CHECKPOINT_CANCEL_REQUEST: AtomicI32 = AtomicI32::new(-1);
    static CHECKPOINT_CANCEL_RESULT: AtomicI32 = AtomicI32::new(-1);
    static CHECKPOINT_DEADLINE_POLLS: AtomicUsize = AtomicUsize::new(0);
    static CHECKPOINT_DEADLINE_RESULT: AtomicI32 = AtomicI32::new(-1);
    static IDLE_WAKE_POLLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn pending_until_external_wake(payload: *mut u8) -> i32 {
        let poll = IDLE_WAKE_POLLS.fetch_add(1, Ordering::AcqRel) + 1;
        if poll == 1 {
            return TASK_STATUS_PENDING;
        }
        // SAFETY: the test task owns an eight-byte result slot.
        unsafe { std::ptr::write_unaligned(payload.cast::<i64>(), 42) };
        TASK_STATUS_READY
    }

    #[test]
    fn idle_reactor_wait_polls_once_and_resumes_once_on_external_wake() {
        let _guard = test_lock();
        IDLE_WAKE_POLLS.store(0, Ordering::Release);
        let payload = 0u64.to_ne_bytes();
        let handle = unsafe {
            task_new_with_context(
                pending_until_external_wake as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                std::mem::align_of::<i64>(),
                0,
                None,
                true,
            )
        };
        assert_ne!(handle, 0);
        let generation =
            with_tasks(|tasks| tasks.record(handle).expect("external-wake task").generation);
        let wake = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(scatto_rt_reactor_post(handle, generation, 0), 0);
        });
        let mut output = [0u8; 8];
        let status = unsafe { scatto_rt_task_await(handle, output.as_mut_ptr(), 0, output.len()) };
        wake.join().unwrap();
        assert_eq!(status, 0);
        assert_eq!(i64::from_ne_bytes(output), 42);
        assert_eq!(IDLE_WAKE_POLLS.load(Ordering::Acquire), 2);
    }

    #[repr(C)]
    struct TestRootDescriptor {
        magic: u32,
        version: u16,
        kind: u16,
        size: u32,
        align: u32,
        tag_offset: u32,
        field_count: u32,
        fields_offset: u32,
        variant_count: u32,
        variants_offset: u32,
        blob_size: u32,
        reserved: [u8; 8],
    }

    #[repr(C)]
    struct TestFieldRecord {
        offset: u32,
        reserved: u32,
        nested_offset: u32,
        reserved_tail: u32,
    }

    #[repr(C)]
    struct TestRootBlob {
        root: TestRootDescriptor,
        fields: [TestFieldRecord; 2],
        pointer: TestRootDescriptor,
        scalar: TestRootDescriptor,
    }

    const fn descriptor(kind: u16, size: u32, align: u32) -> TestRootDescriptor {
        TestRootDescriptor {
            magic: crate::ROOT_DESCRIPTOR_MAGIC,
            version: crate::ROOT_DESCRIPTOR_VERSION,
            kind,
            size,
            align,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 176,
            reserved: [0; 8],
        }
    }

    static MANAGED_ROOT: TestRootBlob = TestRootBlob {
        root: TestRootDescriptor {
            field_count: 2,
            fields_offset: 48,
            ..descriptor(crate::ROOT_KIND_STRUCT, 16, 8)
        },
        fields: [
            TestFieldRecord {
                offset: 0,
                reserved: 0,
                nested_offset: 80,
                reserved_tail: 0,
            },
            TestFieldRecord {
                offset: 8,
                reserved: 0,
                nested_offset: 128,
                reserved_tail: 0,
            },
        ],
        pointer: descriptor(crate::ROOT_KIND_POINTER, 8, 8),
        scalar: descriptor(crate::ROOT_KIND_SCALAR, 8, 8),
    };

    static AWAIT_PARENT_ROOT: TestRootBlob = TestRootBlob {
        root: TestRootDescriptor {
            field_count: 2,
            fields_offset: 48,
            ..descriptor(crate::ROOT_KIND_STRUCT, 16, 8)
        },
        fields: [
            TestFieldRecord {
                offset: 0,
                reserved: 0,
                nested_offset: 128,
                reserved_tail: 0,
            },
            TestFieldRecord {
                offset: 8,
                reserved: 0,
                nested_offset: 128,
                reserved_tail: 0,
            },
        ],
        pointer: descriptor(crate::ROOT_KIND_POINTER, 8, 8),
        scalar: descriptor(crate::ROOT_KIND_SCALAR, 8, 8),
    };

    static AWAIT_CHILD: AtomicI64 = AtomicI64::new(0);

    fn insert_queue_task(table: &mut TaskTable) -> i64 {
        let payload =
            AlignedPayload::copy_from(ptr::null(), 0, 8).expect("empty test task payload");
        table
            .insert(TaskRecord {
                generation: 1,
                state: TaskState::New,
                dispatch_owner: None,
                poll: 1,
                payload,
                payload_size: 0,
                payload_align: 8,
                root_descriptor: 0,
                result_binding: None,
                queued: false,
                notified: false,
                cancel_requested: false,
                waiter: None,
                waiting_on: None,
                await_destination: None,
                timer: None,
                deadline: None,
                poll_count: 0,
                reactor_status: None,
                native_context: None,
                awaiting_external: false,
                http_server_context: None,
                owned_http_sessions: Vec::new(),
                owned_http_streams: Vec::new(),
                owned_sqlite_connections: Vec::new(),
            })
            .expect("test task slot")
    }

    fn insert_value_task(table: &mut TaskTable, value: i64) -> i64 {
        let bytes = value.to_ne_bytes();
        let payload =
            AlignedPayload::copy_from(bytes.as_ptr(), bytes.len(), 8).expect("test value payload");
        table
            .insert(TaskRecord {
                generation: 1,
                state: TaskState::New,
                dispatch_owner: None,
                poll: 1,
                payload,
                payload_size: bytes.len(),
                payload_align: 8,
                root_descriptor: 0,
                result_binding: None,
                queued: false,
                notified: false,
                cancel_requested: false,
                waiter: None,
                waiting_on: None,
                await_destination: None,
                timer: None,
                deadline: None,
                poll_count: 0,
                reactor_status: None,
                native_context: None,
                awaiting_external: false,
                http_server_context: None,
                owned_http_sessions: Vec::new(),
                owned_http_streams: Vec::new(),
                owned_sqlite_connections: Vec::new(),
            })
            .expect("test value task slot")
    }

    fn insert_frame_task(table: &mut TaskTable, state: u32, value: i64) -> i64 {
        let mut bytes = [0_u8; 24];
        bytes[..8].copy_from_slice(&value.to_ne_bytes());
        bytes[16..20].copy_from_slice(&state.to_ne_bytes());
        let payload =
            AlignedPayload::copy_from(bytes.as_ptr(), bytes.len(), 8).expect("test frame payload");
        table
            .insert(TaskRecord {
                generation: 1,
                state: TaskState::New,
                dispatch_owner: None,
                poll: 1,
                payload,
                payload_size: bytes.len(),
                payload_align: 8,
                root_descriptor: 0,
                result_binding: None,
                queued: false,
                notified: false,
                cancel_requested: false,
                waiter: None,
                waiting_on: None,
                await_destination: None,
                timer: None,
                deadline: None,
                poll_count: 0,
                reactor_status: None,
                native_context: None,
                awaiting_external: false,
                http_server_context: None,
                owned_http_sessions: Vec::new(),
                owned_http_streams: Vec::new(),
                owned_sqlite_connections: Vec::new(),
            })
            .expect("test frame task slot")
    }

    fn insert_running_sqlite_owner(table: &mut TaskTable) -> i64 {
        let task = insert_queue_task(table);
        table.record_mut(task).expect("test task").state = TaskState::Running;
        assert!(table.push_active(1, task));
        task
    }

    #[test]
    fn sqlite_connection_close_atomically_removes_the_task_owned_handle() {
        let mut table = TaskTable::with_queue_capacity(8);
        let task = insert_running_sqlite_owner(&mut table);
        assert!(table.register_sqlite_connection(task, 0x1000_0001, sqlite_cleanup_stub));
        assert!(!table.register_sqlite_connection(task, 0x1000_0001, sqlite_cleanup_stub));
        assert!(!table.take_sqlite_connection(task, 0x1000_0002));

        assert!(table.take_sqlite_connection(task, 0x1000_0001));
        assert!(!table.take_sqlite_connection(task, 0x1000_0001));
        assert!(
            table
                .record(task)
                .expect("test task remains live")
                .owned_sqlite_connections
                .is_empty()
        );
    }

    #[test]
    fn sqlite_connections_are_queued_once_on_completion_and_task_removal() {
        let mut table = TaskTable::with_queue_capacity(8);
        let task = insert_running_sqlite_owner(&mut table);
        assert!(table.register_sqlite_connection(task, 0x2000_0001, sqlite_cleanup_stub));

        table.queue_sqlite_connection_cleanup(task);
        table.queue_sqlite_connection_cleanup(task);
        assert_eq!(
            table
                .pending_sqlite_connection_cleanups
                .iter()
                .map(|(handle, _)| *handle)
                .collect::<Vec<_>>(),
            vec![0x2000_0001]
        );

        let mut removal_table = TaskTable::with_queue_capacity(8);
        let task = insert_running_sqlite_owner(&mut removal_table);
        assert!(removal_table.register_sqlite_connection(task, 0x3000_0001, sqlite_cleanup_stub));
        assert!(removal_table.pop_active(1, task));
        removal_table.record_mut(task).expect("test task").state = TaskState::Waiting;
        assert!(removal_table.remove(task).is_some());
        assert!(removal_table.remove(task).is_none());
        assert_eq!(
            removal_table
                .pending_sqlite_connection_cleanups
                .iter()
                .map(|(handle, _)| *handle)
                .collect::<Vec<_>>(),
            vec![0x3000_0001]
        );
    }

    #[test]
    fn sqlite_connection_cleanup_runs_once_after_the_task_table_unlocks() {
        static CLEANUP_CALLS: AtomicUsize = AtomicUsize::new(0);

        fn cleanup(handle: u64) {
            assert_eq!(handle, 0x4000_0001);
            assert!(
                TASKS.try_lock().is_ok(),
                "native SQLite cleanup must run after releasing the task-table lock"
            );
            CLEANUP_CALLS.fetch_add(1, Ordering::SeqCst);
        }

        let _guard = test_lock();
        CLEANUP_CALLS.store(0, Ordering::SeqCst);
        with_tasks(|tasks| {
            let handle = insert_queue_task(tasks);
            let worker = tasks.current_worker;
            tasks.record_mut(handle).expect("test task").state = TaskState::Running;
            assert!(tasks.push_active(worker, handle));
            assert!(tasks.register_sqlite_connection(handle, 0x4000_0001, cleanup));
            assert!(tasks.pop_active(worker, handle));
            tasks.record_mut(handle).expect("test task").state = TaskState::Waiting;
            assert!(tasks.remove(handle).is_some());
            assert!(tasks.remove(handle).is_none());
        });
        assert_eq!(CLEANUP_CALLS.load(Ordering::SeqCst), 1);
    }

    fn sqlite_cleanup_stub(_: u64) {}

    #[test]
    fn reactor_completion_is_generation_checked() {
        let mut table = TaskTable::with_queue_capacity(8);
        let handle = insert_queue_task(&mut table);
        let generation = (handle as u64 >> 32) as u32;
        assert_eq!(generation, 1);

        // A stale generation is discarded without recording the status.
        assert_eq!(
            table.apply_reactor_completion(handle, generation.wrapping_add(1), 7),
            CompletionOutcome::Stale
        );
        assert_eq!(table.record_mut(handle).unwrap().reactor_status, None);

        // A matching generation records the status and wakes the task.
        table.record_mut(handle).unwrap().state = TaskState::Running;
        assert_eq!(
            table.apply_reactor_completion(handle, generation, 7),
            CompletionOutcome::Applied
        );
        let record = table.record_mut(handle).unwrap();
        assert_eq!(record.reactor_status, Some(7));
        assert!(record.notified);

        // A terminal task is never settled twice.
        table.record_mut(handle).unwrap().state = TaskState::Complete;
        assert_eq!(
            table.apply_reactor_completion(handle, generation, 8),
            CompletionOutcome::AlreadyTerminal
        );
        assert_eq!(table.record_mut(handle).unwrap().reactor_status, Some(7));

        // An unknown handle is rejected.
        assert_eq!(
            table.apply_reactor_completion(0, generation, 8),
            CompletionOutcome::InvalidHandle
        );
    }

    #[test]
    fn reactor_completion_is_retained_until_runnable_capacity_opens() {
        let mut table = TaskTable::with_queue_capacity(1);
        let waiting = insert_queue_task(&mut table);
        let queued = insert_queue_task(&mut table);
        let generation = (waiting as u64 >> 32) as u32;
        table.record_mut(waiting).unwrap().state = TaskState::Waiting;
        assert_eq!(table.enqueue_first(queued), ScheduleResult::Enqueued);

        table.deferred_reactor_completions.push_back(Completion {
            handle: waiting,
            generation,
            status: 7,
        });
        assert_eq!(table.drain_deferred_reactor_completions(), 0);
        assert_eq!(table.deferred_reactor_completions.len(), 1);
        assert_eq!(table.record(waiting).unwrap().state, TaskState::Waiting);
        assert_eq!(table.record(waiting).unwrap().reactor_status, None);

        assert_eq!(table.dequeue_next(), Some(queued));
        assert_eq!(table.drain_deferred_reactor_completions(), 1);
        assert!(table.deferred_reactor_completions.is_empty());
        assert_eq!(table.record(waiting).unwrap().state, TaskState::Runnable);
        assert_eq!(table.record(waiting).unwrap().reactor_status, Some(7));
    }

    fn insert_await_chain(depth: usize) -> (TaskTable, Vec<i64>) {
        let mut table = TaskTable::with_queue_capacity(1);
        let mut handles = Vec::with_capacity(depth);
        for _ in 0..depth {
            handles.push(insert_queue_task(&mut table));
        }
        for pair in handles.windows(2) {
            table.record_mut(pair[0]).expect("parent").await_destination = Some(AwaitDestination {
                child: pair[1],
                offset: 0,
                size: 0,
            });
        }
        (table, handles)
    }

    fn dispatch_task(handle: i64) {
        assert_eq!(
            with_tasks(|tasks| tasks.enqueue_first(handle)),
            ScheduleResult::Enqueued
        );
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
    }

    fn publish_current_wake() {
        let handle = crate::worker::current_task().expect("poll callback task context");
        assert_eq!(
            with_tasks(|tasks| tasks.publish_wake(handle)),
            ScheduleResult::Coalesced
        );
    }

    unsafe extern "C" fn leaves_pending_twice(frame: *mut u8) -> i32 {
        let polls = unsafe { &*(frame as *const AtomicUsize) };
        if polls.fetch_add(1, Ordering::SeqCst) < 2 {
            publish_current_wake();
            TASK_STATUS_PENDING
        } else {
            unsafe {
                ptr::write_unaligned(
                    frame.add(std::mem::size_of::<AtomicUsize>()) as *mut i64,
                    77,
                )
            };
            TASK_STATUS_READY
        }
    }

    unsafe extern "C" fn leaves_pending_without_wake(_frame: *mut u8) -> i32 {
        TASK_STATUS_PENDING
    }

    unsafe extern "C" fn arms_timer_then_ready(frame: *mut u8) -> i32 {
        let polls = unsafe { &*(frame as *const AtomicUsize) };
        if polls.fetch_add(1, Ordering::SeqCst) == 0 {
            assert_eq!(
                arm_current_timer(Duration::from_millis(20)),
                TimerResult::Armed
            );
            TASK_STATUS_PENDING
        } else {
            unsafe {
                ptr::write_unaligned(
                    frame.add(std::mem::size_of::<AtomicUsize>()) as *mut i64,
                    88,
                )
            };
            TASK_STATUS_READY
        }
    }

    static YIELD_POLLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn yields_twice_then_ready(frame: *mut u8) -> i32 {
        let poll = YIELD_POLLS.fetch_add(1, Ordering::SeqCst);
        if poll < 2 {
            return TASK_STATUS_YIELD;
        }
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 77);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn charges_full_budget_then_ready(frame: *mut u8) -> i32 {
        assert_eq!(
            crate::worker::budget_remaining_units(),
            crate::worker::WORK_UNITS_PER_DISPATCH
        );
        assert!(crate::worker::charge_work(128));
        if BUDGET_YIELDS.load(Ordering::SeqCst) == 0 {
            BUDGET_YIELDS.fetch_add(1, Ordering::SeqCst);
            return TASK_STATUS_YIELD;
        }
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 91);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn charges_then_self_wakes_then_ready(frame: *mut u8) -> i32 {
        assert!(!crate::worker::charge_work(5));
        publish_current_wake();
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 92);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn wakes_then_ready(frame: *mut u8) -> i32 {
        publish_current_wake();
        unsafe {
            ptr::write_unaligned(frame.add(8) as *mut i64, 99);
        }
        TASK_STATUS_READY
    }

    fn poll_address() -> usize {
        leaves_pending_twice as *const () as usize
    }

    unsafe extern "C" fn awaits_nested_task(frame: *mut u8) -> i32 {
        let child = unsafe { ptr::read_unaligned(frame as *const i64) };
        let mut value = 0_i64;
        let status = unsafe {
            scatto_rt_task_await(
                child,
                &mut value as *mut i64 as *mut u8,
                8,
                std::mem::size_of::<i64>(),
            )
        };
        if status != 0 {
            return 3;
        }
        unsafe {
            ptr::write_unaligned(frame.add(8) as *mut i64, value + 1);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn completes_with_forty_two(frame: *mut u8) -> i32 {
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 42);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn awaits_child_into(frame: *mut u8) -> i32 {
        let child = AWAIT_CHILD.load(Ordering::SeqCst);
        let status = scatto_rt_task_await_into(child, 8, std::mem::size_of::<i64>());
        if status == TASK_STATUS_PENDING {
            return TASK_STATUS_PENDING;
        }
        if status != TASK_STATUS_READY {
            return TASK_STATUS_FAILURE;
        }
        let value = unsafe { ptr::read_unaligned(frame.add(8) as *const i64) };
        unsafe {
            ptr::write_unaligned(frame as *mut i64, value);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn awaits_child_into_invalid_destination(_frame: *mut u8) -> i32 {
        let child = AWAIT_CHILD.load(Ordering::SeqCst);
        if scatto_rt_task_await_into(child, 16, std::mem::size_of::<i64>()) == TASK_STATUS_FAILURE {
            TASK_STATUS_FAILURE
        } else {
            9
        }
    }

    unsafe extern "C" fn cancels_self_while_running(frame: *mut u8) -> i32 {
        let handle = RUNNING_HANDLE.load(Ordering::SeqCst);
        let status = scatto_rt_task_cancel(handle);
        let state = task_state(handle);
        unsafe {
            ptr::write_unaligned(frame.add(8) as *mut i64, i64::from(status));
        }
        if status == 2 && state == Some(TaskState::Running) {
            TASK_STATUS_READY
        } else {
            9
        }
    }

    unsafe extern "C" fn cancels_self_at_checkpoint(_frame: *mut u8) -> i32 {
        let handle = crate::worker::current_task().expect("current task");
        let request = scatto_rt_task_cancel(handle);
        let result = scatto_rt_task_checkpoint();
        CHECKPOINT_CANCEL_REQUEST.store(request, Ordering::SeqCst);
        CHECKPOINT_CANCEL_RESULT.store(result, Ordering::SeqCst);
        if request == 2 && result == TASK_CHECKPOINT_CANCELLED {
            TASK_STATUS_CANCELLED
        } else {
            9
        }
    }

    unsafe extern "C" fn arms_deadline_then_pending(_frame: *mut u8) -> i32 {
        if CHECKPOINT_DEADLINE_POLLS.fetch_add(1, Ordering::SeqCst) == 0 {
            assert_eq!(
                set_current_deadline(Duration::from_millis(20)),
                TimerResult::Armed
            );
            let handle = crate::worker::current_task().expect("current task");
            assert_eq!(task_state(handle), Some(TaskState::Running));
            assert_eq!(cancellation_requested(handle), Some(false));
            TASK_STATUS_PENDING
        } else {
            let result = scatto_rt_task_checkpoint();
            CHECKPOINT_DEADLINE_RESULT.store(result, Ordering::SeqCst);
            if result == TASK_CHECKPOINT_CANCELLED {
                TASK_STATUS_CANCELLED
            } else {
                TASK_STATUS_FAILURE
            }
        }
    }

    unsafe extern "C" fn arms_deadline_then_ready(frame: *mut u8) -> i32 {
        assert_eq!(
            set_current_deadline(Duration::from_millis(20)),
            TimerResult::Armed
        );
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 77);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn roots_managed_capture(frame: *mut u8) -> i32 {
        crate::scatto_rt_gc_collect();
        let value = unsafe { ptr::read_unaligned(frame as *const usize) };
        if crate::object_bytes(value) != b"rooted" {
            return 3;
        }
        unsafe {
            ptr::write_unaligned(frame.add(8) as *mut usize, value);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn fails_polling(_frame: *mut u8) -> i32 {
        9
    }

    unsafe extern "C" fn benchmark_ready(frame: *mut u8) -> i32 {
        unsafe {
            ptr::write_unaligned(frame as *mut i64, 7);
        }
        TASK_STATUS_READY
    }

    unsafe extern "C" fn benchmark_pending_then_ready(frame: *mut u8) -> i32 {
        let polls = unsafe { &*(frame as *const AtomicUsize) };
        if polls.fetch_add(1, Ordering::SeqCst) == 0 {
            publish_current_wake();
            TASK_STATUS_PENDING
        } else {
            unsafe {
                ptr::write_unaligned(frame.add(std::mem::size_of::<usize>()) as *mut i64, 7);
            }
            TASK_STATUS_READY
        }
    }

    #[test]
    fn lazy_task_polls_pending_then_completes_and_copies_result() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_ne!(handle, 0);
        assert_eq!(task_state(handle), Some(TaskState::New));
        let mut output = 0_i64;
        let status = unsafe {
            scatto_rt_task_await(
                handle,
                &mut output as *mut i64 as *mut u8,
                std::mem::size_of::<AtomicUsize>(),
                std::mem::size_of::<i64>(),
            )
        };
        assert_eq!(status, 0);
        assert_eq!(output, 77);
        assert_eq!(task_state(handle), None);
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    std::mem::size_of::<AtomicUsize>(),
                    8,
                )
            },
            1
        );
    }

    #[test]
    fn await_into_parks_the_parent_and_resumes_with_an_exact_frame_result() {
        let _guard = test_lock();
        let child_payload = [0_u8; 8];
        let child = unsafe {
            scatto_rt_task_new(
                completes_with_forty_two as *const () as usize,
                child_payload.as_ptr(),
                child_payload.len(),
                8,
                0,
            )
        };
        assert_ne!(child, 0);
        AWAIT_CHILD.store(child, Ordering::SeqCst);

        let mut parent_payload = [0_u8; 16];
        parent_payload[..8].copy_from_slice(&child.to_ne_bytes());
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_child_into as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                &AWAIT_PARENT_ROOT as *const TestRootBlob as usize,
            )
        };
        assert_ne!(parent, 0);

        let mut output = 0_i64;
        let status = unsafe {
            scatto_rt_task_await(
                parent,
                &mut output as *mut i64 as *mut u8,
                0,
                std::mem::size_of::<i64>(),
            )
        };
        assert_eq!(status, 0);
        assert_eq!(output, 42);
        assert_eq!(task_state(parent), None);
        assert_eq!(task_state(child), None);
        AWAIT_CHILD.store(0, Ordering::SeqCst);
    }

    #[test]
    fn await_into_requires_an_active_parent() {
        let _guard = test_lock();
        assert_eq!(scatto_rt_task_await_into(1, 0, 0), TASK_STATUS_FAILURE);
    }

    #[test]
    fn await_into_rejects_a_destination_outside_the_frame_descriptor() {
        let _guard = test_lock();
        AWAIT_CHILD.store(0, Ordering::SeqCst);
        let parent_payload = [0_u8; 16];
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_child_into_invalid_destination as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                &AWAIT_PARENT_ROOT as *const TestRootBlob as usize,
            )
        };
        assert_ne!(parent, 0);
        let mut output = 0_i64;
        let status = unsafe {
            scatto_rt_task_await(
                parent,
                &mut output as *mut i64 as *mut u8,
                0,
                std::mem::size_of::<i64>(),
            )
        };
        assert_eq!(status, TASK_STATUS_FAILURE);
        assert_eq!(task_state(parent), None);
    }

    #[test]
    fn pending_timer_wakes_task_without_an_external_wake() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle = unsafe {
            scatto_rt_task_new(
                arms_timer_then_ready as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);
        let mut output = 0_i64;
        let started = Instant::now();
        let status = unsafe {
            scatto_rt_task_await(
                handle,
                &mut output as *mut i64 as *mut u8,
                8,
                std::mem::size_of::<i64>(),
            )
        };

        assert_eq!(status, 0);
        assert_eq!(output, 88);
        assert!(
            started.elapsed() >= Duration::from_millis(10),
            "reactor returned before the deadline"
        );
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn queued_dispatch_retries_only_after_a_wake() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();
        let request = PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset, 8);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(task_state(handle), Some(TaskState::Runnable));
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Invalid
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Ready
        ));
        assert_eq!(output, 77);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn pending_without_a_wake_fails_instead_of_busy_repolling() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle = unsafe {
            scatto_rt_task_new(
                leaves_pending_without_wake as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        let mut output = 0_i64;

        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            3
        );
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn yield_requeues_the_same_task_until_it_completes() {
        let _guard = test_lock();
        YIELD_POLLS.store(0, Ordering::SeqCst);
        let payload = [0_u8; 8];
        let handle = unsafe {
            scatto_rt_task_new(
                yields_twice_then_ready as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);
        let mut output = 0_i64;

        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 77);
        assert_eq!(YIELD_POLLS.load(Ordering::SeqCst), 3);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn worker_budget_128_units_requests_one_yield_and_new_dispatch_resets() {
        let _guard = test_lock();
        BUDGET_YIELDS.store(0, Ordering::SeqCst);
        let payload = [0_u8; 8];
        let handle = unsafe {
            scatto_rt_task_new(
                charges_full_budget_then_ready as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        let mut output = 0_i64;

        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 91);
        assert_eq!(BUDGET_YIELDS.load(Ordering::SeqCst), 1);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn task_checkpoint_charges_one_unit_and_requests_yield_at_the_budget() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle = unsafe {
            scatto_rt_task_new(
                completes_with_forty_two as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);
        dispatch_task(handle);
        crate::worker::begin_dispatch(handle);
        for _ in 0..crate::worker::WORK_UNITS_PER_DISPATCH - 1 {
            assert_eq!(scatto_rt_task_checkpoint(), 0);
        }
        assert_eq!(scatto_rt_task_checkpoint(), 1);
        assert!(crate::worker::leave_task(handle));
        with_tasks(|tasks| {
            tasks.remove(handle);
        });
    }

    #[test]
    fn worker_budget_new_dispatch_resets_units_and_self_wake_does_not() {
        let _guard = test_lock();
        let first_payload = [0_u8; 8];
        let first = unsafe {
            scatto_rt_task_new(
                charges_then_self_wakes_then_ready as *const () as usize,
                first_payload.as_ptr(),
                first_payload.len(),
                8,
                0,
            )
        };
        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    first,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(crate::worker::budget_remaining_units(), 123);

        let second_payload = [0_u8; 8];
        let second = unsafe {
            scatto_rt_task_new(
                benchmark_ready as *const () as usize,
                second_payload.as_ptr(),
                second_payload.len(),
                8,
                0,
            )
        };
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    second,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(
            crate::worker::budget_remaining_units(),
            crate::worker::WORK_UNITS_PER_DISPATCH
        );
    }

    #[test]
    fn yield_requeues_one_task_and_preserves_waiter_and_terminal_state() {
        let _guard = test_lock();
        YIELD_POLLS.store(0, Ordering::SeqCst);
        let child_payload = [0_u8; 8];
        let child = unsafe {
            scatto_rt_task_new(
                yields_twice_then_ready as *const () as usize,
                child_payload.as_ptr(),
                child_payload.len(),
                8,
                0,
            )
        };
        AWAIT_CHILD.store(child, Ordering::SeqCst);

        let mut parent_payload = [0_u8; 16];
        parent_payload[..8].copy_from_slice(&child.to_ne_bytes());
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_child_into as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                &AWAIT_PARENT_ROOT as *const TestRootBlob as usize,
            )
        };
        let mut output = 0_i64;
        let request = PollRequest::new(
            &mut output as *mut i64 as *mut u8,
            0,
            std::mem::size_of::<i64>(),
        );

        dispatch_task(parent);
        assert!(matches!(
            unsafe { poll_running(parent, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(child));
        assert!(matches!(
            unsafe { poll_running(child, &PollRequest::internal()) },
            PollOutcome::Yielded
        ));
        with_tasks(|tasks| {
            assert_eq!(
                tasks.record(child).map(|record| record.state),
                Some(TaskState::Runnable)
            );
            assert_eq!(
                tasks.record(child).and_then(|record| record.waiter),
                Some(parent)
            );
            assert_eq!(
                tasks.record(parent).map(|record| record.state),
                Some(TaskState::Waiting)
            );
            assert_eq!(
                tasks.record(parent).and_then(|record| record.waiting_on),
                Some(child)
            );
        });

        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(child));
        assert!(matches!(
            unsafe { poll_running(child, &PollRequest::internal()) },
            PollOutcome::Yielded
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(child));
        assert!(matches!(
            unsafe { poll_running(child, &PollRequest::internal()) },
            PollOutcome::Retained(_)
        ));
        with_tasks(|tasks| {
            assert_eq!(
                tasks.record(child).map(|record| record.state),
                Some(TaskState::Complete)
            );
            assert_eq!(tasks.record(child).and_then(|record| record.waiter), None);
            assert_eq!(
                tasks.record(parent).map(|record| record.state),
                Some(TaskState::Runnable)
            );
            assert_eq!(
                tasks.record(parent).and_then(|record| record.waiting_on),
                None
            );
        });

        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(parent));
        assert!(matches!(
            unsafe { poll_running(parent, &request) },
            PollOutcome::Ready
        ));
        assert_eq!(output, 77);
        assert_eq!(task_state(parent), None);
        assert_eq!(task_state(child), None);
        AWAIT_CHILD.store(0, Ordering::SeqCst);
    }

    #[test]
    fn budget_failure_does_not_mark_a_task_cancelled_or_complete() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(1);
        let running = insert_queue_task(&mut table);
        let queued = insert_queue_task(&mut table);

        assert_eq!(table.enqueue_first(running), ScheduleResult::Enqueued);
        assert_eq!(table.dequeue_next(), Some(running));
        assert_eq!(table.enqueue_first(queued), ScheduleResult::Enqueued);
        assert_eq!(table.requeue_yield(running), ScheduleResult::QueueFull);

        let record = table.record(running).expect("running task remains live");
        assert_eq!(record.state, TaskState::Running);
        assert!(!record.queued);
    }

    #[test]
    fn ready_discards_a_wake_racing_with_completion() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle = unsafe {
            scatto_rt_task_new(
                wakes_then_ready as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        let mut output = 0_i64;

        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 99);
        assert_eq!(task_state(handle), None);
        with_tasks(|tasks| assert!(tasks.runnable.is_empty()));
    }

    #[test]
    fn resumed_poll_rejects_changed_result_range() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();
        let request = PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset, 8);
        let changed_request =
            PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset + 1, 8);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &changed_request) },
            PollOutcome::Failure
        ));
        assert_eq!(output, 0);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn resumed_poll_rejects_an_out_of_bounds_result_range() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();
        let request = PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset, 8);
        let out_of_bounds =
            PollRequest::new(&mut output as *mut i64 as *mut u8, payload.len() - 7, 8);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &out_of_bounds) },
            PollOutcome::Failure
        ));
        assert_eq!(output, 0);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn resumed_poll_rejects_a_different_output_pointer() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut first_output = 0_i64;
        let mut second_output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();
        let first_request =
            PollRequest::new(&mut first_output as *mut i64 as *mut u8, result_offset, 8);
        let second_request =
            PollRequest::new(&mut second_output as *mut i64 as *mut u8, result_offset, 8);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &first_request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &second_request) },
            PollOutcome::Failure
        ));
        assert_eq!(first_output, 0);
        assert_eq!(second_output, 0);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn resumed_poll_requires_the_original_request_object() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();
        let request = PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset, 8);
        let recreated = PollRequest::new(&mut output as *mut i64 as *mut u8, result_offset, 8);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(handle));
        assert!(matches!(
            unsafe { poll_running(handle, &recreated) },
            PollOutcome::Failure
        ));
        assert_eq!(output, 0);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn runnable_queue_is_fifo_and_coalesces_repeated_schedules() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let first = insert_queue_task(&mut table);
        let second = insert_queue_task(&mut table);

        assert_eq!(table.enqueue_first(first), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(second), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(first), ScheduleResult::InvalidState);
        assert_eq!(table.publish_wake(first), ScheduleResult::Coalesced);
        assert_eq!(table.runnable.len(), 2);
        assert_eq!(table.queue_high_water, 2);

        assert_eq!(table.dequeue_next(), Some(first));
        let first_record = table.record(first).expect("first task");
        assert_eq!(first_record.state, TaskState::Running);
        assert!(!first_record.queued);
        assert_eq!(first_record.poll_count, 1);

        assert_eq!(table.dequeue_next(), Some(second));
        assert_eq!(table.dequeue_next(), None);
    }

    #[test]
    fn task_table_uses_local_work_first_and_injector_fallback() {
        let _guard = test_lock();
        let mut table = TaskTable::with_work_stealing(2);
        let first = insert_queue_task(&mut table);
        let second = insert_queue_task(&mut table);
        let third = insert_queue_task(&mut table);

        assert_eq!(table.enqueue_first(first), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(second), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(third), ScheduleResult::Enqueued);
        assert_eq!(table.publish_wake(first), ScheduleResult::Coalesced);
        assert_eq!(table.runnable_len(), 3);
        assert_eq!(table.queue_high_water, 3);

        assert_eq!(table.dequeue_next(), Some(second));
        assert_eq!(table.dequeue_next(), Some(first));
        assert_eq!(table.dequeue_next(), Some(third));
        assert_eq!(table.dequeue_next(), None);
        assert_eq!(table.runnable_len(), 0);
    }

    #[test]
    fn task_table_work_stealing_mode_preserves_total_capacity() {
        let _guard = test_lock();
        let mut table = TaskTable::with_work_stealing(1);
        let first = insert_queue_task(&mut table);
        let second = insert_queue_task(&mut table);
        let third = insert_queue_task(&mut table);

        assert_eq!(table.enqueue_first(first), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(second), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(third), ScheduleResult::QueueFull);
        assert_eq!(table.runnable_len(), 2);
        assert_eq!(table.dequeue_next(), Some(first));
        assert_eq!(table.dequeue_next(), Some(second));
        assert_eq!(table.dequeue_next(), None);
    }

    #[test]
    fn worker_unregistration_transfers_runnable_ownership_but_rejects_active_frames() {
        let _guard = test_lock();
        let mut table = TaskTable::with_work_stealing(2);
        let active = insert_queue_task(&mut table);
        let runnable = insert_queue_task(&mut table);
        table.record_mut(active).expect("active task").state = TaskState::Running;
        table
            .record_mut(active)
            .expect("active task")
            .dispatch_owner = Some(1);
        table.insert_active_for_test(1, active);
        assert!(!table.unregister_worker(1));
        assert!(
            table
                .stealing
                .as_ref()
                .expect("work-stealing queues")
                .contains_worker(1)
        );

        table.active.clear();
        table.record_mut(active).expect("active task").state = TaskState::Complete;
        table
            .record_mut(active)
            .expect("active task")
            .dispatch_owner = None;
        assert_eq!(table.enqueue_first(runnable), ScheduleResult::Enqueued);
        assert!(table.unregister_worker(1));
        assert_eq!(table.runnable_len(), 1);
        assert!(table.record(runnable).expect("runnable task").queued);

        table.current_worker = 2;
        table.ensure_worker_queue(2);
        assert_eq!(table.dequeue_next(), Some(runnable));
        assert_eq!(table.dequeue_next(), None);
    }

    #[test]
    fn worker_unregistration_saturation_keeps_all_ownership_unchanged() {
        let _guard = test_lock();
        let mut table = TaskTable::with_work_stealing(1);
        table.current_worker = 1;
        let departing = insert_queue_task(&mut table);
        let injector = insert_queue_task(&mut table);
        assert_eq!(table.enqueue_first(departing), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(injector), ScheduleResult::Enqueued);

        assert!(!table.unregister_worker(1));
        let queues = table.stealing.as_ref().expect("work-stealing queues");
        assert!(queues.contains_worker(1));
        assert_eq!(
            queues
                .local_handles(1)
                .unwrap()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![departing]
        );
        assert_eq!(queues.total_len(), 2);
        for handle in [departing, injector] {
            let record = table.record(handle).expect("task record");
            assert_eq!(record.state, TaskState::Runnable);
            assert!(record.queued);
            assert_eq!(record.dispatch_owner, None);
        }
    }

    #[test]
    fn test_worker_os_thread_exit_transfers_queued_tasks() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let (ready_tx, ready_rx) = mpsc::channel();
        let (start_tx, start_rx) = mpsc::channel();
        let (task_tx, task_rx) = mpsc::channel();
        let helper = std::thread::spawn(move || {
            let _worker = crate::worker::begin_test_worker_thread().expect("helper worker");
            let worker_id = crate::worker::current_worker_id().expect("helper identity");
            ready_tx.send(worker_id).expect("report helper worker");
            start_rx.recv().expect("start helper worker");
            let task = with_tasks(|tasks| {
                let task = insert_queue_task(tasks);
                assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued);
                task
            });
            task_tx.send(task).expect("report queued task");
        });
        let helper_worker = ready_rx.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 2)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start_tx.send(()).expect("start helper worker");
        let task = task_rx.recv().expect("helper task");
        helper.join().expect("helper exits cleanly");

        with_tasks(|tasks| {
            assert!(
                !tasks
                    .stealing
                    .as_ref()
                    .expect("work-stealing queues")
                    .contains_worker(helper_worker)
            );
            assert_eq!(tasks.dequeue_next(), Some(task));
            assert_eq!(tasks.dequeue_next(), None, "task has one queue owner");
            let record = tasks.record(task).expect("transferred task");
            assert_eq!(record.state, TaskState::Running);
            assert!(!record.queued);
            assert_eq!(record.dispatch_owner, Some(main_worker));
            let record = tasks.record_mut(task).expect("task cleanup");
            record.state = TaskState::Complete;
            record.dispatch_owner = None;
            assert!(tasks.remove(task).is_some());
        });
    }

    #[test]
    fn one_worker_completes_two_independent_barrier_equivalent_tasks() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let first = Box::new(CountPoll {
            polls: AtomicUsize::new(0),
            workers: Mutex::new(Vec::new()),
        });
        let second = Box::new(CountPoll {
            polls: AtomicUsize::new(0),
            workers: Mutex::new(Vec::new()),
        });
        let first_handle = new_pointer_task(
            count_poll as *const () as usize,
            (&*first as *const CountPoll).cast(),
        );
        let second_handle = new_pointer_task(
            count_poll as *const () as usize,
            (&*second as *const CountPoll).cast(),
        );
        with_tasks(|tasks| {
            assert_eq!(tasks.enqueue_first(first_handle), ScheduleResult::Enqueued);
            assert_eq!(tasks.enqueue_first(second_handle), ScheduleResult::Enqueued);
        });

        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(2);
        let worker_polls = run_test_worker_loop(&stop, || {
            (first.polls.load(Ordering::Acquire) == 1
                && second.polls.load(Ordering::Acquire) == 1
                && with_tasks(|tasks| tasks.live == 0))
                || Instant::now() >= deadline
        });
        let completed = with_tasks(|tasks| {
            tasks.live == 0 && tasks.active.is_empty() && tasks.runnable_is_empty()
        });
        if !completed {
            with_tasks(|tasks| {
                for handle in [first_handle, second_handle] {
                    if tasks.record(handle).is_some() {
                        let _ = tasks.remove(handle);
                    }
                }
            });
        }

        assert!(
            completed,
            "single worker did not retire both tasks before deadline"
        );
        assert_eq!(worker_polls, 2);
        assert_eq!(first.polls.load(Ordering::SeqCst), 1);
        assert_eq!(second.polls.load(Ordering::SeqCst), 1);
        assert_eq!(first.workers.lock().unwrap().as_slice(), &[main_worker]);
        assert_eq!(second.workers.lock().unwrap().as_slice(), &[main_worker]);
        assert_eq!(task_state(first_handle), None);
        assert_eq!(task_state(second_handle), None);
        assert!(with_tasks(|tasks| {
            tasks.live == 0 && tasks.active.is_empty() && tasks.runnable_is_empty()
        }));
    }

    #[test]
    fn two_os_workers_execute_managed_tasks_concurrently_with_exact_ownership() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 8)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;

        let fixture = Box::new(BarrierFixture::new());
        let first = new_pointer_task(
            barrier_poll as *const () as usize,
            (&*fixture as *const BarrierFixture).cast(),
        );
        let second = new_pointer_task(
            barrier_poll as *const () as usize,
            (&*fixture as *const BarrierFixture).cast(),
        );
        with_tasks(|tasks| {
            assert_eq!(tasks.enqueue_first(first), ScheduleResult::Enqueued);
            assert_eq!(tasks.enqueue_first(second), ScheduleResult::Enqueued);
        });
        start.send(()).expect("start helper worker");

        let main_polls =
            run_test_worker_loop(&stop, || fixture.completed.load(Ordering::Acquire) == 2);
        let helper_polls = stop_test_worker(&stop, helper);
        let workers = fixture.workers.lock().unwrap().clone();
        let threads = fixture.threads.lock().unwrap().clone();

        assert!(fixture.overlap.load(Ordering::SeqCst));
        assert!(!fixture.timed_out.load(Ordering::SeqCst));
        assert!(fixture.active_ownership_ok.load(Ordering::SeqCst));
        assert_eq!(fixture.polls.load(Ordering::SeqCst), 2);
        assert_eq!(fixture.completed.load(Ordering::SeqCst), 2);
        assert_eq!(workers.len(), 2);
        assert_ne!(workers[0], workers[1]);
        assert_eq!(threads.len(), 2);
        assert_ne!(threads[0], threads[1]);
        assert!(main_polls + helper_polls >= 2);
        assert_eq!(task_state(first), None);
        assert_eq!(task_state(second), None);
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn four_os_workers_execute_independent_managed_tasks_at_a_barrier() {
        const REPETITIONS: usize = 20;
        const PARTIES: usize = 4;

        let _guard = test_lock();
        let _worker_limit = crate::worker::raise_test_managed_worker_limit(PARTIES);
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");

        for repetition in 0..REPETITIONS {
            let _scheduler = WorkStealingTestGuard;
            let fixture = Box::new(BarrierFixture::with_parties(PARTIES));
            let stop = Arc::new(AtomicBool::new(false));
            let mut helpers = TestWorkerGroup::new(Arc::clone(&stop));
            let helper_workers = (0..PARTIES - 1)
                .map(|_| helpers.spawn())
                .collect::<Vec<_>>();
            let mut workers = Vec::with_capacity(PARTIES);
            workers.push(main_worker);
            workers.extend(helper_workers.iter().copied());
            workers.sort_unstable();
            workers.dedup();
            assert_eq!(workers.len(), PARTIES, "worker IDs must be unique");
            install_test_work_stealing(&workers, PARTIES)
                .expect("install four-worker test scheduler");

            let mut handles = Vec::with_capacity(PARTIES);
            for _ in 0..PARTIES {
                let handle = new_pointer_task(
                    barrier_poll as *const () as usize,
                    (&*fixture as *const BarrierFixture).cast(),
                );
                helpers.tasks.push(handle);
                handles.push(handle);
            }
            with_tasks(|tasks| {
                for handle in &handles {
                    assert_eq!(tasks.enqueue_first(*handle), ScheduleResult::Enqueued);
                }
            });
            helpers.start_all();

            let deadline = Instant::now() + Duration::from_secs(3);
            let main_polls = run_test_worker_loop(&stop, || {
                fixture.completed.load(Ordering::Acquire) == PARTIES || Instant::now() >= deadline
            });
            let completed = fixture.completed.load(Ordering::Acquire) == PARTIES;
            let helper_polls = helpers.stop_and_join();
            let observed_workers = fixture.workers.lock().unwrap().clone();
            let observed_threads = fixture.threads.lock().unwrap().clone();

            assert!(completed, "barrier timed out on repetition {repetition}");
            assert!(!fixture.timed_out.load(Ordering::SeqCst));
            assert!(fixture.overlap.load(Ordering::SeqCst));
            assert!(fixture.active_ownership_ok.load(Ordering::SeqCst));
            assert_eq!(fixture.polls.load(Ordering::SeqCst), PARTIES);
            assert_eq!(fixture.completed.load(Ordering::SeqCst), PARTIES);
            assert_eq!(observed_workers.len(), PARTIES);
            assert_eq!(observed_threads.len(), PARTIES);
            let mut unique_workers = observed_workers.clone();
            unique_workers.sort_unstable();
            unique_workers.dedup();
            assert_eq!(unique_workers, workers);
            for first in 0..observed_threads.len() {
                for second in first + 1..observed_threads.len() {
                    assert_ne!(observed_threads[first], observed_threads[second]);
                }
            }
            assert_eq!(main_polls + helper_polls.iter().sum::<usize>(), PARTIES);
            for handle in handles {
                assert_eq!(task_state(handle), None);
            }
            assert!(with_tasks(|tasks| {
                tasks.live == 0 && tasks.active.is_empty() && tasks.runnable_is_empty()
            }));
            drop(_scheduler);
        }
    }

    #[test]
    fn two_os_workers_contend_for_one_local_stock_without_duplicate_polls() {
        const TASK_COUNT: usize = 96;

        let _guard = test_lock();
        let _scheduler = WorkStealingTestGuard;
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let barrier = Box::new(BarrierFixture::new());
        let fixtures = (0..TASK_COUNT)
            .map(|_| {
                Box::new(ContendedTaskPoll {
                    barrier: (&*barrier) as *const BarrierFixture,
                    polls: AtomicUsize::new(0),
                    worker: Mutex::new(None),
                })
            })
            .collect::<Vec<_>>();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let mut helper_scope = TestWorkerScope::new(Arc::clone(&stop), start, helper);
        let helper_worker = ready
            .recv_timeout(Duration::from_secs(1))
            .expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], TASK_COUNT)
            .expect("install work-stealing queues");

        helper_scope.start();
        assert!(
            wait_for(|| PARK_GATE.parked_waiters() > 0, Duration::from_secs(1)),
            "helper worker did not park before the stock was enqueued"
        );

        let mut handles = Vec::with_capacity(TASK_COUNT);
        for fixture in &fixtures {
            let handle = new_pointer_task(
                contended_task_poll as *const () as usize,
                (&**fixture as *const ContendedTaskPoll).cast(),
            );
            helper_scope.tasks.push(handle);
            handles.push(handle);
        }

        with_tasks(|tasks| {
            for handle in &handles {
                assert_eq!(tasks.enqueue_first(*handle), ScheduleResult::Enqueued);
            }
            let queues = tasks.stealing.as_ref().expect("work-stealing queues");
            assert_eq!(
                queues
                    .lengths(main_worker)
                    .expect("main worker queues")
                    .local,
                TASK_COUNT,
                "the complete stock must begin in the main worker's local deque"
            );
            assert_eq!(
                queues
                    .lengths(main_worker)
                    .expect("main worker queues")
                    .injector,
                0,
                "the injector must be empty before either worker starts polling"
            );
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let timed_out = AtomicBool::new(false);
        let main_polls = run_test_worker_loop(&stop, || {
            if fixtures
                .iter()
                .all(|fixture| fixture.polls.load(Ordering::Acquire) == 1)
            {
                return true;
            }
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Release);
                return true;
            }
            false
        });
        let helper_polls = helper_scope.stop_and_join();

        assert!(
            !timed_out.load(Ordering::Acquire),
            "worker contention timed out"
        );
        assert!(!barrier.timed_out.load(Ordering::SeqCst));
        assert!(barrier.overlap.load(Ordering::SeqCst));
        assert!(barrier.active_ownership_ok.load(Ordering::SeqCst));
        assert_eq!(barrier.completed.load(Ordering::SeqCst), TASK_COUNT);
        assert_eq!(main_polls + helper_polls, TASK_COUNT);

        let mut main_worker_polls = 0;
        let mut helper_worker_polls = 0;
        for (handle, fixture) in handles.iter().zip(&fixtures) {
            assert_eq!(fixture.polls.load(Ordering::SeqCst), 1, "{handle}");
            let worker = fixture
                .worker
                .lock()
                .unwrap()
                .expect("task poll records its worker");
            assert!(worker == main_worker || worker == helper_worker);
            if worker == main_worker {
                main_worker_polls += 1;
            } else {
                helper_worker_polls += 1;
            }
            assert_eq!(task_state(*handle), None, "task handle must be retired");
        }

        assert!(main_worker_polls > 0);
        assert!(
            helper_worker_polls > 0,
            "all initial tasks were main-local with an empty injector, so a helper-owned task proves a real steal"
        );
        let workers = barrier.workers.lock().unwrap();
        assert_eq!(workers.len(), TASK_COUNT);
        assert!(workers.contains(&main_worker));
        assert!(workers.contains(&helper_worker));
        let threads = barrier.threads.lock().unwrap();
        assert_eq!(threads.len(), TASK_COUNT);
        assert_ne!(threads[0], threads[1]);

        with_tasks(|tasks| {
            assert_eq!(tasks.live, 0);
            assert!(tasks.runnable_is_empty(), "all scheduler queues must drain");
            assert!(tasks.active.is_empty());
            let queues = tasks.stealing.as_ref().expect("work-stealing queues");
            assert_eq!(queues.lengths(main_worker).unwrap().local, 0);
            assert!(!queues.contains_worker(helper_worker));
            assert_eq!(queues.total_len(), 0);
        });
    }

    #[test]
    fn an_idle_worker_park_is_woken_without_losing_the_enqueue() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 64)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start.send(()).expect("start helper worker");
        assert!(
            wait_for(|| PARK_GATE.parked_waiters() > 0, Duration::from_secs(1)),
            "helper worker did not enter the predicate park"
        );

        let fixture = Box::new(CountPoll {
            polls: AtomicUsize::new(0),
            workers: Mutex::new(Vec::new()),
        });
        let task = new_pointer_task(
            count_poll as *const () as usize,
            (&*fixture as *const CountPoll).cast(),
        );
        with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
        assert!(wait_for(
            || fixture.polls.load(Ordering::Acquire) == 1,
            Duration::from_secs(2)
        ));
        let _ = stop_test_worker(&stop, helper);

        assert_eq!(fixture.polls.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.workers.lock().unwrap().as_slice(), &[helper_worker]);
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn parked_worker_repeatedly_steals_each_single_admission() {
        const CYCLES: usize = 100;

        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let _scheduler = WorkStealingTestGuard;
        let mut fixture: Option<Box<CountPoll>>;
        let stop = Arc::new(AtomicBool::new(false));
        let mut helper_scope = TestWorkerGroup::new(Arc::clone(&stop));
        let helper_worker = helper_scope.spawn();
        install_test_work_stealing(&[main_worker, helper_worker], 4)
            .expect("install single-admission work-stealing scheduler");
        helper_scope.start_all();

        let mut previous_handle = None;
        for cycle in 0..CYCLES {
            let parked_deadline = Instant::now() + Duration::from_secs(2);
            while PARK_GATE.parked_waiters() != 1 && Instant::now() < parked_deadline {
                std::thread::yield_now();
            }
            assert_eq!(
                PARK_GATE.parked_waiters(),
                1,
                "helper must be parked before admission cycle {cycle}"
            );
            assert!(with_tasks(|tasks| {
                let queues = tasks.stealing.as_ref().expect("work-stealing queues");
                tasks.live == 0
                    && tasks.active.is_empty()
                    && tasks.runnable_is_empty()
                    && queues.total_len() == 0
                    && queues.lengths(main_worker).unwrap().local == 0
                    && queues.lengths(main_worker).unwrap().injector == 0
                    && queues.lengths(helper_worker).unwrap().local == 0
            }));

            fixture = Some(Box::new(CountPoll {
                polls: AtomicUsize::new(0),
                workers: Mutex::new(Vec::new()),
            }));
            let current_fixture = fixture.as_ref().expect("current task fixture");
            let handle = new_pointer_task(
                count_poll as *const () as usize,
                (&**current_fixture as *const CountPoll).cast(),
            );
            helper_scope.tasks.push(handle);
            if let Some(previous_handle) = previous_handle {
                assert_ne!(
                    handle, previous_handle,
                    "task handle must be generation-distinct"
                );
            }

            with_tasks(|tasks| {
                assert_eq!(tasks.enqueue_first(handle), ScheduleResult::Enqueued);
                let queues = tasks.stealing.as_ref().expect("work-stealing queues");
                assert_eq!(queues.lengths(main_worker).unwrap().local, 1);
                assert_eq!(queues.lengths(main_worker).unwrap().injector, 0);
                assert_eq!(queues.lengths(helper_worker).unwrap().local, 0);
            });

            let drain_deadline = Instant::now() + Duration::from_secs(2);
            let mut drained_and_parked = false;
            while Instant::now() < drain_deadline {
                let retired = task_state(handle).is_none();
                if current_fixture.polls.load(Ordering::Acquire) == 1
                    && retired
                    && PARK_GATE.parked_waiters() == 1
                {
                    drained_and_parked = true;
                    break;
                }
                std::thread::yield_now();
            }
            assert!(
                drained_and_parked,
                "helper did not poll, retire, and park for cycle {cycle}"
            );
            assert_eq!(current_fixture.polls.load(Ordering::SeqCst), 1);
            assert_eq!(
                current_fixture.workers.lock().unwrap().as_slice(),
                &[helper_worker],
                "admitted local task must be stolen by the parked helper"
            );
            with_tasks(|tasks| {
                assert_eq!(tasks.live, 0);
                assert!(tasks.active.is_empty());
                assert!(tasks.runnable_is_empty());
                let queues = tasks.stealing.as_ref().expect("work-stealing queues");
                assert_eq!(queues.total_len(), 0);
                assert_eq!(queues.lengths(main_worker).unwrap().local, 0);
                assert_eq!(queues.lengths(main_worker).unwrap().injector, 0);
                assert_eq!(queues.lengths(helper_worker).unwrap().local, 0);
            });
            assert_eq!(PARK_GATE.parked_waiters(), 1);

            helper_scope.tasks.clear();
            previous_handle = Some(handle);
            drop(fixture.take().expect("retired task fixture"));
        }

        let helper_polls = helper_scope.stop_and_join();
        assert_eq!(helper_polls.as_slice(), &[CYCLES]);
        assert_eq!(crate::worker::registered_worker_count(), 1);
    }

    #[test]
    fn enqueue_after_idle_snapshot_wakes_without_fallback_delay() {
        let _guard = test_lock();
        let request = with_tasks(|tasks| {
            assert!(tasks.runnable_is_empty());
            idle_park_request(tasks).expect("idle park request")
        });
        with_tasks(|tasks| tasks.push_runnable(123));

        assert_eq!(park_worker_until_event(request), ParkOutcome::Woke);
        with_tasks(|tasks| tasks.remove_queued(123));
    }

    #[test]
    fn idle_park_refuses_snapshot_when_gc_is_already_requested() {
        let _guard = test_lock();
        let tasks = TASKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(tasks.runnable_is_empty());
        crate::worker::set_gc_stop_requested_for_test(true);
        let request = idle_park_request(&tasks);
        crate::worker::set_gc_stop_requested_for_test(false);
        assert!(request.is_none());
    }

    #[test]
    fn seeded_worker_park_wake_cycles_dispatch_each_task_exactly_once() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 64)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start.send(()).expect("start helper worker");

        let mut fixtures = Vec::with_capacity(100);
        let mut handles = Vec::with_capacity(100);
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..100 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let fixture = Box::new(CountPoll {
                polls: AtomicUsize::new(0),
                workers: Mutex::new(Vec::new()),
            });
            let task = new_pointer_task(
                count_poll as *const () as usize,
                (&*fixture as *const CountPoll).cast(),
            );
            with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
            handles.push(task);
            fixtures.push(fixture);
            if seed & 1 == 0 {
                std::thread::yield_now();
            }
        }

        assert!(wait_for(
            || fixtures
                .iter()
                .all(|fixture| fixture.polls.load(Ordering::Acquire) == 1),
            Duration::from_secs(5)
        ));
        let _ = stop_test_worker(&stop, helper);

        for (fixture, handle) in fixtures.iter().zip(handles) {
            assert_eq!(fixture.polls.load(Ordering::SeqCst), 1);
            assert_eq!(fixture.workers.lock().unwrap().as_slice(), &[helper_worker]);
            assert_eq!(task_state(handle), None);
        }
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn time_sleep_is_lazy_and_resumes_after_its_monotonic_deadline() {
        let _guard = test_lock();
        let task = scatto_rt_time_sleep(50);
        assert_ne!(task, 0, "sleep task admission");
        let (state, has_timer, timer_count) = with_tasks(|tasks| {
            let record = tasks.record(task).expect("new sleep task");
            (record.state, record.timer.is_some(), tasks.timers.len())
        });
        assert_eq!(state, TaskState::New);
        assert!(!has_timer, "constructing sleep must not arm its timer");
        assert_eq!(timer_count, 0);

        // If the timer were armed by construction, this delay would expire it
        // before the task is first polled.
        std::thread::sleep(Duration::from_millis(60));
        let await_started = Instant::now();
        let mut output = [0u8; 8];
        // SAFETY: `output` is writable for the exact eight-byte native result
        // layout copied from the sleep task's payload.
        let status = unsafe { scatto_rt_task_await(task, output.as_mut_ptr(), 0, output.len()) };

        assert_eq!(status, TASK_STATUS_READY);
        assert!(
            await_started.elapsed() >= Duration::from_millis(35),
            "sleep deadline must start on first poll"
        );
        assert_eq!(
            u32::from_ne_bytes(output[0..4].try_into().unwrap()),
            TASK_RESULT_OK
        );
        assert_eq!(u32::from_ne_bytes(output[4..8].try_into().unwrap()), 0);
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));
    }

    #[test]
    fn time_sleep_zero_is_immediate_and_invalid_delays_are_typed_errors() {
        let _guard = test_lock();

        let zero = scatto_rt_time_sleep(0);
        assert_ne!(zero, 0);
        let mut output = [0u8; 8];
        // SAFETY: `output` is writable for the exact native sleep result size.
        let status = unsafe { scatto_rt_task_await(zero, output.as_mut_ptr(), 0, output.len()) };
        assert_eq!(status, TASK_STATUS_READY);
        assert_eq!(
            u32::from_ne_bytes(output[0..4].try_into().unwrap()),
            TASK_RESULT_OK
        );
        assert_eq!(u32::from_ne_bytes(output[4..8].try_into().unwrap()), 0);
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));

        let task = scatto_rt_time_sleep(-1);
        assert_ne!(task, 0, "invalid delay is still a lazy task value");
        // SAFETY: `output` is writable for the exact native sleep result size.
        let status = unsafe { scatto_rt_task_await(task, output.as_mut_ptr(), 0, output.len()) };
        assert_eq!(status, TASK_STATUS_READY);
        assert_eq!(
            u32::from_ne_bytes(output[0..4].try_into().unwrap()),
            TASK_RESULT_ERR
        );
        assert_eq!(
            u32::from_ne_bytes(output[4..8].try_into().unwrap()),
            TASK_ERROR_INVALID_TIMEOUT
        );
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));
    }

    #[test]
    fn time_sleep_rearms_at_the_same_deadline_after_an_early_wake() {
        let now = Instant::now();
        let expected = now + Duration::from_millis(100);
        let mut payload = TimeSleepPayload::new(100);
        let arm = |deadline| {
            assert_eq!(deadline, expected);
            TimerResult::Armed
        };

        assert_eq!(poll_time_sleep(&mut payload, now, arm), TASK_STATUS_PENDING);
        let early = now + Duration::from_millis(40);
        assert_eq!(
            poll_time_sleep(&mut payload, early, arm),
            TASK_STATUS_PENDING
        );
        let status = poll_time_sleep(&mut payload, expected, |_| panic!("already expired"));
        assert_eq!(status, TASK_STATUS_READY);
        assert_eq!(payload.result_tag, TASK_RESULT_OK);
    }

    #[test]
    fn time_sleep_largest_delay_uses_the_hosts_monotonic_range() {
        let now = Instant::now();
        let mut payload = TimeSleepPayload::new(i64::MAX);
        match now.checked_add(Duration::from_millis(i64::MAX as u64)) {
            Some(expected) => {
                let status = poll_time_sleep(&mut payload, now, |deadline| {
                    assert_eq!(deadline, expected);
                    TimerResult::Armed
                });
                assert_eq!(status, TASK_STATUS_PENDING);
            }
            None => {
                let status = poll_time_sleep(&mut payload, now, |_| panic!("overflowed"));
                assert_eq!(status, TASK_STATUS_READY);
                assert_eq!(payload.error_tag, TASK_ERROR_INVALID_TIMEOUT);
            }
        }
    }

    #[test]
    fn time_sleep_timer_admission_failure_returns_task_limit() {
        let _guard = test_lock();
        for failure in [
            TimerResult::InvalidHandle,
            TimerResult::InvalidState,
            TimerResult::Limit,
        ] {
            let mut payload = TimeSleepPayload::new(1);
            let status = poll_time_sleep(&mut payload, Instant::now(), |_| failure);

            assert_eq!(status, TASK_STATUS_READY);
            assert_eq!(payload.result_tag, TASK_RESULT_ERR);
            assert_eq!(payload.error_tag, TASK_ERROR_LIMIT);
        }
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));
    }

    #[test]
    fn cancelling_a_parked_time_sleep_removes_its_timer_once() {
        let _guard = test_lock();
        let task = scatto_rt_time_sleep(60_000);
        assert_ne!(task, 0);
        with_tasks(|tasks| {
            assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued);
            assert_eq!(tasks.dequeue_next(), Some(task));
        });

        assert!(matches!(
            unsafe { poll_running(task, &PollRequest::internal()) },
            PollOutcome::Pending
        ));
        assert_eq!(task_state(task), Some(TaskState::Waiting));
        assert!(with_tasks(|tasks| tasks
            .record(task)
            .unwrap()
            .timer
            .is_some()));
        assert_eq!(with_tasks(|tasks| tasks.timers.len()), 1);

        assert_eq!(scatto_rt_task_cancel(task), 0);
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));
    }

    #[test]
    fn worker_loop_parks_until_the_global_timer_and_resumes_once() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 4)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start.send(()).expect("start helper worker");

        let fixture = Box::new(TimerFixture {
            polls: AtomicUsize::new(0),
            started: Mutex::new(None),
            completed_after: Mutex::new(None),
        });
        let task = new_pointer_task(
            timer_poll as *const () as usize,
            (&*fixture as *const TimerFixture).cast(),
        );
        with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
        assert!(wait_for(
            || fixture.completed_after.lock().unwrap().is_some(),
            Duration::from_secs(2)
        ));
        let _ = stop_test_worker(&stop, helper);

        assert_eq!(fixture.polls.load(Ordering::SeqCst), 2);
        assert!(
            fixture
                .completed_after
                .lock()
                .unwrap()
                .expect("completion time")
                >= Duration::from_millis(20)
        );
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.timers.is_empty()));
    }

    #[test]
    fn cancellation_interrupts_a_running_worker_task_at_one_checkpoint() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 4)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start.send(()).expect("start helper worker");

        let fixture = Box::new(CancelFixture {
            started: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            checkpoint_result: AtomicI32::new(-1),
        });
        let task = new_pointer_task(
            cancellable_poll as *const () as usize,
            (&*fixture as *const CancelFixture).cast(),
        );
        with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
        assert!(wait_for(
            || fixture.started.load(Ordering::Acquire),
            Duration::from_secs(2)
        ));
        assert_eq!(scatto_rt_task_cancel(task), 2);
        assert!(wait_for(
            || fixture.completed.load(Ordering::Acquire),
            Duration::from_secs(2)
        ));
        let _ = stop_test_worker(&stop, helper);

        assert_eq!(
            fixture.checkpoint_result.load(Ordering::SeqCst),
            TASK_CHECKPOINT_CANCELLED
        );
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn active_worker_completes_a_real_gc_rendezvous_and_resumes() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 4)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;
        start.send(()).expect("start helper worker");

        let fixture = Box::new(GcFixture {
            started: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            entered_epoch: std::sync::atomic::AtomicU64::new(0),
            observed_epoch: std::sync::atomic::AtomicU64::new(0),
        });
        let task = new_pointer_task(
            gc_waiting_poll as *const () as usize,
            (&*fixture as *const GcFixture).cast(),
        );
        with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
        assert!(wait_for(
            || fixture.started.load(Ordering::Acquire),
            Duration::from_secs(2)
        ));

        let before = crate::current_gc_epoch();
        crate::scatto_rt_gc_collect();
        assert!(wait_for(
            || fixture.completed.load(Ordering::Acquire),
            Duration::from_secs(2)
        ));
        let _ = stop_test_worker(&stop, helper);

        let after = crate::current_gc_epoch();
        assert!(after > before);
        assert_eq!(
            fixture.observed_epoch.load(Ordering::SeqCst),
            fixture.entered_epoch.load(Ordering::SeqCst) + 1
        );
        assert_eq!(task_state(task), None);
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn gc_wakes_an_idle_worker_parked_on_a_distant_timer() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 4)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;

        let task = new_pointer_task(long_timer_poll as *const () as usize, std::ptr::null());
        with_tasks(|tasks| assert_eq!(tasks.enqueue_first(task), ScheduleResult::Enqueued));
        start.send(()).expect("start helper worker");
        assert!(wait_for(
            || PARK_GATE.parked_waiters() > 0,
            Duration::from_secs(2)
        ));

        let result = crate::worker::begin_gc(Duration::from_millis(250));
        let completed = result.is_ok();
        if let Ok(snapshot) = result {
            crate::worker::finish_gc(snapshot);
        }
        let _ = stop_test_worker(&stop, helper);
        with_tasks(|tasks| {
            tasks.remove(task);
        });

        assert!(completed, "GC rendezvous did not wake the parked worker");
        assert_eq!(task_state(task), None);
    }

    #[test]
    #[ignore = "release-only P3 worker-loop dispatch benchmark; N=2 is test-only"]
    fn p3_worker_loop_dispatch_benchmark() {
        let _guard = test_lock();
        let max_tasks = std::env::var("SCATTO_P3_BENCH_MAX")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(10_000)
            .clamp(1_000, 100_000);
        let sizes = [1_000usize, 10_000, 100_000]
            .into_iter()
            .filter(|size| *size <= max_tasks)
            .collect::<Vec<_>>();

        for _ in 0..100 {
            let payload = [0_u8; 8];
            let handle = unsafe {
                scatto_rt_task_new(
                    benchmark_ready as *const () as usize,
                    payload.as_ptr(),
                    payload.len(),
                    8,
                    0,
                )
            };
            assert_ne!(handle, 0);
            let mut output = 0_i64;
            assert_eq!(
                unsafe {
                    scatto_rt_task_await(
                        handle,
                        (&mut output as *mut i64).cast(),
                        0,
                        std::mem::size_of::<i64>(),
                    )
                },
                TASK_STATUS_READY
            );
        }

        for size in &sizes {
            let started = Instant::now();
            for _ in 0..*size {
                let payload = [0_u8; 8];
                let handle = unsafe {
                    scatto_rt_task_new(
                        benchmark_ready as *const () as usize,
                        payload.as_ptr(),
                        payload.len(),
                        8,
                        0,
                    )
                };
                assert_ne!(handle, 0);
                let mut output = 0_i64;
                assert_eq!(
                    unsafe {
                        scatto_rt_task_await(
                            handle,
                            (&mut output as *mut i64).cast(),
                            0,
                            std::mem::size_of::<i64>(),
                        )
                    },
                    TASK_STATUS_READY
                );
            }
            let elapsed = started.elapsed();
            println!(
                "p-b0,n=1,workload=serial_await,tasks={},elapsed_ns={},ns_per_task={}",
                size,
                elapsed.as_nanos(),
                elapsed.as_nanos() / *size as u128
            );
        }

        let main_worker = crate::worker::current_worker_id().expect("main managed worker");

        for size in sizes {
            for with_helper in [false, true] {
                let stop = Arc::new(AtomicBool::new(false));
                let (helper_worker, helper, start) = if with_helper {
                    let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
                    let helper_worker = match ready.recv_timeout(Duration::from_secs(1)) {
                        Ok(worker) => worker,
                        Err(error) => {
                            stop.store(true, Ordering::Release);
                            let _ = start.send(());
                            let _ = helper.join();
                            panic!("helper worker did not report identity: {error}");
                        }
                    };
                    (Some(helper_worker), Some(helper), Some(start))
                } else {
                    (None, None, None)
                };
                let mut workers = vec![main_worker];
                if let Some(worker) = helper_worker {
                    workers.push(worker);
                }
                if let Err(error) = install_test_work_stealing(&workers, size) {
                    if let (Some(helper), Some(start)) = (helper, start) {
                        stop.store(true, Ordering::Release);
                        let _ = start.send(());
                        let _ = helper.join();
                    }
                    panic!("install work-stealing queues: {error:?}");
                }
                let scheduler = WorkStealingTestGuard;
                let counter = Box::new(BatchBenchCounter {
                    polls: AtomicUsize::new(0),
                    main_worker,
                    helper_worker,
                    main_seen: AtomicBool::new(false),
                    helper_seen: AtomicBool::new(false),
                });
                if let Some(start) = start.as_ref() {
                    start.send(()).expect("start helper worker");
                    if !wait_for(|| PARK_GATE.parked_waiters() > 0, Duration::from_secs(2)) {
                        let _ = stop_test_worker(&stop, helper.expect("helper handle"));
                        panic!("helper worker did not park before the batch workload");
                    }
                }
                let started = Instant::now();
                let mut handles = Vec::with_capacity(size);
                for _ in 0..size {
                    handles.push(new_pointer_task(
                        benchmark_batch_poll as *const () as usize,
                        (&*counter as *const BatchBenchCounter).cast(),
                    ));
                }
                let (admitted, live, local, injector) = with_tasks(|tasks| {
                    let mut admitted = true;
                    for handle in &handles {
                        if tasks.enqueue_first(*handle) != ScheduleResult::Enqueued {
                            admitted = false;
                            break;
                        }
                    }
                    let (local, injector) = tasks
                        .stealing
                        .as_ref()
                        .and_then(|queues| queues.lengths(main_worker))
                        .map(|lengths| (lengths.local, lengths.injector))
                        .unwrap_or((0, 0));
                    (admitted, tasks.live, local, injector)
                });
                if !admitted {
                    if let Some(helper) = helper {
                        let _ = stop_test_worker(&stop, helper);
                    }
                    with_tasks(|tasks| {
                        for handle in &handles {
                            if tasks.record(*handle).is_some() {
                                let _ = tasks.remove(*handle);
                            }
                        }
                    });
                    panic!("batch admission failed");
                }
                let deadline = Instant::now() + Duration::from_secs(30);
                let main_polls = run_test_worker_loop(&stop, || {
                    (counter.polls.load(Ordering::Acquire) >= size
                        && with_tasks(|tasks| tasks.live == 0))
                        || Instant::now() >= deadline
                });
                let completed = with_tasks(|tasks| tasks.live == 0);
                let elapsed = started.elapsed();
                let helper_polls = helper
                    .map(|helper| stop_test_worker(&stop, helper))
                    .unwrap_or(0);
                if !completed {
                    with_tasks(|tasks| {
                        for handle in &handles {
                            if tasks.record(*handle).is_some() {
                                let _ = tasks.remove(*handle);
                            }
                        }
                    });
                }
                assert!(completed, "batch did not drain before deadline");
                assert_eq!(live, size);
                assert_eq!(local, size);
                assert_eq!(injector, 0);
                assert_eq!(counter.polls.load(Ordering::SeqCst), size);
                assert!(counter.main_seen.load(Ordering::SeqCst));
                assert_eq!(counter.helper_seen.load(Ordering::SeqCst), with_helper);
                assert_eq!(main_polls + helper_polls, size);
                assert!(with_tasks(|tasks| {
                    tasks.active.is_empty() && tasks.runnable_is_empty()
                }));
                println!(
                    "p-b0,n={},workload=batch,tasks={},elapsed_ns={},ns_per_task={},polls={},main_polls={},helper_polls={}",
                    if with_helper { 2 } else { 1 },
                    size,
                    elapsed.as_nanos(),
                    elapsed.as_nanos() / size as u128,
                    counter.polls.load(Ordering::SeqCst),
                    main_polls,
                    helper_polls
                );
                drop(scheduler);
            }
        }
    }

    #[test]
    #[ignore = "release-only P3 mixed CPU/timer/cancellation benchmark; N=2 is test-only"]
    fn p3_mixed_cpu_timer_cancellation_benchmark() {
        let _guard = test_lock();
        let main_worker = crate::worker::current_worker_id().expect("main managed worker");
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, helper, start) = spawn_test_worker(Arc::clone(&stop));
        let helper_worker = ready.recv().expect("helper worker identity");
        install_test_work_stealing(&[main_worker, helper_worker], 64)
            .expect("install work-stealing queues");
        let _scheduler = WorkStealingTestGuard;

        const TIMERS: usize = 32;
        const CPU_TASKS: usize = 4;
        const CPU_STEPS: usize = 200_000;
        let fixture = Box::new(MixedBenchFixture {
            timer_polls: Mutex::new(vec![0; TIMERS]),
            timer_started: Mutex::new(vec![None; TIMERS]),
            timer_latency_ns: Mutex::new(vec![0; TIMERS]),
            timers_completed: AtomicUsize::new(0),
            cpu_remaining: AtomicUsize::new(CPU_STEPS),
            cpu_completed: AtomicUsize::new(0),
            cpu_polls: AtomicUsize::new(0),
            cancel_handle: AtomicI64::new(0),
            cancel_result: AtomicI32::new(-1),
            cancel_started: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
            cancel_requested_at: Mutex::new(None),
            cancel_latency_ns: Mutex::new(None),
        });

        let cancel = new_mixed_task(&*fixture, MixedKind::Cancelled, 0);
        fixture.cancel_handle.store(cancel, Ordering::SeqCst);
        let mut handles = vec![cancel];
        for index in 0..CPU_TASKS {
            handles.push(new_mixed_task(&*fixture, MixedKind::Cpu, index));
        }
        for index in 0..TIMERS {
            handles.push(new_mixed_task(&*fixture, MixedKind::Timer, index));
        }
        with_tasks(|tasks| {
            for handle in &handles {
                assert_eq!(tasks.enqueue_first(*handle), ScheduleResult::Enqueued);
            }
        });
        start.send(()).expect("start helper worker");

        let started = Instant::now();
        let deadline = started + Duration::from_secs(10);
        let main_polls = run_test_worker_loop(&stop, || {
            (fixture.timers_completed.load(Ordering::Acquire) == TIMERS
                && fixture.cpu_completed.load(Ordering::Acquire) == CPU_TASKS
                && fixture.cancel_completed.load(Ordering::Acquire))
                || Instant::now() >= deadline
        });
        let elapsed = started.elapsed();
        let helper_polls = stop_test_worker(&stop, helper);

        assert!(fixture.cancel_completed.load(Ordering::SeqCst));
        assert_eq!(fixture.timers_completed.load(Ordering::SeqCst), TIMERS);
        assert_eq!(fixture.cpu_completed.load(Ordering::SeqCst), CPU_TASKS);
        let mut latencies = fixture.timer_latency_ns.lock().unwrap().clone();
        let p50 = percentile(&mut latencies, 50);
        let p95 = percentile(&mut latencies, 95);
        let cancel_result = fixture.cancel_result.load(Ordering::SeqCst);
        let (cancel_path, checkpoint_latency_ns) = match cancel_result {
            0 => {
                assert!(fixture.cancel_latency_ns.lock().unwrap().is_none());
                ("not_running", "none".to_owned())
            }
            2 => {
                assert!(fixture.cancel_started.load(Ordering::SeqCst));
                (
                    "active_checkpoint",
                    fixture
                        .cancel_latency_ns
                        .lock()
                        .unwrap()
                        .expect("active cancellation checkpoint latency")
                        .to_string(),
                )
            }
            status => panic!("unexpected cancellation result {status}"),
        };
        println!(
            "p-b6,n=2,timers={},cpu_tasks={},cpu_steps={},elapsed_ns={},timer_p50_ns={},timer_p95_ns={},cancel_path={},checkpoint_latency_ns={},cancel_result={},main_polls={},helper_polls={},cpu_polls={}",
            TIMERS,
            CPU_TASKS,
            CPU_STEPS,
            elapsed.as_nanos(),
            p50,
            p95,
            cancel_path,
            checkpoint_latency_ns,
            cancel_result,
            main_polls,
            helper_polls,
            fixture.cpu_polls.load(Ordering::SeqCst)
        );
        assert!(with_tasks(|tasks| tasks.active.is_empty()));
    }

    #[test]
    fn runnable_queue_capacity_failure_has_no_partial_state() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(2);
        let first = insert_queue_task(&mut table);
        let second = insert_queue_task(&mut table);
        let third = insert_queue_task(&mut table);

        assert_eq!(table.enqueue_first(first), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(second), ScheduleResult::Enqueued);
        assert_eq!(table.enqueue_first(third), ScheduleResult::QueueFull);
        assert_eq!(table.runnable.len(), 2);
        let third_record = table.record(third).expect("third task");
        assert_eq!(third_record.state, TaskState::New);
        assert!(!third_record.queued);
    }

    #[test]
    fn timers_are_ordered_replaced_and_cancelled_by_wake() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let first = insert_queue_task(&mut table);
        let second = insert_queue_task(&mut table);
        table.record_mut(first).expect("first").state = TaskState::Waiting;
        table.record_mut(second).expect("second").state = TaskState::Waiting;
        let base = Instant::now();
        let five = base.checked_add(Duration::from_millis(5)).expect("five");
        let ten = base.checked_add(Duration::from_millis(10)).expect("ten");
        let twenty = base.checked_add(Duration::from_millis(20)).expect("twenty");

        assert_eq!(table.arm_timer(first, twenty), TimerResult::Armed);
        assert_eq!(table.arm_timer(second, ten), TimerResult::Armed);
        assert_eq!(table.arm_timer(first, five), TimerResult::Replaced);
        assert_eq!(table.deliver_due_timers(base), Ok(0));
        assert_eq!(table.deliver_due_timers(five), Ok(1));
        assert_eq!(table.runnable, VecDeque::from([first]));
        assert_eq!(
            table.record(first).expect("first").state,
            TaskState::Runnable
        );
        assert_eq!(
            table.record(second).expect("second").state,
            TaskState::Waiting
        );

        assert_eq!(table.deliver_due_timers(twenty), Ok(1));
        assert_eq!(table.runnable, VecDeque::from([first, second]));
        assert_eq!(table.deliver_due_timers(twenty), Ok(0));
        assert!(table.timers.is_empty());

        let third = insert_queue_task(&mut table);
        table.record_mut(third).expect("third").state = TaskState::Waiting;
        assert_eq!(table.arm_timer(third, twenty), TimerResult::Armed);
        assert_eq!(
            table.publish_wake(third),
            ScheduleResult::Enqueued,
            "external wake must schedule the waiting task"
        );
        assert!(table.record(third).expect("third").timer.is_none());
        assert!(table.timers.is_empty());
        assert_eq!(table.deliver_due_timers(twenty), Ok(0));
    }

    #[test]
    fn deadlines_are_replaced_and_removed_with_the_task() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(2);
        let task = insert_queue_task(&mut table);
        table.record_mut(task).expect("task").state = TaskState::Waiting;
        let base = Instant::now();
        let ten = base.checked_add(Duration::from_millis(10)).expect("ten");
        let twenty = base.checked_add(Duration::from_millis(20)).expect("twenty");

        assert_eq!(table.arm_deadline(task, twenty), TimerResult::Armed);
        assert_eq!(table.arm_deadline(task, ten), TimerResult::Replaced);
        assert_eq!(table.timers.len(), 1);
        assert!(table.remove(task).is_some());
        assert!(table.timers.is_empty());
        assert_eq!(table.deliver_due_timers(twenty), Ok(0));
    }

    #[test]
    fn due_deadline_is_retained_when_the_wake_queue_is_full() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(1);
        let waiting = insert_queue_task(&mut table);
        let filler = insert_queue_task(&mut table);
        table.record_mut(waiting).expect("waiting").state = TaskState::Waiting;
        let deadline = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("past deadline");
        assert_eq!(table.arm_deadline(waiting, deadline), TimerResult::Armed);
        assert_eq!(table.enqueue_first(filler), ScheduleResult::Enqueued);

        assert_eq!(
            table.deliver_due_timers(Instant::now()),
            Err(TimerWakeError::QueueFull)
        );
        let waiting_record = table.record(waiting).expect("waiting");
        assert_eq!(waiting_record.state, TaskState::Waiting);
        assert!(waiting_record.cancel_requested);
        assert_eq!(table.timers.len(), 1);
        assert_eq!(table.dequeue_next(), Some(filler));
        assert_eq!(table.deliver_due_timers(Instant::now()), Ok(1));
        assert_eq!(
            table.record(waiting).expect("waiting").state,
            TaskState::Runnable
        );
        assert!(table.timers.is_empty());
    }

    #[test]
    fn due_timer_is_retained_when_the_wake_queue_is_full() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(1);
        let waiting = insert_queue_task(&mut table);
        let filler = insert_queue_task(&mut table);
        table.record_mut(waiting).expect("waiting").state = TaskState::Waiting;
        let deadline = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("past deadline");
        assert_eq!(table.arm_timer(waiting, deadline), TimerResult::Armed);
        assert_eq!(table.enqueue_first(filler), ScheduleResult::Enqueued);

        assert_eq!(
            table.deliver_due_timers(Instant::now()),
            Err(TimerWakeError::QueueFull)
        );
        assert_eq!(
            table.record(waiting).expect("waiting").state,
            TaskState::Waiting
        );
        assert_eq!(table.timers.len(), 1);
        assert_eq!(table.dequeue_next(), Some(filler));
        assert_eq!(table.deliver_due_timers(Instant::now()), Ok(1));
        assert_eq!(
            table.record(waiting).expect("waiting").state,
            TaskState::Runnable
        );
    }

    #[test]
    fn removing_a_task_discards_its_pending_timer() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(2);
        let task = insert_queue_task(&mut table);
        table.record_mut(task).expect("task").state = TaskState::Waiting;
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(60))
            .expect("deadline");
        assert_eq!(table.arm_timer(task, deadline), TimerResult::Armed);

        assert!(table.remove(task).is_some());
        assert!(table.timers.is_empty());
        assert_eq!(table.deliver_due_timers(deadline), Ok(0));
    }

    #[test]
    fn wake_transitions_are_coalesced_and_terminal_or_stale_handles_are_rejected() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let running = insert_queue_task(&mut table);
        let waiting = insert_queue_task(&mut table);
        let cancelled = insert_queue_task(&mut table);
        let completed = insert_queue_task(&mut table);
        let stale = insert_queue_task(&mut table);

        assert_eq!(table.publish_wake(running), ScheduleResult::InvalidState);
        assert_eq!(table.enqueue_first(running), ScheduleResult::Enqueued);
        assert_eq!(table.dequeue_next(), Some(running));
        assert_eq!(table.publish_wake(running), ScheduleResult::Coalesced);
        assert_eq!(table.publish_wake(running), ScheduleResult::Coalesced);
        assert!(table.record(running).expect("running task").notified);

        table.record_mut(waiting).expect("waiting task").state = TaskState::Waiting;
        assert_eq!(table.publish_wake(waiting), ScheduleResult::Enqueued);
        assert_eq!(table.publish_wake(waiting), ScheduleResult::Coalesced);
        assert_eq!(table.runnable.len(), 1);

        table.record_mut(cancelled).expect("cancelled task").state = TaskState::Cancelled;
        assert_eq!(
            table.enqueue_first(cancelled),
            ScheduleResult::AlreadyTerminal
        );
        assert_eq!(
            table.publish_wake(cancelled),
            ScheduleResult::AlreadyTerminal
        );

        table.record_mut(completed).expect("completed task").state = TaskState::Complete;
        assert_eq!(
            table.enqueue_first(completed),
            ScheduleResult::AlreadyTerminal
        );
        assert_eq!(
            table.publish_wake(completed),
            ScheduleResult::AlreadyTerminal
        );

        assert!(table.remove(stale).is_some());
        assert_eq!(table.enqueue_first(stale), ScheduleResult::InvalidHandle);
        assert_eq!(table.publish_wake(stale), ScheduleResult::InvalidHandle);
    }

    #[test]
    fn wake_during_yield_is_absorbed_by_the_single_requeue() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(2);
        let task = insert_queue_task(&mut table);
        assert_eq!(table.enqueue_first(task), ScheduleResult::Enqueued);
        assert_eq!(table.dequeue_next(), Some(task));
        assert_eq!(table.publish_wake(task), ScheduleResult::Coalesced);
        assert!(table.record(task).expect("running task").notified);

        assert_eq!(table.requeue_yield(task), ScheduleResult::Enqueued);
        let record = table.record(task).expect("runnable task");
        assert_eq!(record.state, TaskState::Runnable);
        assert!(record.queued);
        assert!(!record.notified);
        assert_eq!(table.runnable.len(), 1);

        assert_eq!(table.publish_wake(task), ScheduleResult::Coalesced);
        assert_eq!(table.runnable.len(), 1);
        assert_eq!(table.dequeue_next(), Some(task));
        assert_eq!(table.record(task).expect("task").state, TaskState::Running);
    }

    #[test]
    fn waiter_completion_retains_result_and_wakes_parent_exactly_once() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let parent = insert_queue_task(&mut table);
        let child = insert_value_task(&mut table, 55);
        table.record_mut(parent).expect("parent").state = TaskState::Running;

        table.attach_waiter(parent, child).expect("waiter edge");
        assert_eq!(
            table.record(parent).expect("parent").state,
            TaskState::Waiting
        );
        assert_eq!(
            table.record(child).expect("child").state,
            TaskState::Runnable
        );
        assert_eq!(table.dequeue_next(), Some(child));

        assert_eq!(
            table.retain_completion(child).expect("retained completion"),
            Some(parent)
        );
        assert_eq!(
            table.record(child).expect("child").state,
            TaskState::Complete
        );
        assert_eq!(
            table.record(parent).expect("parent").state,
            TaskState::Runnable
        );
        assert_eq!(table.runnable, VecDeque::from([parent]));
        assert!(table.retain_completion(child).is_err());
        assert_eq!(table.runnable, VecDeque::from([parent]));

        assert_eq!(table.dequeue_next(), Some(parent));
        let mut output = 0_i64;
        let consumed = unsafe {
            table.consume_waiter_result(
                parent,
                child,
                &mut output as *mut i64 as *mut u8,
                0,
                std::mem::size_of::<i64>(),
            )
        };
        consumed.expect("consume retained result");
        assert_eq!(output, 55);
        assert!(table.record(child).is_none());
        let second = unsafe {
            table.consume_waiter_result(
                parent,
                child,
                &mut output as *mut i64 as *mut u8,
                0,
                std::mem::size_of::<i64>(),
            )
        };
        assert_eq!(second, Err(WaiterError::InvalidChild));
    }

    #[test]
    fn retained_completion_with_full_queue_leaves_the_waiter_edge_intact() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(1);
        let parent = insert_queue_task(&mut table);
        let child = insert_queue_task(&mut table);
        table.record_mut(parent).expect("parent").state = TaskState::Running;
        table.attach_waiter(parent, child).expect("waiter edge");
        assert_eq!(table.dequeue_next(), Some(child));

        let filler = insert_queue_task(&mut table);
        assert_eq!(table.enqueue_first(filler), ScheduleResult::Enqueued);
        assert_eq!(table.runnable.len(), table.queue_capacity);

        assert_eq!(table.retain_completion(child), Err(WaiterError::QueueFull));

        // A failed wake must not publish `Complete` or clear either edge, or
        // the parent would stay parked with nothing able to wake it.
        let child_record = table.record(child).expect("child");
        assert_eq!(child_record.state, TaskState::Running);
        assert_eq!(child_record.waiter, Some(parent));
        let parent_record = table.record(parent).expect("parent");
        assert_eq!(parent_record.state, TaskState::Waiting);
        assert_eq!(parent_record.waiting_on, Some(child));
    }

    #[test]
    fn attach_waiter_rejects_an_ancestor_on_the_active_stack() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let parent = insert_queue_task(&mut table);
        let ancestor = insert_queue_task(&mut table);
        table.record_mut(parent).expect("parent").state = TaskState::Running;
        table.record_mut(ancestor).expect("ancestor").state = TaskState::Running;
        table.insert_active_for_test(1, ancestor);

        assert_eq!(
            table.attach_waiter(parent, ancestor),
            Err(WaiterError::Cycle)
        );

        let parent_record = table.record(parent).expect("parent");
        assert_eq!(parent_record.state, TaskState::Running);
        assert_eq!(parent_record.waiting_on, None);
        assert_eq!(table.record(ancestor).expect("ancestor").waiter, None);
    }

    #[test]
    fn seeded_saturated_completion_never_mutates_waiter_state() {
        let _guard = test_lock();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut saturated_cases = 0usize;
        let mut success_cases = 0usize;

        for iteration in 0..128 {
            let capacity = 1 + (next() % 4) as usize;
            let mut table = TaskTable::with_queue_capacity(capacity);
            let parent = insert_queue_task(&mut table);
            let child = insert_queue_task(&mut table);
            table.record_mut(parent).expect("parent").state = TaskState::Running;
            table
                .attach_waiter(parent, child)
                .unwrap_or_else(|error| panic!("iteration {iteration}: {error:?}"));
            assert_eq!(table.dequeue_next(), Some(child));

            let fill = (next() % (capacity as u64 + 1)) as usize;
            for _ in 0..fill {
                let filler = insert_queue_task(&mut table);
                assert_eq!(
                    table.enqueue_first(filler),
                    ScheduleResult::Enqueued,
                    "iteration {iteration}: filler beyond capacity"
                );
            }
            let saturated = table.runnable.len() >= table.queue_capacity;

            let result = table.retain_completion(child);
            if saturated {
                saturated_cases += 1;
                assert_eq!(
                    result,
                    Err(WaiterError::QueueFull),
                    "iteration {iteration}: capacity {capacity} fill {fill}"
                );
                let child_record = table.record(child).expect("child");
                assert_eq!(child_record.state, TaskState::Running);
                assert_eq!(child_record.waiter, Some(parent));
                let parent_record = table.record(parent).expect("parent");
                assert_eq!(parent_record.state, TaskState::Waiting);
                assert_eq!(parent_record.waiting_on, Some(child));
            } else {
                assert_eq!(
                    result,
                    Ok(Some(parent)),
                    "iteration {iteration}: capacity {capacity} fill {fill}"
                );
                assert_eq!(
                    table.record(child).expect("child").state,
                    TaskState::Complete
                );
                assert_eq!(
                    table.record(parent).expect("parent").state,
                    TaskState::Runnable
                );
                success_cases += 1;
            }
        }
        // Guard against a vacuous fixture: both branches must be exercised.
        assert!(saturated_cases > 0, "no saturated iteration was generated");
        assert!(success_cases > 0, "no successful iteration was generated");
    }

    #[test]
    fn seeded_waiter_frame_state_registration_and_wake_are_deterministic() {
        let _guard = test_lock();
        let mut seed = 0x5ca7_7a11_3e5a_900d_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for iteration in 0..256 {
            let mut table = TaskTable::with_queue_capacity(4);
            let expected_value = next() as i64;
            let expected_state = next() as u32;
            let parent = insert_queue_task(&mut table);
            let child = insert_frame_task(&mut table, expected_state, expected_value);
            if next() & 1 == 0 {
                assert_eq!(table.enqueue_first(child), ScheduleResult::Enqueued);
            }
            table.record_mut(parent).expect("parent").state = TaskState::Running;
            table
                .attach_waiter(parent, child)
                .unwrap_or_else(|error| panic!("iteration {iteration}: {error:?}"));
            assert_eq!(table.dequeue_next(), Some(child));

            assert_eq!(
                table
                    .retain_completion(child)
                    .unwrap_or_else(|error| panic!("iteration {iteration}: {error:?}")),
                Some(parent)
            );
            let retained = table.record(child).expect("retained child");
            assert_eq!(retained.state, TaskState::Complete);
            let state: u32 =
                unsafe { ptr::read_unaligned(retained.payload.as_ptr().add(16).cast()) };
            let value: i64 =
                unsafe { ptr::read_unaligned(retained.payload.as_ptr().cast::<i64>()) };
            assert_eq!(state, expected_state, "iteration {iteration}");
            assert_eq!(value, expected_value, "iteration {iteration}");
            assert_eq!(table.dequeue_next(), Some(parent));

            let mut output = 0_i64;
            let consumed = unsafe {
                table.consume_waiter_result(
                    parent,
                    child,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            };
            consumed.unwrap_or_else(|error| panic!("iteration {iteration}: {error:?}"));
            assert_eq!(output, expected_value, "iteration {iteration}");
            assert!(table.record(child).is_none());
            assert!(table.runnable.is_empty());
        }
    }

    #[test]
    fn waiter_registration_rejects_self_multiple_and_cyclic_edges() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(8);
        let parent = insert_queue_task(&mut table);
        let child = insert_queue_task(&mut table);
        let second_parent = insert_queue_task(&mut table);
        table.record_mut(parent).expect("parent").state = TaskState::Running;

        assert_eq!(
            table.attach_waiter(parent, parent),
            Err(WaiterError::SelfWait)
        );
        table.attach_waiter(parent, child).expect("first waiter");
        assert_eq!(table.dequeue_next(), Some(child));
        table
            .record_mut(second_parent)
            .expect("second parent")
            .state = TaskState::Running;
        assert_eq!(
            table.attach_waiter(second_parent, child),
            Err(WaiterError::MultipleWaiters)
        );
        assert_eq!(table.attach_waiter(child, parent), Err(WaiterError::Cycle));
    }

    #[test]
    fn cancelling_a_waiting_parent_removes_the_waiter_subtree_once() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let parent = insert_queue_task(&mut table);
        let child = insert_queue_task(&mut table);
        table.record_mut(parent).expect("parent").state = TaskState::Running;
        table.attach_waiter(parent, child).expect("waiter edge");

        assert_eq!(table.cancel_task(parent), CancelResult::Cancelled);
        assert!(table.record(parent).is_none());
        assert!(table.record(child).is_none());
        assert!(table.runnable.is_empty());
        assert_eq!(table.live, 0);
        assert_eq!(table.enqueue_first(parent), ScheduleResult::InvalidHandle);
        assert_eq!(table.enqueue_first(child), ScheduleResult::InvalidHandle);
    }

    #[test]
    fn cancelling_a_running_awaited_child_reports_running() {
        let _guard = test_lock();
        let mut table = TaskTable::with_queue_capacity(4);
        let parent = insert_queue_task(&mut table);
        let child = insert_queue_task(&mut table);
        table.record_mut(parent).expect("parent").state = TaskState::Running;
        table.attach_waiter(parent, child).expect("waiter edge");
        assert_eq!(table.dequeue_next(), Some(child));
        assert_eq!(
            table.record(child).expect("child").waiter,
            Some(parent),
            "fixture must exercise a running task with a waiter"
        );

        assert_eq!(table.cancel_task(child), CancelResult::Running);
        assert_eq!(table.cancellation_requested(child), Some(true));
        assert_eq!(
            table.record(child).expect("child").state,
            TaskState::Running
        );
        assert_eq!(
            table.record(parent).expect("parent").state,
            TaskState::Waiting
        );
        assert_eq!(
            table.record(parent).expect("parent").waiting_on,
            Some(child)
        );

        assert_eq!(table.retain_completion(child), Ok(Some(parent)));
        assert_eq!(
            table.record(child).expect("child").state,
            TaskState::Complete
        );
        assert_eq!(
            table.record(parent).expect("parent").state,
            TaskState::Runnable
        );
        assert_eq!(table.cancel_task(child), CancelResult::Invalid);
    }

    #[test]
    fn cancelling_a_runnable_parent_releases_the_retained_child() {
        let _guard = test_lock();
        let child_payload = [0_u8; 8];
        let child = unsafe {
            scatto_rt_task_new(
                completes_with_forty_two as *const () as usize,
                child_payload.as_ptr(),
                child_payload.len(),
                8,
                0,
            )
        };
        assert_ne!(child, 0);
        AWAIT_CHILD.store(child, Ordering::SeqCst);

        let mut parent_payload = [0_u8; 16];
        parent_payload[..8].copy_from_slice(&child.to_ne_bytes());
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_child_into as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                &AWAIT_PARENT_ROOT as *const TestRootBlob as usize,
            )
        };
        assert_ne!(parent, 0);
        let mut output = 0_i64;
        let request = PollRequest::new(
            &mut output as *mut i64 as *mut u8,
            0,
            std::mem::size_of::<i64>(),
        );

        dispatch_task(parent);
        assert!(matches!(
            unsafe { poll_running(parent, &request) },
            PollOutcome::Pending
        ));
        assert_eq!(with_tasks(|tasks| tasks.dequeue_next()), Some(child));
        assert!(matches!(
            unsafe { poll_running(child, &PollRequest::internal()) },
            PollOutcome::Retained(_)
        ));
        with_tasks(|tasks| {
            assert_eq!(
                tasks.record(parent).map(|record| record.state),
                Some(TaskState::Runnable)
            );
            assert_eq!(
                tasks.record(child).map(|record| record.state),
                Some(TaskState::Complete)
            );
        });

        assert_eq!(scatto_rt_task_cancel(parent), 0);
        assert_eq!(task_state(parent), None);
        assert_eq!(task_state(child), None);
        assert_eq!(output, 0, "cancellation must not copy the retained result");
        with_tasks(|tasks| {
            assert!(tasks.runnable.is_empty());
            assert_eq!(tasks.live, 0);
            assert_eq!(tasks.publish_wake(parent), ScheduleResult::InvalidHandle);
            assert_eq!(tasks.publish_wake(child), ScheduleResult::InvalidHandle);
        });
        AWAIT_CHILD.store(0, Ordering::SeqCst);
    }

    #[test]
    fn internal_ready_without_a_waiter_is_consumed() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle = unsafe {
            scatto_rt_task_new(
                completes_with_forty_two as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);

        dispatch_task(handle);
        assert!(matches!(
            unsafe { poll_running(handle, &PollRequest::internal()) },
            PollOutcome::Ready
        ));
        assert_eq!(task_state(handle), None);
        with_tasks(|tasks| {
            assert!(tasks.runnable.is_empty());
            assert_eq!(tasks.live, 0);
        });
    }

    #[test]
    fn lost_wake_releases_the_full_waiting_subtree() {
        let _guard = test_lock();
        AWAIT_CHILD.store(0, Ordering::SeqCst);
        let child_payload = [0_u8; 8];
        let child = unsafe {
            scatto_rt_task_new(
                leaves_pending_without_wake as *const () as usize,
                child_payload.as_ptr(),
                child_payload.len(),
                8,
                0,
            )
        };
        assert_ne!(child, 0);
        AWAIT_CHILD.store(child, Ordering::SeqCst);

        let mut parent_payload = [0_u8; 16];
        parent_payload[..8].copy_from_slice(&child.to_ne_bytes());
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_child_into as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                &AWAIT_PARENT_ROOT as *const TestRootBlob as usize,
            )
        };
        assert_ne!(parent, 0);
        let mut output = 0_i64;

        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    parent,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            TASK_STATUS_FAILURE
        );
        assert_eq!(task_state(parent), None);
        assert_eq!(task_state(child), None);
        with_tasks(|tasks| {
            assert!(tasks.runnable.is_empty());
            assert_eq!(tasks.live, 0);
        });
        AWAIT_CHILD.store(0, Ordering::SeqCst);
    }

    #[test]
    fn deep_await_ownership_chain_is_removed_iteratively() {
        let _guard = test_lock();
        const DEPTH: usize = 8_192;
        let (mut table, handles) = insert_await_chain(DEPTH);

        assert_eq!(table.live, DEPTH);
        assert!(table.remove(handles[0]).is_some());
        assert_eq!(table.live, 0);
        assert!(handles.iter().all(|handle| table.record(*handle).is_none()));
    }

    #[test]
    #[ignore = "release-only P1 await cleanup microbenchmark"]
    fn p1_await_cleanup_microbenchmark() {
        const SAMPLES: usize = 20;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        let _guard = test_lock();
        for depth in [1_usize, 64, 512, 8_192] {
            let mut samples = Vec::with_capacity(SAMPLES + 3);
            for _ in 0..SAMPLES + 3 {
                let (mut table, handles) = insert_await_chain(depth);
                let started = Instant::now();
                let root = table.remove(handles[0]).expect("await cleanup root");
                std::hint::black_box(root);
                samples.push(started.elapsed().as_nanos() as f64);
                assert_eq!(table.live, 0);
            }
            samples.drain(..3);
            let median_ns = median(&mut samples);
            println!(
                "depth={depth} samples={SAMPLES} median_remove_ns={median_ns:.1} median_ns_per_task={:.1}",
                median_ns / depth as f64,
            );
        }
    }

    #[test]
    fn cancelling_a_queued_task_removes_its_queue_slot() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_eq!(
            with_tasks(|tasks| tasks.enqueue_first(handle)),
            ScheduleResult::Enqueued
        );
        assert_eq!(scatto_rt_task_cancel(handle), 0);
        assert_eq!(task_state(handle), None);
        with_tasks(|tasks| assert!(tasks.runnable.is_empty()));
        assert_eq!(
            with_tasks(|tasks| tasks.publish_wake(handle)),
            ScheduleResult::InvalidHandle
        );
    }

    #[test]
    fn cancellation_is_generation_safe_and_terminal_tasks_cannot_be_cancelled() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_eq!(scatto_rt_task_cancel(handle), 0);
        assert_eq!(task_state(handle), None);
        assert_eq!(scatto_rt_task_cancel(handle), 1);

        let replacement =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_ne!(replacement, 0);
        assert_ne!(replacement, handle, "slot reuse must advance generation");
        assert_eq!(task_state(handle), None);
        assert_eq!(scatto_rt_task_cancel(replacement), 0);
    }

    #[test]
    fn invalid_payload_metadata_fails_closed() {
        let _guard = test_lock();
        let payload = [0_u8; 8];
        assert_eq!(
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 3, 0,) },
            0
        );
        assert_eq!(
            unsafe { scatto_rt_task_new(0, payload.as_ptr(), payload.len(), 8, 0) },
            0
        );
    }

    #[test]
    fn nested_await_runs_without_holding_the_task_lock() {
        let _guard = test_lock();
        let child_payload = [0_u8; 16];
        let child = unsafe {
            scatto_rt_task_new(
                poll_address(),
                child_payload.as_ptr(),
                child_payload.len(),
                8,
                0,
            )
        };
        assert_ne!(child, 0);

        let mut parent_payload = [0_u8; 16];
        unsafe {
            ptr::write_unaligned(parent_payload.as_mut_ptr() as *mut i64, child);
        }
        let parent = unsafe {
            scatto_rt_task_new(
                awaits_nested_task as *const () as usize,
                parent_payload.as_ptr(),
                parent_payload.len(),
                8,
                0,
            )
        };
        assert_ne!(parent, 0);

        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    parent,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 78);
        assert_eq!(task_state(parent), None);
        assert_eq!(task_state(child), None);
    }

    #[test]
    fn running_task_rejects_cancellation_and_observes_running_state() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle = unsafe {
            scatto_rt_task_new(
                cancels_self_while_running as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);
        RUNNING_HANDLE.store(handle, Ordering::SeqCst);

        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 2);
        RUNNING_HANDLE.store(0, Ordering::SeqCst);
    }

    #[test]
    fn checkpoint_delivers_running_cancellation_and_consumes_the_task() {
        let _guard = test_lock();
        CHECKPOINT_CANCEL_REQUEST.store(-1, Ordering::SeqCst);
        CHECKPOINT_CANCEL_RESULT.store(-1, Ordering::SeqCst);
        let payload = [0_u8; 24];
        let handle = unsafe {
            scatto_rt_task_new(
                cancels_self_at_checkpoint as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);
        assert_eq!(
            cancellation_requested(handle),
            Some(false),
            "cancellation starts unrequested"
        );

        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            2,
            "task_await reports cooperative cancellation"
        );
        assert_eq!(CHECKPOINT_CANCEL_REQUEST.load(Ordering::SeqCst), 2);
        assert_eq!(
            CHECKPOINT_CANCEL_RESULT.load(Ordering::SeqCst),
            TASK_CHECKPOINT_CANCELLED
        );
        assert_eq!(task_state(handle), None);
        assert_eq!(cancellation_requested(handle), None);
    }

    #[test]
    fn parked_deadline_wakes_the_task_and_delivers_checkpoint_cancellation() {
        let _guard = test_lock();
        CHECKPOINT_DEADLINE_POLLS.store(0, Ordering::SeqCst);
        CHECKPOINT_DEADLINE_RESULT.store(-1, Ordering::SeqCst);
        let payload = [0_u8; 24];
        let handle = unsafe {
            scatto_rt_task_new(
                arms_deadline_then_pending as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);

        let mut output = 0_i64;
        let started = Instant::now();
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            2,
            "task_await reports deadline cancellation"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(10),
            "deadline fired before the monotonic deadline"
        );
        assert_eq!(CHECKPOINT_DEADLINE_POLLS.load(Ordering::SeqCst), 2);
        assert_eq!(
            CHECKPOINT_DEADLINE_RESULT.load(Ordering::SeqCst),
            TASK_CHECKPOINT_CANCELLED
        );
        assert_eq!(task_state(handle), None);
        assert_eq!(cancellation_requested(handle), None);
    }

    #[test]
    fn completion_wins_over_an_armed_deadline() {
        let _guard = test_lock();
        let payload = [0_u8; 24];
        let handle = unsafe {
            scatto_rt_task_new(
                arms_deadline_then_ready as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        assert_ne!(handle, 0);

        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    0,
                    std::mem::size_of::<i64>(),
                )
            },
            0
        );
        assert_eq!(output, 77);
        assert_eq!(task_state(handle), None);
        assert_eq!(cancellation_requested(handle), None);
    }

    #[test]
    fn managed_capture_remains_rooted_across_collection_and_polling() {
        let _guard = test_lock();
        let value = crate::alloc_text(crate::OBJECT_KIND_STRING, b"rooted");
        let mut payload = [0_u8; 16];
        unsafe {
            ptr::write_unaligned(payload.as_mut_ptr() as *mut usize, value);
        }
        let descriptor = &MANAGED_ROOT as *const _ as usize;
        let handle = unsafe {
            scatto_rt_task_new(
                roots_managed_capture as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                descriptor,
            )
        };
        assert_ne!(handle, 0);

        crate::scatto_rt_gc_collect();

        let mut output = 0_usize;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    handle,
                    &mut output as *mut usize as *mut u8,
                    8,
                    std::mem::size_of::<usize>(),
                )
            },
            0
        );
        assert_eq!(crate::object_bytes(output), b"rooted");
    }

    #[test]
    fn invalid_callback_status_and_result_range_remove_the_task() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let failed = unsafe {
            scatto_rt_task_new(
                fails_polling as *const () as usize,
                payload.as_ptr(),
                payload.len(),
                8,
                0,
            )
        };
        let mut output = 0_i64;
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    failed,
                    &mut output as *mut i64 as *mut u8,
                    8,
                    std::mem::size_of::<i64>(),
                )
            },
            3
        );
        assert_eq!(task_state(failed), None);

        let invalid_range =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_eq!(
            unsafe {
                scatto_rt_task_await(
                    invalid_range,
                    &mut output as *mut i64 as *mut u8,
                    9,
                    std::mem::size_of::<i64>(),
                )
            },
            3
        );
        assert_eq!(task_state(invalid_range), None);
    }

    #[test]
    fn task_root_metadata_must_match_the_payload_layout() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let descriptor = &MANAGED_ROOT as *const _ as usize;
        assert_eq!(
            unsafe {
                scatto_rt_task_new(
                    poll_address(),
                    payload.as_ptr(),
                    payload.len(),
                    4,
                    descriptor,
                )
            },
            0
        );
        assert_eq!(
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), 8, 8, descriptor,) },
            0
        );
        assert_eq!(
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), 0, 8, descriptor) },
            0
        );
    }

    #[derive(Clone, Copy)]
    struct QueueBenchObservation {
        elapsed: Duration,
        cpu_elapsed: Option<Duration>,
        iterations: usize,
        high_water: Option<usize>,
        queue_bytes: Option<usize>,
        polls_per_sample: usize,
    }

    fn measure_queue_bench(
        warmups: usize,
        samples: usize,
        mut operation: impl FnMut() -> QueueBenchObservation,
    ) -> Vec<QueueBenchObservation> {
        for _ in 0..warmups {
            std::hint::black_box(operation());
        }
        (0..samples).map(|_| operation()).collect()
    }

    #[test]
    #[ignore = "release-only P1 checkpoint deadline microbenchmark"]
    fn p1_checkpoint_deadline_microbenchmark() {
        const QUANTA_PER_SAMPLE: usize = 1_000;
        const SAMPLES: usize = 20;

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        }

        fn run_checkpoints(handle: i64, iterations: usize) -> u64 {
            let mut accumulator = 0_u64;
            let mut remaining = 0_u32;
            let mut active = false;
            for _ in 0..iterations {
                if remaining == 0 {
                    if active {
                        assert!(crate::worker::leave_task(handle));
                    }
                    crate::worker::begin_dispatch(handle);
                    remaining = crate::worker::WORK_UNITS_PER_DISPATCH;
                    active = true;
                }
                let status = std::hint::black_box(scatto_rt_task_checkpoint());
                accumulator = accumulator.wrapping_add(u64::try_from(status).unwrap_or(0));
                remaining -= 1;
            }
            if active {
                assert!(crate::worker::leave_task(handle));
            }
            accumulator
        }

        let _guard = test_lock();
        let payload = [0_u8; 8];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        assert_ne!(handle, 0);
        dispatch_task(handle);
        let iterations = QUANTA_PER_SAMPLE * crate::worker::WORK_UNITS_PER_DISPATCH as usize;
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(60))
            .expect("benchmark deadline");
        let mut without_deadline = Vec::with_capacity(SAMPLES);
        let mut with_deadline = Vec::with_capacity(SAMPLES);

        for _ in 0..SAMPLES + 3 {
            with_tasks(|tasks| tasks.clear_deadline(handle));
            let started = Instant::now();
            std::hint::black_box(run_checkpoints(handle, iterations));
            without_deadline.push(started.elapsed().as_nanos() as f64);

            with_tasks(|tasks| {
                assert_eq!(tasks.arm_deadline(handle, deadline), TimerResult::Armed);
            });
            let started = Instant::now();
            std::hint::black_box(run_checkpoints(handle, iterations));
            with_deadline.push(started.elapsed().as_nanos() as f64);
        }

        with_tasks(|tasks| tasks.clear_deadline(handle));
        with_tasks(|tasks| {
            tasks.remove(handle);
        });
        without_deadline.drain(..3);
        with_deadline.drain(..3);
        let count = iterations as f64;
        let without_ns = median(&mut without_deadline) / count;
        let with_ns = median(&mut with_deadline) / count;
        println!(
            "samples={SAMPLES} checkpoints_per_sample={iterations} without_deadline_ns={without_ns:.3} with_deadline_ns={with_ns:.3} overhead_ns={:.3} ratio={:.3}",
            with_ns - without_ns,
            with_ns / without_ns,
        );
    }

    fn nearest_rank(values: &[u128], numerator: usize, denominator: usize) -> u128 {
        let mut sorted = values.to_vec();
        sorted.sort_unstable();
        let rank = sorted
            .len()
            .saturating_mul(numerator)
            .div_ceil(denominator)
            .saturating_sub(1)
            .min(sorted.len() - 1);
        sorted[rank]
    }

    fn process_cpu_time() -> Option<Duration> {
        #[cfg(unix)]
        {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            // SAFETY: `getrusage` initializes the supplied `rusage` on success.
            if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
                return None;
            }
            // SAFETY: The successful call above initialized `usage`.
            let usage = unsafe { usage.assume_init() };
            let seconds = u64::try_from(usage.ru_utime.tv_sec)
                .unwrap_or(0)
                .saturating_add(u64::try_from(usage.ru_stime.tv_sec).unwrap_or(0));
            let micros = u64::try_from(usage.ru_utime.tv_usec)
                .unwrap_or(0)
                .saturating_add(u64::try_from(usage.ru_stime.tv_usec).unwrap_or(0));
            Some(Duration::from_secs(seconds).saturating_add(Duration::from_micros(micros)))
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    fn queue_benchmark_row(
        case: &str,
        task_count: usize,
        samples: &[QueueBenchObservation],
    ) -> String {
        let durations = samples
            .iter()
            .map(|sample| sample.elapsed.as_nanos() / sample.iterations as u128)
            .collect::<Vec<_>>();
        let median_ns = nearest_rank(&durations, 1, 2);
        let p95_ns = nearest_rank(&durations, 95, 100);
        let min_ns = *durations.iter().min().expect("benchmark samples");
        let max_ns = *durations.iter().max().expect("benchmark samples");
        let cpu_durations = samples
            .iter()
            .filter_map(|sample| {
                sample
                    .cpu_elapsed
                    .map(|elapsed| elapsed.as_nanos() / sample.iterations as u128)
            })
            .collect::<Vec<_>>();
        let (median_cpu_ns, cpu_to_wall_ratio) = if cpu_durations.is_empty() {
            ("-".to_owned(), "-".to_owned())
        } else {
            let median_cpu_ns = nearest_rank(&cpu_durations, 1, 2);
            let ratio = if median_ns == 0 {
                0.0
            } else {
                median_cpu_ns as f64 / median_ns as f64
            };
            (median_cpu_ns.to_string(), format!("{ratio:.3}"))
        };
        let operations_per_second = if median_ns == 0 {
            0.0
        } else {
            task_count as f64 * 1_000_000_000.0 / median_ns as f64
        };
        let high_water = samples
            .iter()
            .filter_map(|sample| sample.high_water)
            .max()
            .map_or_else(|| "-".to_owned(), |value| value.to_string());
        let queue_bytes = samples
            .iter()
            .filter_map(|sample| sample.queue_bytes)
            .max()
            .map_or_else(|| "-".to_owned(), |value| value.to_string());
        let polls_per_sample = samples.first().expect("benchmark samples").polls_per_sample;
        let iterations_per_sample = samples.first().expect("benchmark samples").iterations;
        format!(
            "p1-queue,{case},{task_count},{iterations_per_sample},{},{median_ns},{median_cpu_ns},{cpu_to_wall_ratio},{p95_ns},{min_ns},{max_ns},{operations_per_second:.3},{polls_per_sample},{high_water},{queue_bytes}",
            durations.len()
        )
    }

    #[derive(Clone, Copy)]
    enum QueueBenchmarkOperation {
        Enqueue,
        Dequeue,
        Wake,
    }

    fn queue_benchmark_iterations(task_count: usize) -> usize {
        (10_000 / task_count).clamp(1, 1_000)
    }

    fn run_queue_primitive_benchmark(
        operation: QueueBenchmarkOperation,
        task_count: usize,
        iterations: usize,
    ) -> QueueBenchObservation {
        let mut batches = (0..iterations)
            .map(|_| {
                let mut table = TaskTable::with_queue_capacity(task_count);
                let handles = (0..task_count)
                    .map(|_| insert_queue_task(&mut table))
                    .collect::<Vec<_>>();
                match operation {
                    QueueBenchmarkOperation::Enqueue => {}
                    QueueBenchmarkOperation::Dequeue => {
                        for handle in &handles {
                            assert_eq!(table.enqueue_first(*handle), ScheduleResult::Enqueued);
                        }
                    }
                    QueueBenchmarkOperation::Wake => {
                        for handle in &handles {
                            table.record_mut(*handle).expect("benchmark task").state =
                                TaskState::Waiting;
                        }
                    }
                }
                (table, handles)
            })
            .collect::<Vec<_>>();

        let cpu_started = process_cpu_time();
        let started = Instant::now();
        for (table, handles) in &mut batches {
            match operation {
                QueueBenchmarkOperation::Enqueue => {
                    for handle in handles {
                        std::hint::black_box(table.enqueue_first(*handle));
                    }
                }
                QueueBenchmarkOperation::Dequeue => {
                    for _ in 0..task_count {
                        std::hint::black_box(table.dequeue_next());
                    }
                }
                QueueBenchmarkOperation::Wake => {
                    for handle in handles {
                        std::hint::black_box(table.publish_wake(*handle));
                    }
                }
            }
        }
        let elapsed = started.elapsed();
        let cpu_elapsed = cpu_started
            .zip(process_cpu_time())
            .map(|(start, end)| end.saturating_sub(start));
        let high_water = batches
            .iter()
            .map(|(table, _)| table.queue_high_water)
            .max()
            .expect("benchmark batch");
        let queue_bytes = batches
            .iter()
            .map(|(table, _)| table.runnable.capacity() * std::mem::size_of::<i64>())
            .max()
            .expect("benchmark batch");
        assert_eq!(high_water, task_count);
        for (table, _) in &mut batches {
            if matches!(operation, QueueBenchmarkOperation::Dequeue) {
                assert_eq!(table.dequeue_next(), None);
            }
        }
        QueueBenchObservation {
            elapsed,
            cpu_elapsed,
            iterations,
            high_water: Some(high_water),
            queue_bytes: Some(queue_bytes),
            polls_per_sample: 0,
        }
    }

    fn benchmark_ready_tasks(
        task_count: usize,
        warmups: usize,
        samples: usize,
    ) -> Vec<QueueBenchObservation> {
        let iterations = queue_benchmark_iterations(task_count);
        let total_tasks = task_count * iterations;
        measure_queue_bench(warmups, samples, || {
            let payload = [0_u8; 8];
            let handles = (0..total_tasks)
                .map(|_| unsafe {
                    scatto_rt_task_new(
                        benchmark_ready as *const () as usize,
                        payload.as_ptr(),
                        payload.len(),
                        8,
                        0,
                    )
                })
                .collect::<Vec<_>>();
            let mut outputs = vec![0_i64; total_tasks];
            let cpu_started = process_cpu_time();
            let started = Instant::now();
            for (handle, output) in handles.iter().zip(outputs.iter_mut()) {
                assert_eq!(
                    unsafe {
                        scatto_rt_task_await(
                            *handle,
                            output as *mut i64 as *mut u8,
                            0,
                            std::mem::size_of::<i64>(),
                        )
                    },
                    0
                );
            }
            let elapsed = started.elapsed();
            let cpu_elapsed = cpu_started
                .zip(process_cpu_time())
                .map(|(start, end)| end.saturating_sub(start));
            assert!(outputs.iter().all(|output| *output == 7));
            QueueBenchObservation {
                elapsed,
                cpu_elapsed,
                iterations,
                high_water: None,
                queue_bytes: None,
                polls_per_sample: total_tasks,
            }
        })
    }

    fn benchmark_pending_wake_cycles(
        task_count: usize,
        warmups: usize,
        samples: usize,
    ) -> Vec<QueueBenchObservation> {
        let iterations = queue_benchmark_iterations(task_count);
        let total_tasks = task_count * iterations;
        measure_queue_bench(warmups, samples, || {
            let payload = [0_u8; 16];
            let handles = (0..total_tasks)
                .map(|_| unsafe {
                    scatto_rt_task_new(
                        benchmark_pending_then_ready as *const () as usize,
                        payload.as_ptr(),
                        payload.len(),
                        8,
                        0,
                    )
                })
                .collect::<Vec<_>>();
            let mut outputs = vec![0_i64; total_tasks];
            let cpu_started = process_cpu_time();
            let started = Instant::now();
            for (handle, output) in handles.iter().zip(outputs.iter_mut()) {
                assert_eq!(
                    unsafe {
                        scatto_rt_task_await(
                            *handle,
                            output as *mut i64 as *mut u8,
                            8,
                            std::mem::size_of::<i64>(),
                        )
                    },
                    0
                );
            }
            let elapsed = started.elapsed();
            let cpu_elapsed = cpu_started
                .zip(process_cpu_time())
                .map(|(start, end)| end.saturating_sub(start));
            assert!(outputs.iter().all(|output| *output == 7));
            QueueBenchObservation {
                elapsed,
                cpu_elapsed,
                iterations,
                high_water: None,
                queue_bytes: None,
                polls_per_sample: total_tasks * 2,
            }
        })
    }

    #[test]
    #[ignore = "release-only P1 runnable queue benchmark"]
    fn p1_queue_benchmarks() {
        let _guard = test_lock();
        const WARMUPS: usize = 3;
        const SAMPLES: usize = 20;
        let mut rows = vec![
            "suite,case,n,iterations_per_sample,samples,median_ns_per_operation,median_cpu_ns_per_operation,cpu_to_wall_ratio,p95_ns_per_operation,min_ns_per_operation,max_ns_per_operation,operations_per_second,polls_per_sample,queue_high_water,vecdeque_capacity_bytes_per_batch"
                .to_owned(),
        ];

        for task_count in [1, 1_000, 10_000] {
            let iterations = queue_benchmark_iterations(task_count);
            for (case, operation) in [
                ("queue-enqueue", QueueBenchmarkOperation::Enqueue),
                ("queue-dequeue", QueueBenchmarkOperation::Dequeue),
                ("queue-wake", QueueBenchmarkOperation::Wake),
            ] {
                let samples = measure_queue_bench(WARMUPS, SAMPLES, || {
                    run_queue_primitive_benchmark(operation, task_count, iterations)
                });
                rows.push(queue_benchmark_row(case, task_count, &samples));
            }
        }

        for task_count in [1, 1_000, 10_000] {
            let samples = benchmark_ready_tasks(task_count, WARMUPS, SAMPLES);
            rows.push(queue_benchmark_row(
                "ready-task-await",
                task_count,
                &samples,
            ));
        }

        let pending = benchmark_pending_wake_cycles(1_000, WARMUPS, SAMPLES);
        rows.push(queue_benchmark_row("pending-wake-requeue", 1_000, &pending));

        let output = rows.join("\n") + "\n";
        print!("{output}");
        if let Ok(path) = std::env::var("SCATTO_QUEUE_BENCH_OUTPUT") {
            std::fs::write(path, output).expect("write queue benchmark evidence");
        }
    }
}
