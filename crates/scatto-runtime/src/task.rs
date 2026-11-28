use std::alloc::{Layout, alloc, dealloc};
use std::ptr;
use std::sync::{Mutex, MutexGuard};

use crate::{RootEntry, runtime_failure};

const MAX_TASKS: usize = 65_536;
const MAX_TASK_PAYLOAD: usize = 1_048_576;
const MAX_POLLS_PER_AWAIT: usize = 1_000_000;

pub const TASK_STATUS_READY: i32 = 0;
pub const TASK_STATUS_PENDING: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    New,
    Running,
    Waiting,
    Complete,
    Cancelled,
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

struct TaskRecord {
    generation: u32,
    state: TaskState,
    poll: usize,
    payload: AlignedPayload,
    payload_size: usize,
    root_descriptor: usize,
    result_slot: Option<TaskResultSlot>,
}

impl TaskRecord {
    fn entry(&self) -> Option<RootEntry> {
        (self.root_descriptor != 0 && self.payload_size != 0).then_some(RootEntry {
            address: self.payload.pointer,
            descriptor: self.root_descriptor,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskResultSlot {
    output: usize,
    offset: usize,
    size: usize,
}

impl TaskResultSlot {
    fn from_parts(output: *mut u8, offset: usize, size: usize) -> Option<Self> {
        if size != 0 && output.is_null() {
            return None;
        }
        offset.checked_add(size)?;
        Some(Self {
            output: output as usize,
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

struct TaskTable {
    slots: Vec<Option<Box<TaskRecord>>>,
    generations: Vec<u32>,
    active: Vec<i64>,
    live: usize,
}

impl TaskTable {
    const fn new() -> Self {
        Self {
            slots: Vec::new(),
            generations: Vec::new(),
            active: Vec::new(),
            live: 0,
        }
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

    #[cfg(test)]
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

    fn remove(&mut self, handle: i64) -> Option<Box<TaskRecord>> {
        let (index, generation) = Self::slot(handle)?;
        let record = self.slots.get_mut(index)?.take()?;
        if record.generation != generation {
            self.slots[index] = Some(record);
            return None;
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

fn with_tasks<T>(operation: impl FnOnce(&mut TaskTable) -> T) -> T {
    let mut guard: MutexGuard<'static, TaskTable> = TASKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(&mut guard)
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
                poll,
                payload,
                payload_size,
                root_descriptor,
                result_slot: None,
            })
            .unwrap_or(0)
    })
}

enum PollOutcome {
    Ready,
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
            Self::Failure => 3,
            Self::Terminal => 4,
        }
    }
}

/// Polls one lazy task transition using a validated, task-bound result slot.
///
/// # Safety
///
/// A non-zero `result_size` requires `output` to reference that many writable
/// bytes. The caller must supply the same `output`, `result_offset` and
/// `result_size` on every resume for a task, and keep `output` writable until
/// the poll returns [`PollOutcome::Ready`], fails, or the task is otherwise
/// consumed.
unsafe fn poll_once(
    handle: i64,
    output: *mut u8,
    result_offset: usize,
    result_size: usize,
    resume: bool,
) -> PollOutcome {
    let started = with_tasks(|tasks| {
        let Some(record) = tasks.record_mut(handle) else {
            return Err(PollOutcome::Invalid);
        };
        match (record.state, resume) {
            (TaskState::New, false) | (TaskState::Waiting, true) => {}
            (TaskState::New | TaskState::Waiting, _) | (TaskState::Running, _) => {
                return Err(PollOutcome::Invalid);
            }
            (TaskState::Complete | TaskState::Cancelled, _) => {
                return Err(PollOutcome::Terminal);
            }
        }
        let Some(slot) = TaskResultSlot::from_parts(output, result_offset, result_size) else {
            tasks.remove(handle);
            return Err(PollOutcome::Failure);
        };
        let valid_slot = if resume {
            record.result_slot == Some(slot) && slot.is_valid_for(record.payload_size)
        } else {
            record.result_slot.is_none() && slot.is_valid_for(record.payload_size)
        };
        if !valid_slot {
            tasks.remove(handle);
            return Err(PollOutcome::Failure);
        }
        if !resume {
            record.result_slot = Some(slot);
        }
        record.state = TaskState::Running;
        Ok(())
    });
    if let Err(outcome) = started {
        return outcome;
    }

    let poll = with_tasks(|tasks| {
        if let Some(parent) = tasks.active.last().copied() {
            let Some(parent_record) = tasks.record_mut(parent) else {
                return Err(PollOutcome::Failure);
            };
            parent_record.state = TaskState::Waiting;
        }
        let Some(record) = tasks.record_mut(handle) else {
            if let Some(parent) = tasks.active.last().copied()
                && let Some(parent_record) = tasks.record_mut(parent)
            {
                parent_record.state = TaskState::Running;
            }
            return Err(PollOutcome::Invalid);
        };
        if !matches!(record.state, TaskState::Running | TaskState::Waiting) {
            if let Some(parent) = tasks.active.last().copied()
                && let Some(parent_record) = tasks.record_mut(parent)
            {
                parent_record.state = TaskState::Running;
            }
            return Err(PollOutcome::Terminal);
        }
        record.state = TaskState::Running;
        let poll = (record.poll, record.payload.as_ptr());
        tasks.active.push(handle);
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
    crate::worker::enter_task(handle);
    let status = poll_task(poll, payload);
    if !crate::worker::leave_task(handle) {
        runtime_failure("scatto runtime: task context stack underflow\n");
    }

    let (outcome, remove) = with_tasks(|tasks| {
        if tasks.active.pop() != Some(handle) {
            runtime_failure("scatto runtime: lost polling task frame\n");
        }
        if let Some(parent) = tasks.active.last().copied()
            && let Some(parent_record) = tasks.record_mut(parent)
        {
            parent_record.state = TaskState::Running;
        }
        let Some(record) = tasks.record_mut(handle) else {
            return (PollOutcome::Invalid, true);
        };
        match status {
            TASK_STATUS_READY => {
                let Some(slot) = record.result_slot else {
                    runtime_failure("scatto runtime: missing bound task result slot\n");
                };
                if slot.size > 0 {
                    debug_assert!(slot.is_valid_for(record.payload_size));
                    // SAFETY: The exact output pointer and result range were
                    // validated and bound before the first poll. Every resume
                    // repeats the same pointer and range, and the payload
                    // record remains live until after this copy.
                    unsafe {
                        ptr::copy(record.payload.as_ptr().add(slot.offset), output, slot.size);
                    }
                }
                record.state = TaskState::Complete;
                (PollOutcome::Ready, true)
            }
            TASK_STATUS_PENDING => {
                record.state = TaskState::Waiting;
                (PollOutcome::Pending, false)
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
    let mut polls = 0usize;
    let mut resume = false;
    loop {
        if polls >= MAX_POLLS_PER_AWAIT {
            with_tasks(|tasks| {
                tasks.remove(handle);
            });
            return 3;
        }
        polls += 1;
        match unsafe { poll_once(handle, output, result_offset, result_size, resume) } {
            PollOutcome::Ready => return 0,
            PollOutcome::Pending => resume = true,
            outcome => return outcome.status(),
        }
    }
}

#[unsafe(no_mangle)]
/// Cancels a task that has not started execution.
pub extern "C" fn scatto_rt_task_cancel(handle: i64) -> i32 {
    with_tasks(|tasks| {
        let Some((index, generation)) = TaskTable::slot(handle) else {
            return 1;
        };
        let Some(record) = tasks.slots.get(index).and_then(Option::as_deref) else {
            return 1;
        };
        if record.generation != generation {
            return 1;
        }
        if tasks.active.contains(&handle)
            || matches!(record.state, TaskState::Running | TaskState::Waiting)
        {
            return 2;
        }
        if record.state != TaskState::New {
            return 1;
        }
        if let Some(mut record) = tasks.slots[index].take() {
            record.state = TaskState::Cancelled;
            tasks.live = tasks.live.saturating_sub(1);
        }
        0
    })
}

#[cfg(test)]
pub(crate) fn task_state(handle: i64) -> Option<TaskState> {
    with_tasks(|tasks| tasks.record(handle).map(|record| record.state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    static RUNNING_HANDLE: AtomicI64 = AtomicI64::new(0);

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

    fn test_lock() -> MutexGuard<'static, ()> {
        crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    unsafe extern "C" fn leaves_pending_twice(frame: *mut u8) -> i32 {
        let polls = unsafe { &*(frame as *const AtomicUsize) };
        if polls.fetch_add(1, Ordering::SeqCst) < 2 {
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
    fn poll_once_returns_pending_and_requires_resume() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();

        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    false,
                )
            },
            PollOutcome::Pending
        ));
        assert_eq!(task_state(handle), Some(TaskState::Waiting));
        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    false,
                )
            },
            PollOutcome::Invalid
        ));
        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    true,
                )
            },
            PollOutcome::Pending
        ));
        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    true,
                )
            },
            PollOutcome::Ready
        ));
        assert_eq!(output, 77);
        assert_eq!(task_state(handle), None);
    }

    #[test]
    fn resumed_poll_rejects_changed_result_range() {
        let _guard = test_lock();
        let payload = [0_u8; 16];
        let handle =
            unsafe { scatto_rt_task_new(poll_address(), payload.as_ptr(), payload.len(), 8, 0) };
        let mut output = 0_i64;
        let result_offset = std::mem::size_of::<AtomicUsize>();

        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    false,
                )
            },
            PollOutcome::Pending
        ));
        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut output as *mut i64 as *mut u8,
                    result_offset + 1,
                    8,
                    true,
                )
            },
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

        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut first_output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    false,
                )
            },
            PollOutcome::Pending
        ));
        assert!(matches!(
            unsafe {
                poll_once(
                    handle,
                    &mut second_output as *mut i64 as *mut u8,
                    result_offset,
                    8,
                    true,
                )
            },
            PollOutcome::Failure
        ));
        assert_eq!(first_output, 0);
        assert_eq!(second_output, 0);
        assert_eq!(task_state(handle), None);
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
}
