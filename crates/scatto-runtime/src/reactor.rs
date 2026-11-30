//! Bounded ingress for native I/O completions (M4.3a groundwork).
//!
//! A reactor thread performs blocking network work and posts a completion
//! here; the managed poll never blocks and later drains the queue. Posting does
//! not touch the task table or claim the managed thread, so any thread may post
//! while the managed thread drains and settles the matching task under a
//! generation check. The scheduler integration is a later M4.3a slice; this
//! module is the thread-safe handoff primitive.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Maximum completions held before the reactor must retry.
pub const MAX_COMPLETIONS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    /// Task handle the completion targets. Zero is rejected.
    pub handle: i64,
    /// Task generation observed when the request was submitted. Zero rejected.
    pub generation: u32,
    /// Adapter-defined outcome code; the adapter maps it to `HttpError`.
    pub status: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostError {
    /// The queue is at [`MAX_COMPLETIONS`].
    Full,
    /// `handle` or `generation` was zero.
    InvalidTarget,
}

/// A bounded, thread-safe completion queue.
///
/// The managed runtime uses one process-global instance; tests use local
/// instances so they never share state.
pub struct ReactorInbox {
    queue: Mutex<VecDeque<Completion>>,
    pending: AtomicBool,
    available: Condvar,
}

/// Process-global inbox shared by the managed runtime and the network adapter.
///
/// Posting is thread-safe and never touches the task table; the managed thread
/// drains it under `with_tasks`.
pub(crate) static GLOBAL_INBOX: ReactorInbox = ReactorInbox::new();

impl Default for ReactorInbox {
    fn default() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            pending: AtomicBool::new(false),
            available: Condvar::new(),
        }
    }
}

impl ReactorInbox {
    pub const fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            pending: AtomicBool::new(false),
            available: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Completion>> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Posts one completion. Safe to call from any thread.
    pub fn post(&self, completion: Completion) -> Result<(), PostError> {
        if completion.handle == 0 || completion.generation == 0 {
            return Err(PostError::InvalidTarget);
        }
        let mut queue = self.lock();
        if queue.len() >= MAX_COMPLETIONS {
            return Err(PostError::Full);
        }
        queue.push_back(completion);
        self.pending.store(true, Ordering::Release);
        self.available.notify_all();
        Ok(())
    }

    /// Drains at most `limit` completions in post order into `out`.
    ///
    /// Returns how many were moved. Clears the pending flag when the queue is
    /// emptied.
    pub fn drain(&self, limit: usize, out: &mut Vec<Completion>) -> usize {
        let mut queue = self.lock();
        let mut moved = 0;
        while moved < limit {
            let Some(completion) = queue.pop_front() else {
                break;
            };
            out.push(completion);
            moved += 1;
        }
        if queue.is_empty() {
            self.pending.store(false, Ordering::Release);
        }
        moved
    }

    pub fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Waits until a completion is posted or the bounded timeout expires.
    ///
    /// This is used by the top-level await loop, not by a managed task poll.
    pub(crate) fn wait_for_post(&self, timeout: Duration) {
        let queue = self.lock();
        if queue.is_empty() {
            let _ = self
                .available
                .wait_timeout(queue, timeout)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completion(handle: i64, generation: u32) -> Completion {
        Completion {
            handle,
            generation,
            status: 0,
        }
    }

    #[test]
    fn posts_drain_in_order_and_clear_the_pending_flag() {
        let inbox = ReactorInbox::new();
        assert!(!inbox.has_pending());
        inbox.post(completion(1, 1)).unwrap();
        inbox.post(completion(2, 1)).unwrap();
        assert!(inbox.has_pending());
        assert_eq!(inbox.len(), 2);

        let mut drained = Vec::new();
        assert_eq!(inbox.drain(8, &mut drained), 2);
        assert_eq!(drained, vec![completion(1, 1), completion(2, 1)]);
        assert!(!inbox.has_pending());
        assert!(inbox.is_empty());
    }

    #[test]
    fn drain_respects_the_limit_and_keeps_the_rest() {
        let inbox = ReactorInbox::new();
        for handle in 1..=3 {
            inbox.post(completion(handle, 1)).unwrap();
        }
        let mut drained = Vec::new();
        assert_eq!(inbox.drain(2, &mut drained), 2);
        assert!(inbox.has_pending());
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox.drain(2, &mut drained), 1);
        assert_eq!(drained.len(), 3);
    }

    #[test]
    fn rejects_zero_targets_and_full_queues() {
        let inbox = ReactorInbox::new();
        assert_eq!(inbox.post(completion(0, 1)), Err(PostError::InvalidTarget));
        assert_eq!(inbox.post(completion(1, 0)), Err(PostError::InvalidTarget));
        for _ in 0..MAX_COMPLETIONS {
            inbox.post(completion(7, 1)).unwrap();
        }
        assert_eq!(inbox.post(completion(7, 1)), Err(PostError::Full));
    }

    #[test]
    fn accepts_posts_from_a_foreign_thread() {
        let inbox: &'static ReactorInbox = Box::leak(Box::new(ReactorInbox::new()));
        let worker = std::thread::spawn(move || {
            for handle in 1..=5 {
                inbox.post(completion(handle, 3)).unwrap();
            }
        });
        worker.join().unwrap();
        let mut drained = Vec::new();
        assert_eq!(inbox.drain(16, &mut drained), 5);
        assert_eq!(drained.len(), 5);
        assert!(drained.iter().all(|completion| completion.generation == 3));
    }
}
