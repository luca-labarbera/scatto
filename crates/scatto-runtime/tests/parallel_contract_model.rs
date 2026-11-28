//! Test-only contract models for P4-P6.
//!
//! These models make ownership and ordering assumptions executable before any
//! source syntax or public API is enabled. They are not runtime evidence and
//! do not replace T-P08-T-P10 or C-01-C-05.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CapabilityFacts {
    share: bool,
    transfer: bool,
}

const SHAREABLE: CapabilityFacts = CapabilityFacts {
    share: true,
    transfer: true,
};

const NON_SHAREABLE: CapabilityFacts = CapabilityFacts {
    share: false,
    transfer: false,
};

#[derive(Clone, Debug)]
enum TypeNode {
    Base(CapabilityFacts),
    Composite(Vec<usize>),
    Forbidden,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CapabilityError {
    MissingConstituent { node: usize, child: usize },
    InvalidBaseFacts { node: usize },
    DidNotConverge,
}

#[derive(Debug)]
struct CapabilityModel {
    nodes: Vec<TypeNode>,
}

impl CapabilityModel {
    fn new(nodes: Vec<TypeNode>) -> Self {
        Self { nodes }
    }

    fn derive(&self) -> Result<Vec<CapabilityFacts>, CapabilityError> {
        let mut facts = self
            .nodes
            .iter()
            .enumerate()
            .map(|(node, definition)| match definition {
                TypeNode::Base(facts) => {
                    if facts.share && !facts.transfer {
                        Err(CapabilityError::InvalidBaseFacts { node })
                    } else {
                        Ok(*facts)
                    }
                }
                // Candidate policy: start at the greatest fixed point so a
                // finite recursive immutable graph is not rejected merely
                // because of a cycle. Missing definitions still fail closed.
                TypeNode::Composite(_) => Ok(SHAREABLE),
                TypeNode::Forbidden => Ok(NON_SHAREABLE),
            })
            .collect::<Result<Vec<_>, _>>()?;

        for _ in 0..=self.nodes.len() {
            let mut changed = false;
            for (node, definition) in self.nodes.iter().enumerate() {
                let TypeNode::Composite(children) = definition else {
                    continue;
                };
                let mut share = true;
                for child in children {
                    let child_facts =
                        facts
                            .get(*child)
                            .ok_or(CapabilityError::MissingConstituent {
                                node,
                                child: *child,
                            })?;
                    share &= child_facts.share;
                }
                let next = if share { SHAREABLE } else { NON_SHAREABLE };
                if facts[node] != next {
                    facts[node] = next;
                    changed = true;
                }
            }
            if !changed {
                return Ok(facts);
            }
        }
        Err(CapabilityError::DidNotConverge)
    }
}

#[test]
fn capability_fixed_point_is_cycle_safe_and_fail_closed() {
    let model = CapabilityModel::new(vec![
        TypeNode::Base(SHAREABLE),       // 0: Int/String-like scalar
        TypeNode::Forbidden,             // 1: native handle
        TypeNode::Composite(vec![0]),    // 2: immutable wrapper
        TypeNode::Composite(vec![4, 0]), // 3: recursive A
        TypeNode::Composite(vec![3]),    // 4: recursive B
        TypeNode::Composite(vec![6]),    // 5: recursive contaminated A
        TypeNode::Composite(vec![5, 1]), // 6: recursive contaminated B
    ]);
    let facts = model.derive().expect("derive capabilities");
    assert_eq!(facts[0], SHAREABLE);
    assert_eq!(facts[1], NON_SHAREABLE);
    assert_eq!(facts[2], SHAREABLE);
    assert_eq!(facts[3], SHAREABLE);
    assert_eq!(facts[4], SHAREABLE);
    assert_eq!(facts[5], NON_SHAREABLE);
    assert_eq!(facts[6], NON_SHAREABLE);
}

#[test]
fn capability_generic_substitution_fails_closed() {
    let shareable = CapabilityModel::new(vec![
        TypeNode::Base(SHAREABLE),
        TypeNode::Composite(vec![0]),
    ]);
    assert_eq!(
        shareable.derive().expect("shareable"),
        vec![SHAREABLE, SHAREABLE]
    );

    let native = CapabilityModel::new(vec![TypeNode::Forbidden, TypeNode::Composite(vec![0])]);
    assert_eq!(native.derive().expect("native"), vec![NON_SHAREABLE; 2]);

    let missing = CapabilityModel::new(vec![TypeNode::Composite(vec![1])]);
    assert_eq!(
        missing.derive(),
        Err(CapabilityError::MissingConstituent { node: 0, child: 1 })
    );
}

type GroupId = u64;
type TaskId = u64;

#[derive(Clone, Debug, Eq, PartialEq)]
enum GroupError {
    UnknownGroup(GroupId),
    GroupFull { group: GroupId, limit: usize },
    TaskAlreadyOwned(TaskId),
}

#[derive(Debug)]
struct TaskGroupModel {
    groups: BTreeMap<GroupId, Vec<TaskId>>,
    owned_tasks: BTreeSet<TaskId>,
    next_group: GroupId,
    limit: usize,
}

impl TaskGroupModel {
    fn new(limit: usize) -> Self {
        assert!(limit > 0);
        Self {
            groups: BTreeMap::new(),
            owned_tasks: BTreeSet::new(),
            next_group: 1,
            limit,
        }
    }

