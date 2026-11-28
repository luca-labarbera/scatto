#[cfg(test)]
use std::cell::Cell;
use std::cell::RefCell;
#[cfg(test)]
use std::sync::Mutex;
#[cfg(not(test))]
use std::sync::OnceLock;
use std::thread::{self, ThreadId};

use crate::RootEntry;

#[cfg(not(test))]
static MANAGED_THREAD: OnceLock<ThreadId> = OnceLock::new();

// Libtest can run each unit test on a different OS thread. The serialized test
// guard rebinds this owner only inside a managed test scope; helper threads do
// not inherit that TLS permission. The integration suite exercises the strict
// production OnceLock path.
#[cfg(test)]
static MANAGED_THREAD: Mutex<Option<ThreadId>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    static TEST_MANAGED_SCOPE: Cell<bool> = const { Cell::new(false) };
}

#[cfg(not(test))]
pub(crate) fn claim_managed_thread() {
    let current = thread::current().id();
    let owner = MANAGED_THREAD.get_or_init(|| current);
    if owner != &current {
        crate::runtime_failure("scatto runtime: managed call from a foreign thread\n");
    }
}

#[cfg(test)]
pub(crate) fn claim_managed_thread() {
    let current = thread::current().id();
    if TEST_MANAGED_SCOPE.with(Cell::get) {
        *MANAGED_THREAD
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(current);
        return;
    }
    let owner = *MANAGED_THREAD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if owner != Some(current) {
        crate::runtime_failure("scatto runtime: managed call from a foreign thread\n");
    }
}

#[cfg(test)]
pub(crate) fn begin_test_managed_scope() {
    TEST_MANAGED_SCOPE.with(|scope| scope.set(true));
    claim_managed_thread();
}

#[cfg(test)]
pub(crate) fn end_test_managed_scope() {
    TEST_MANAGED_SCOPE.with(|scope| scope.set(false));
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

struct WorkerContext {
    roots: RootStack,
    tasks: Vec<i64>,
}

impl WorkerContext {
    const fn new() -> Self {
        Self {
            roots: RootStack { frames: Vec::new() },
            tasks: Vec::new(),
        }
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
}

thread_local! {
    static WORKER: RefCell<WorkerContext> = const { RefCell::new(WorkerContext::new()) };
}

fn with_worker<T>(operation: impl FnOnce(&mut WorkerContext) -> T) -> T {
    claim_managed_thread();
    WORKER.with(|worker| operation(&mut worker.borrow_mut()))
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

pub(crate) fn root_snapshot() -> Vec<RootEntry> {
    with_worker(|worker| worker.roots.snapshot())
}

pub(crate) fn enter_task(handle: i64) {
    with_worker(|worker| worker.enter_task(handle));
}

#[cfg(test)]
pub(crate) fn current_task() -> Option<i64> {
    with_worker(|worker| worker.tasks.last().copied())
}

pub(crate) fn leave_task(handle: i64) -> bool {
    with_worker(|worker| worker.leave_task(handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_lock;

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
        enter_task(41);
        enter_task(42);

        assert!(!leave_task(41));
        assert!(leave_task(42));
        assert!(leave_task(41));
        assert!(!leave_task(41));
    }
}