    fn empty(&mut self) -> GroupId {
        let group = self.next_group;
        self.next_group += 1;
        self.groups.insert(group, Vec::new());
        group
    }

    fn add(&mut self, group: GroupId, task: TaskId) -> Result<GroupId, GroupError> {
        let children = self
            .groups
            .get(&group)
            .ok_or(GroupError::UnknownGroup(group))?;
        // Candidate failure contract for the ADR: a typed limit error leaves
        // both the group and task owned/valid so the caller can recover.
        if children.len() >= self.limit {
            return Err(GroupError::GroupFull {
                group,
                limit: self.limit,
            });
        }
        if self.owned_tasks.contains(&task) {
            return Err(GroupError::TaskAlreadyOwned(task));
        }
        let mut next_children = children.clone();
        next_children.push(task);
        self.groups.remove(&group);
        let next_group = self.next_group;
        self.next_group += 1;
        self.groups.insert(next_group, next_children);
        self.owned_tasks.insert(task);
        Ok(next_group)
    }

    fn join(&mut self, group: GroupId) -> Result<Vec<TaskId>, GroupError> {
        let children = self
            .groups
            .remove(&group)
            .ok_or(GroupError::UnknownGroup(group))?;
        for task in &children {
            assert!(
                self.owned_tasks.remove(task),
                "group task ownership diverged"
            );
        }
        Ok(children)
    }
}

#[test]
fn task_group_is_affine_preserves_order_and_survives_limit_error() {
    let mut model = TaskGroupModel::new(2);
    let group = model.empty();
    let group = model.add(group, 20).expect("first");
    let group = model.add(group, 10).expect("second");
    assert_eq!(
        model.add(group, 30),
        Err(GroupError::GroupFull { group, limit: 2 })
    );
    assert_eq!(model.groups[&group], vec![20, 10]);
    assert_eq!(model.join(group).expect("join"), vec![20, 10]);
    assert_eq!(model.join(group), Err(GroupError::UnknownGroup(group)));
    assert!(model.owned_tasks.is_empty());
}

#[test]
fn task_group_rejects_double_consumption_and_task_aliasing() {
    let mut model = TaskGroupModel::new(4);
    let first = model.empty();
    let first = model.add(first, 7).expect("admit task");
    let second = model.empty();
    assert_eq!(model.add(second, 7), Err(GroupError::TaskAlreadyOwned(7)));
    assert_eq!(model.groups[&first], vec![7]);
    assert_eq!(model.join(first).expect("join"), vec![7]);
    assert_eq!(model.groups[&second], Vec::<TaskId>::new());
}

type WaitId = u64;

#[derive(Clone, Debug, Eq, PartialEq)]
enum ChannelError {
    InvalidCapacity,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SendDisposition {
    Enqueued,
    Delivered(WaitId),
    Waiting(WaitId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecvDisposition {
    Value(u64),
    Waiting(WaitId),
    End,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingSend {
    waiter: WaitId,
    value: u64,
}

#[derive(Debug)]
struct MpscModel {
    capacity: usize,
    queue: VecDeque<u64>,
    pending_senders: VecDeque<PendingSend>,
    pending_receivers: VecDeque<WaitId>,
    woken_senders: BTreeSet<WaitId>,
    closed_senders: BTreeSet<WaitId>,
    closed_receivers: BTreeSet<WaitId>,
    cancelled_senders: BTreeSet<WaitId>,
    senders_open: usize,
    receiver_open: bool,
    next_waiter: WaitId,
}

impl MpscModel {
    fn new(capacity: usize, senders: usize) -> Result<Self, ChannelError> {
        if capacity == 0 {
            return Err(ChannelError::InvalidCapacity);
        }
        Ok(Self {
            capacity,
            queue: VecDeque::new(),
            pending_senders: VecDeque::new(),
            pending_receivers: VecDeque::new(),
            woken_senders: BTreeSet::new(),
            closed_senders: BTreeSet::new(),
            closed_receivers: BTreeSet::new(),
            cancelled_senders: BTreeSet::new(),
            senders_open: senders,
            receiver_open: true,
            next_waiter: 1,
        })
    }

    fn next_waiter(&mut self) -> WaitId {
        let waiter = self.next_waiter;
        self.next_waiter += 1;
        waiter
    }

    fn duplicate_sender(&mut self) {
        self.senders_open += 1;
    }

    fn send(&mut self, value: u64) -> Result<SendDisposition, ChannelError> {
        if !self.receiver_open {
            return Err(ChannelError::Closed);
        }
        if let Some(waiter) = self.pending_receivers.pop_front() {
            return Ok(SendDisposition::Delivered(waiter));
        }
        if self.queue.len() < self.capacity {
            self.queue.push_back(value);
            return Ok(SendDisposition::Enqueued);
        }
        let waiter = self.next_waiter();
        self.pending_senders
            .push_back(PendingSend { waiter, value });
        Ok(SendDisposition::Waiting(waiter))
    }

    fn recv(&mut self) -> RecvDisposition {
        if let Some(value) = self.queue.pop_front() {
            self.admit_oldest_sender();
            return RecvDisposition::Value(value);
        }
        if !self.receiver_open {
            return RecvDisposition::Closed;
        }
        if self.senders_open == 0 {
            return RecvDisposition::End;
        }
        let waiter = self.next_waiter();
        self.pending_receivers.push_back(waiter);
        RecvDisposition::Waiting(waiter)
    }

    fn admit_oldest_sender(&mut self) {
        if self.queue.len() >= self.capacity {
            return;
        }
        let Some(pending) = self.pending_senders.pop_front() else {
            return;
        };
        self.queue.push_back(pending.value);
        self.woken_senders.insert(pending.waiter);
    }

    fn cancel_sender(&mut self, waiter: WaitId) -> bool {
        let Some(index) = self
            .pending_senders
            .iter()
            .position(|pending| pending.waiter == waiter)
        else {
            return false;
        };
        self.pending_senders.remove(index);
        self.cancelled_senders.insert(waiter);
        true
    }

    fn cancel_receiver(&mut self, waiter: WaitId) -> bool {
        let Some(index) = self
            .pending_receivers
            .iter()
            .position(|pending| *pending == waiter)
        else {
            return false;
        };
        self.pending_receivers.remove(index);
        true
    }

    fn close_receiver(&mut self) {
        if !self.receiver_open {
            return;
        }
        self.receiver_open = false;
        self.queue.clear();
        self.closed_senders
            .extend(self.pending_senders.drain(..).map(|pending| pending.waiter));
        self.closed_receivers
            .extend(self.pending_receivers.drain(..));
    }

    fn close_sender(&mut self) {
        if self.senders_open == 0 {
            return;
        }
        self.senders_open -= 1;
        if self.senders_open == 0 && self.queue.is_empty() {
            self.closed_receivers
                .extend(self.pending_receivers.drain(..));
        }
    }
}

#[test]
fn bounded_mpsc_wakes_fifo_senders_and_never_exceeds_capacity() {
    let mut channel = MpscModel::new(2, 1).expect("channel");
    assert_eq!(channel.send(1), Ok(SendDisposition::Enqueued));
    assert_eq!(channel.send(2), Ok(SendDisposition::Enqueued));
    let SendDisposition::Waiting(waiter) = channel.send(3).expect("full wait") else {
        panic!("third send must wait");
    };
    assert_eq!(channel.queue.len(), 2);
    assert_eq!(channel.recv(), RecvDisposition::Value(1));
    assert_eq!(channel.queue, VecDeque::from([2, 3]));
    assert!(channel.woken_senders.contains(&waiter));
    assert_eq!(channel.recv(), RecvDisposition::Value(2));
    assert_eq!(channel.recv(), RecvDisposition::Value(3));
    assert!(matches!(channel.recv(), RecvDisposition::Waiting(_)));
}

#[test]
fn channel_cancel_and_close_remove_registrations_and_payloads() {
    let mut channel = MpscModel::new(1, 1).expect("channel");
    channel.send(10).expect("buffer");
    let SendDisposition::Waiting(sender) = channel.send(11).expect("wait") else {
        panic!("sender waits");
    };
    assert!(channel.cancel_sender(sender));
    assert!(!channel.cancel_sender(sender));
    assert_eq!(channel.pending_senders.len(), 0);
    assert!(channel.cancelled_senders.contains(&sender));

    let receiver = match channel.recv() {
        RecvDisposition::Value(10) => channel.recv(),
        other => other,
    };
    let RecvDisposition::Waiting(receiver) = receiver else {
        panic!("receiver waits");
    };
    channel.close_receiver();
    assert_eq!(channel.send(12), Err(ChannelError::Closed));
    assert!(channel.closed_receivers.contains(&receiver));
    assert!(channel.queue.is_empty());
}

#[test]
fn last_sender_close_drains_buffered_values_then_ends() {
    let mut channel = MpscModel::new(4, 2).expect("channel");
    channel.send(1).expect("buffer");
    channel.close_sender();
    channel.duplicate_sender();
    channel.close_sender();
    channel.close_sender();
    assert_eq!(channel.recv(), RecvDisposition::Value(1));
    assert_eq!(channel.recv(), RecvDisposition::End);
}

#[test]
fn receiver_cancellation_removes_the_single_registration() {
    let mut channel = MpscModel::new(1, 1).expect("channel");
    let RecvDisposition::Waiting(waiter) = channel.recv() else {
        panic!("empty channel parks receiver");
    };
    assert!(channel.cancel_receiver(waiter));
    assert!(!channel.cancel_receiver(waiter));
    assert!(channel.pending_receivers.is_empty());
}

#[test]
fn pending_send_resolves_exactly_once_when_delivered_closed_or_cancelled() {
    let mut channel = MpscModel::new(1, 1).expect("channel");
    channel.send(1).expect("fill channel");
    let SendDisposition::Waiting(woken) = channel.send(2).expect("wait") else {
        panic!("sender waits");
    };
    let SendDisposition::Waiting(cancelled) = channel.send(3).expect("wait") else {
        panic!("sender waits");
    };
    let SendDisposition::Waiting(closed) = channel.send(4).expect("wait") else {
        panic!("sender waits");
    };

    assert_eq!(channel.recv(), RecvDisposition::Value(1));
    assert!(channel.woken_senders.contains(&woken));
    assert!(channel.cancel_sender(cancelled));
    channel.close_receiver();
    assert!(channel.closed_senders.contains(&closed));
    assert!(!channel.cancel_sender(closed));

    for waiter in [woken, cancelled, closed] {
        let outcomes = [
            channel.woken_senders.contains(&waiter),
            channel.cancelled_senders.contains(&waiter),
            channel.closed_senders.contains(&waiter),
        ];
        assert_eq!(
            outcomes.into_iter().filter(|resolved| *resolved).count(),
            1,
            "pending sender must resolve exactly once"
        );
    }
    assert!(channel.queue.is_empty());
    assert!(channel.pending_senders.is_empty());
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PlanError {
    InvalidLimit,
}

fn plan_chunks(
    items: usize,
    min_chunk_items: usize,
    max_in_flight: usize,
) -> Result<Vec<Range<usize>>, PlanError> {
    // Candidate deterministic planner, not public API: cover every item once
    // with a bounded number of nonempty contiguous chunks.
    if min_chunk_items == 0 || max_in_flight == 0 {
        return Err(PlanError::InvalidLimit);
    }
    if items == 0 {
        return Ok(Vec::new());
    }
    let target_chunks = max_in_flight.min(items);
    let chunk_size = items.div_ceil(target_chunks).max(min_chunk_items);
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < items {
        let end = (start + chunk_size).min(items);
        chunks.push(start..end);
        start = end;
    }
    Ok(chunks)
}

fn assert_chunks_cover(items: usize, chunks: &[Range<usize>]) {
    let mut next = 0;
    for chunk in chunks {
        assert_eq!(chunk.start, next);
        assert!(chunk.start < chunk.end);
        next = chunk.end;
    }
    assert_eq!(next, items);
}

#[test]
fn chunk_planner_is_deterministic_for_empty_single_and_uneven_inputs() {
    assert_eq!(plan_chunks(0, 1, 4), Ok(Vec::new()));
    assert_eq!(plan_chunks(1, 8, 4), Ok(std::iter::once(0..1).collect()));
    let chunks = plan_chunks(17, 3, 4).expect("plan");
    assert_eq!(chunks, vec![0..5, 5..10, 10..15, 15..17]);
    assert_chunks_cover(17, &chunks);
    for items in [2, 3, 31, 64, 1_001] {
        let chunks = plan_chunks(items, 1, 8).expect("plan");
        assert_chunks_cover(items, &chunks);
        assert!(chunks.len() <= 8);
    }
    assert_eq!(plan_chunks(4, 0, 2), Err(PlanError::InvalidLimit));
    assert_eq!(plan_chunks(4, 1, 0), Err(PlanError::InvalidLimit));
}

#[derive(Debug)]
struct OrderedSlots {
    slots: Vec<Option<u64>>,
    written_chunks: BTreeSet<usize>,
}

impl OrderedSlots {
    fn new(length: usize) -> Self {
        Self {
            slots: vec![None; length],
            written_chunks: BTreeSet::new(),
        }
    }

    fn write_chunk(
        &mut self,
        chunk: usize,
        range: Range<usize>,
        values: &[u64],
    ) -> Result<(), &'static str> {
        if self.written_chunks.contains(&chunk) {
            return Err("duplicate chunk publication");
        }
        if range.len() != values.len() || range.end > self.slots.len() {
            return Err("chunk shape mismatch");
        }
        if self.slots[range.clone()].iter().any(Option::is_some) {
            return Err("duplicate output slot writer");
        }
        self.written_chunks.insert(chunk);
        for (slot, value) in self.slots[range].iter_mut().zip(values) {
            *slot = Some(*value);
        }
        Ok(())
    }

    fn publish(&self) -> Option<Vec<u64>> {
        self.slots.iter().copied().collect()
    }
}

#[test]
fn ordered_outputs_publish_only_after_out_of_order_chunks_finish() {
    let chunks = plan_chunks(9, 2, 3).expect("plan");
    assert_eq!(chunks, vec![0..3, 3..6, 6..9]);
    let mut outputs = OrderedSlots::new(9);
    outputs
        .write_chunk(2, chunks[2].clone(), &[6, 7, 8])
        .expect("third");
    assert_eq!(outputs.publish(), None);
    outputs
        .write_chunk(0, chunks[0].clone(), &[0, 1, 2])
        .expect("first");
    assert_eq!(outputs.publish(), None);
    assert_eq!(
        outputs.write_chunk(2, chunks[2].clone(), &[6, 7, 8]),
        Err("duplicate chunk publication")
    );
    outputs
        .write_chunk(1, chunks[1].clone(), &[3, 4, 5])
        .expect("second");
    assert_eq!(outputs.publish(), Some((0..9).collect()));
}

#[test]
fn overlapping_output_chunk_is_rejected_without_partial_publication() {
    let mut outputs = OrderedSlots::new(4);
    outputs
        .write_chunk(0, 0..2, &[10, 11])
        .expect("first chunk");
    assert_eq!(
        outputs.write_chunk(1, 1..3, &[20, 21]),
        Err("duplicate output slot writer")
    );
    assert_eq!(outputs.slots, vec![Some(10), Some(11), None, None]);
    assert_eq!(outputs.written_chunks, BTreeSet::from([0]));
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum TryMapState {
    Pending,
    Complete(Vec<u64>),
    Failed(&'static str),
}

#[derive(Debug)]
struct TryMapModel {
    slots: Vec<Option<u64>>,
    chunks: Vec<Range<usize>>,
    issued: BTreeSet<usize>,
    outstanding: BTreeSet<usize>,
    cancelled: BTreeSet<usize>,
    first_error: Option<&'static str>,
    admission_open: bool,
}

impl TryMapModel {
    fn new(chunks: Vec<Range<usize>>) -> Self {
        let mut next = 0;
        for chunk in &chunks {
            assert_eq!(chunk.start, next);
            assert!(chunk.start < chunk.end);
            next = chunk.end;
        }
        Self {
            slots: vec![None; next],
            chunks,
            issued: BTreeSet::new(),
            outstanding: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            first_error: None,
            admission_open: true,
        }
    }

    fn admit(&mut self, chunk: usize) -> Result<(), &'static str> {
        if !self.admission_open {
            return Err("admission closed after first observed error");
        }
        if chunk >= self.chunks.len() {
            return Err("unknown chunk");
        }
        if !self.issued.insert(chunk) {
            return Err("chunk admitted twice");
        }
        self.outstanding.insert(chunk);
        Ok(())
    }

    fn complete(&mut self, chunk: usize, values: &[u64]) -> Result<(), &'static str> {
        if !self.outstanding.contains(&chunk) {
            return Err("chunk is not outstanding");
        }
        let range = self.chunks.get(chunk).ok_or("unknown chunk")?.clone();
        if range.len() != values.len() {
            return Err("chunk result shape mismatch");
        }
        if self.slots[range.clone()].iter().any(Option::is_some) {
            return Err("duplicate output slot writer");
        }
        self.outstanding.remove(&chunk);
        for (slot, value) in self.slots[range].iter_mut().zip(values) {
            *slot = Some(*value);
        }
        Ok(())
    }

    fn application_error(&mut self, chunk: usize, error: &'static str) -> Result<(), &'static str> {
        if !self.outstanding.remove(&chunk) {
            return Err("chunk is not outstanding");
        }
        if self.first_error.is_none() {
            self.first_error = Some(error);
            self.admission_open = false;
            let outstanding = std::mem::take(&mut self.outstanding);
            self.cancelled.extend(outstanding);
        }
        Ok(())
    }

    fn state(&self) -> TryMapState {
        if let Some(error) = self.first_error {
            return TryMapState::Failed(error);
        }
        self.slots
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
            .map_or(TryMapState::Pending, TryMapState::Complete)
    }
}

#[test]
fn try_map_publishes_only_a_complete_ordered_result() {
    let mut map = TryMapModel::new(vec![0..2, 2..4, 4..6]);
    map.admit(2).expect("third");
    map.admit(0).expect("first");
    map.admit(1).expect("second");
    map.complete(1, &[2, 3]).expect("second");
    assert_eq!(map.state(), TryMapState::Pending);
    map.complete(2, &[4, 5]).expect("third");
    assert_eq!(map.state(), TryMapState::Pending);
    map.complete(0, &[0, 1]).expect("first");
    assert_eq!(map.state(), TryMapState::Complete(vec![0, 1, 2, 3, 4, 5]));
}

#[test]
fn try_map_first_observed_error_closes_admission_and_cancels_outstanding_chunks() {
    let mut map = TryMapModel::new(vec![0..1, 1..2, 2..3, 3..4]);
    (0..3).for_each(|chunk| map.admit(chunk).expect("admit"));
    map.complete(1, &[1]).expect("successful chunk");
    map.application_error(2, "error in chunk 2")
        .expect("observed error");
    assert!(!map.admission_open);
    assert_eq!(map.state(), TryMapState::Failed("error in chunk 2"));
    assert_eq!(map.cancelled, BTreeSet::from([0]));
    assert_eq!(
        map.admit(3),
        Err("admission closed after first observed error")
    );
    assert_eq!(map.slots, vec![None, Some(1), None, None]);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureKind {
    Immutable,
    Affine,
    Native,
    MutableCell,
}

#[derive(Clone, Debug)]
enum CaptureNode {
    Value {
        kind: CaptureKind,
        facts: CapabilityFacts,
    },
    Nested(Vec<usize>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ClosureCaptureError {
    Rejected { path: Vec<usize>, kind: CaptureKind },
    NotShareable { path: Vec<usize> },
    Cycle { path: Vec<usize> },
    MissingNode { path: Vec<usize> },
    Effectful,
}

#[derive(Debug)]
struct ClosureCaptureModel {
    nodes: Vec<CaptureNode>,
    effectful: bool,
}

impl ClosureCaptureModel {
    fn new(nodes: Vec<CaptureNode>, effectful: bool) -> Self {
        Self { nodes, effectful }
    }

    fn validate(&self, root: usize) -> Result<(), ClosureCaptureError> {
        if self.effectful {
            return Err(ClosureCaptureError::Effectful);
        }
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        self.visit(root, &mut vec![root], &mut visiting, &mut visited)
    }

    fn visit(
        &self,
        node: usize,
        path: &mut Vec<usize>,
        visiting: &mut BTreeSet<usize>,
        visited: &mut BTreeSet<usize>,
    ) -> Result<(), ClosureCaptureError> {
        if visiting.contains(&node) {
            return Err(ClosureCaptureError::Cycle { path: path.clone() });
        }
        if visited.contains(&node) {
            return Ok(());
        }
        match self
            .nodes
            .get(node)
            .ok_or_else(|| ClosureCaptureError::MissingNode { path: path.clone() })?
        {
            CaptureNode::Value { kind, facts } => {
                if *kind != CaptureKind::Immutable {
                    return Err(ClosureCaptureError::Rejected {
                        path: path.clone(),
                        kind: *kind,
                    });
                }
                if !facts.share || !facts.transfer {
                    return Err(ClosureCaptureError::NotShareable { path: path.clone() });
                }
            }
            CaptureNode::Nested(children) => {
                visiting.insert(node);
                for child in children {
                    path.push(*child);
                    self.visit(*child, path, visiting, visited)?;
                    path.pop();
                }
                visiting.remove(&node);
            }
        }
        visited.insert(node);
        Ok(())
    }
}

#[test]
fn nested_immutable_closure_captures_are_validated_transitively() {
    let model = ClosureCaptureModel::new(
        vec![
            CaptureNode::Value {
                kind: CaptureKind::Immutable,
                facts: SHAREABLE,
            },
            CaptureNode::Value {
                kind: CaptureKind::Immutable,
                facts: SHAREABLE,
            },
            CaptureNode::Nested(vec![0, 1]),
            CaptureNode::Nested(vec![2, 0]),
        ],
        false,
    );
    assert_eq!(model.validate(3), Ok(()));
}

#[test]
fn closure_capture_validation_reports_the_recursive_rejection_path() {
    let model = ClosureCaptureModel::new(
        vec![
            CaptureNode::Value {
                kind: CaptureKind::Immutable,
                facts: SHAREABLE,
            },
            CaptureNode::Nested(vec![0, 2]),
            CaptureNode::Value {
                kind: CaptureKind::Affine,
                facts: NON_SHAREABLE,
            },
            CaptureNode::Value {
                kind: CaptureKind::Native,
                facts: NON_SHAREABLE,
            },
            CaptureNode::Value {
                kind: CaptureKind::MutableCell,
                facts: NON_SHAREABLE,
            },
            CaptureNode::Nested(vec![6]),
            CaptureNode::Nested(vec![5]),
            CaptureNode::Value {
                kind: CaptureKind::Immutable,
                facts: NON_SHAREABLE,
            },
        ],
        false,
    );
    assert_eq!(
        model.validate(1),
        Err(ClosureCaptureError::Rejected {
            path: vec![1, 2],
            kind: CaptureKind::Affine,
        })
    );
    assert_eq!(
        model.validate(3),
        Err(ClosureCaptureError::Rejected {
            path: vec![3],
            kind: CaptureKind::Native,
        })
    );
    assert_eq!(
        model.validate(4),
        Err(ClosureCaptureError::Rejected {
            path: vec![4],
            kind: CaptureKind::MutableCell,
        })
    );
    assert_eq!(
        model.validate(5),
        Err(ClosureCaptureError::Cycle {
            path: vec![5, 6, 5],
        })
    );
    assert_eq!(
        model.validate(7),
        Err(ClosureCaptureError::NotShareable { path: vec![7] })
    );

    let effectful = ClosureCaptureModel::new(
        vec![CaptureNode::Value {
            kind: CaptureKind::Immutable,
            facts: SHAREABLE,
        }],
        true,
    );
    assert_eq!(effectful.validate(0), Err(ClosureCaptureError::Effectful));
}

#[derive(Debug)]
struct ClosureEnvironment {
    captures: BTreeMap<u64, i64>,
    roots: usize,
    cancelled: bool,
}

impl ClosureEnvironment {
    fn capture(factor: i64, offset: i64) -> Self {
        Self {
            captures: BTreeMap::from([(0, factor), (1, offset)]),
            roots: 0,
            cancelled: false,
        }
    }

    fn invoke(&self, input: i64) -> Result<i64, &'static str> {
        if self.cancelled {
            return Err("callback cancelled");
        }
        let factor = self.captures.get(&0).copied().expect("factor capture");
        let offset = self.captures.get(&1).copied().expect("offset capture");
        Ok(input.wrapping_mul(factor).wrapping_add(offset))
    }

    fn acquire_root(&mut self) {
        assert!(
            !self.cancelled,
            "cancelled environment cannot be reacquired"
        );
        self.roots += 1;
    }

    fn release_root(&mut self) {
        assert!(self.roots > 0, "environment root underflow");
        self.roots -= 1;
    }

    fn cancel(&mut self) {
        assert!(!self.cancelled);
        assert_eq!(self.roots, 0, "cancel only after outstanding invocations");
        self.cancelled = true;
    }
}

#[test]
fn closure_environment_is_snapshotted_and_rooted_for_outstanding_calls() {
    let mut factor = 2;
    let offset = 5;
    let mut environment = ClosureEnvironment::capture(factor, offset);
    factor = 100;
    assert_eq!(factor, 100);
    assert_eq!(environment.invoke(3), Ok(11));
    assert_eq!(environment.captures[&0], 2);

    environment.acquire_root();
    environment.acquire_root();
    environment.release_root();
    environment.release_root();
    assert_eq!(environment.roots, 0);
    environment.cancel();
    assert_eq!(environment.invoke(3), Err("callback cancelled"));
}
