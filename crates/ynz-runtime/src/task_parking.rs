use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Wake, Waker};

use crate::live_tasks;
use crate::stuck_task_error::{StuckReport, StuckTask, WaitKind};

const PHASE_BITS: u32 = 8;
const PHASE_MASK: u64 = (1 << PHASE_BITS) - 1;
const ONE_STEP: u64 = 1 << PHASE_BITS;

const PENDING_RECEIVE: u8 = 1;
const PENDING_SEND: u8 = 2;
const PENDING_OTHER: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Phase {
    Runnable = 0,
    Polling = 1,
    WokenDuringPoll = 2,
    ParkedOnReceive = 3,
    ParkedOnSend = 4,
    ParkedOnOther = 5,
}

impl Phase {
    fn from_word(word: u64) -> Self {
        match (word & PHASE_MASK) as u8 {
            0 => Phase::Runnable,
            1 => Phase::Polling,
            2 => Phase::WokenDuringPoll,
            3 => Phase::ParkedOnReceive,
            4 => Phase::ParkedOnSend,
            _ => Phase::ParkedOnOther,
        }
    }

    fn is_parked(self) -> bool {
        matches!(
            self,
            Phase::ParkedOnReceive | Phase::ParkedOnSend | Phase::ParkedOnOther
        )
    }
}

thread_local! {
    static PENDING_REASONS: Cell<u8> = const { Cell::new(0) };
}

pub(crate) fn note_channel_receive_pending() {
    PENDING_REASONS.with(|reasons| reasons.set(reasons.get() | PENDING_RECEIVE));
}

pub(crate) fn note_channel_send_pending() {
    PENDING_REASONS.with(|reasons| reasons.set(reasons.get() | PENDING_SEND));
}

pub(crate) fn note_other_pending() {
    PENDING_REASONS.with(|reasons| reasons.set(reasons.get() | PENDING_OTHER));
}

fn take_pending_reasons() -> u8 {
    PENDING_REASONS.with(|reasons| reasons.replace(0))
}

fn parked_phase_for(reasons: u8) -> Phase {
    match reasons {
        PENDING_RECEIVE => Phase::ParkedOnReceive,
        PENDING_SEND => Phase::ParkedOnSend,
        _ => Phase::ParkedOnOther,
    }
}

pub(crate) struct TaskRecord {
    name: usize,
    word: AtomicU64,
    first_scheduler_waker: OnceLock<Waker>,
    changed_scheduler_waker_in_use: AtomicBool,
    changed_scheduler_waker: Mutex<Option<Waker>>,
}

impl TaskRecord {
    fn new(name: *const u8) -> Arc<Self> {
        Arc::new(TaskRecord {
            name: name as usize,
            word: AtomicU64::new(Phase::Runnable as u64),
            first_scheduler_waker: OnceLock::new(),
            changed_scheduler_waker_in_use: AtomicBool::new(false),
            changed_scheduler_waker: Mutex::new(None),
        })
    }

    fn change_phase(&self, decide: impl Fn(Phase) -> Option<Phase>) {
        let mut observed = self.word.load(Ordering::SeqCst);
        loop {
            let Some(next_phase) = decide(Phase::from_word(observed)) else {
                return;
            };
            let replacement = (observed & !PHASE_MASK).wrapping_add(ONE_STEP) | next_phase as u64;
            match self.word.compare_exchange_weak(
                observed,
                replacement,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return,
                Err(current) => observed = current,
            }
        }
    }

    fn mark_woken(&self) {
        self.change_phase(|phase| match phase {
            Phase::Polling => Some(Phase::WokenDuringPoll),
            parked if parked.is_parked() => Some(Phase::Runnable),
            _ => None,
        });
    }

    fn remember_scheduler_waker(&self, scheduler_waker: &Waker) {
        let first = self
            .first_scheduler_waker
            .get_or_init(|| scheduler_waker.clone());
        if first.will_wake(scheduler_waker) {
            if self.changed_scheduler_waker_in_use.load(Ordering::SeqCst) {
                *lock_ignoring_poison(&self.changed_scheduler_waker) = None;
                self.changed_scheduler_waker_in_use
                    .store(false, Ordering::SeqCst);
            }
        } else {
            *lock_ignoring_poison(&self.changed_scheduler_waker) = Some(scheduler_waker.clone());
            self.changed_scheduler_waker_in_use
                .store(true, Ordering::SeqCst);
        }
    }

    fn wake_scheduler(&self) {
        if self.changed_scheduler_waker_in_use.load(Ordering::SeqCst) {
            let changed = lock_ignoring_poison(&self.changed_scheduler_waker).clone();
            if let Some(changed) = changed {
                changed.wake();
                return;
            }
        }
        if let Some(first) = self.first_scheduler_waker.get() {
            first.wake_by_ref();
        }
    }

    fn name_text(&self) -> Option<String> {
        if self.name == 0 {
            return None;
        }
        // SAFETY: a non-null name is the static C string codegen passed to `ynz_rt_spawn`.
        Some(unsafe { crate::cstr_to_str(self.name as *const u8) }.to_owned())
    }
}

impl Wake for TaskRecord {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.mark_woken();
        self.wake_scheduler();
    }
}

const REGISTRY_SHARDS: usize = 16;

type RegistryShard = Mutex<BTreeMap<usize, Arc<TaskRecord>>>;

static REGISTRY: [RegistryShard; REGISTRY_SHARDS] =
    [const { Mutex::new(BTreeMap::new()) }; REGISTRY_SHARDS];

fn shard_of(record: &Arc<TaskRecord>) -> &'static RegistryShard {
    let address = Arc::as_ptr(record) as usize;
    &REGISTRY[(address >> 6) % REGISTRY_SHARDS]
}

fn lock_shard(
    shard: &'static RegistryShard,
) -> MutexGuard<'static, BTreeMap<usize, Arc<TaskRecord>>> {
    shard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_every_shard() -> Vec<MutexGuard<'static, BTreeMap<usize, Arc<TaskRecord>>>> {
    REGISTRY.iter().map(lock_shard).collect()
}

fn lock_ignoring_poison<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) struct TaskTracking {
    record: Arc<TaskRecord>,
    pub(crate) waker: Waker,
}

impl TaskTracking {
    pub(crate) fn register(name: *const u8) -> Self {
        let record = TaskRecord::new(name);
        lock_shard(shard_of(&record)).insert(Arc::as_ptr(&record) as usize, Arc::clone(&record));
        let waker = Waker::from(Arc::clone(&record));
        TaskTracking { record, waker }
    }

    pub(crate) fn begin_poll(&self, scheduler_waker: &Waker) {
        self.record.remember_scheduler_waker(scheduler_waker);
        take_pending_reasons();
        self.record.change_phase(|_| Some(Phase::Polling));
    }

    pub(crate) fn end_poll_pending(&self) {
        let reasons = take_pending_reasons();
        let parked_phase = parked_phase_for(reasons);
        self.record.change_phase(|phase| match phase {
            Phase::Polling => Some(parked_phase),
            Phase::WokenDuringPoll => Some(Phase::Runnable),
            _ => None,
        });
        if matches!(parked_phase, Phase::ParkedOnReceive | Phase::ParkedOnSend) {
            live_tasks::request_stuck_check();
        }
    }
}

impl Drop for TaskTracking {
    fn drop(&mut self) {
        self.record.change_phase(|_| Some(Phase::Polling));
        lock_shard(shard_of(&self.record)).remove(&(Arc::as_ptr(&self.record) as usize));
    }
}

fn words_when_all_parked_on_channels(records: &[&Arc<TaskRecord>]) -> Option<Vec<u64>> {
    let mut words = Vec::with_capacity(records.len());
    for record in records {
        let word = record.word.load(Ordering::SeqCst);
        if !matches!(
            Phase::from_word(word),
            Phase::ParkedOnReceive | Phase::ParkedOnSend
        ) {
            return None;
        }
        words.push(word);
    }
    Some(words)
}

pub(crate) fn prove_no_task_can_wake() -> Option<StuckReport> {
    let shards = lock_every_shard();
    let records: Vec<&Arc<TaskRecord>> = shards.iter().flat_map(|shard| shard.values()).collect();
    if records.is_empty() {
        return None;
    }
    let counted_before = live_tasks::counted_live();
    if counted_before != records.len() {
        return None;
    }
    let first_scan = words_when_all_parked_on_channels(&records)?;
    if live_tasks::uncounted_live() != 0 {
        return None;
    }
    let second_scan = words_when_all_parked_on_channels(&records)?;
    if first_scan != second_scan
        || live_tasks::uncounted_live() != 0
        || live_tasks::counted_live() != counted_before
    {
        return None;
    }
    let tasks = records
        .iter()
        .zip(&first_scan)
        .map(|(record, word)| StuckTask {
            name: record.name_text(),
            waiting_for: match Phase::from_word(*word) {
                Phase::ParkedOnReceive => WaitKind::Receive,
                _ => WaitKind::Send,
            },
        })
        .collect();
    Some(StuckReport { tasks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_tasks::{LiveTaskGuard, UncountedWorkGuard};

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    struct DoNothingWaker;

    impl Wake for DoNothingWaker {
        fn wake(self: Arc<Self>) {}
    }

    struct TestTask {
        tracking: TaskTracking,
        _live: LiveTaskGuard,
    }

    impl TestTask {
        fn start(name: &'static [u8]) -> Self {
            let live = LiveTaskGuard::admit().expect("admission is open in tests");
            TestTask {
                tracking: TaskTracking::register(name.as_ptr()),
                _live: live,
            }
        }

        fn park_on_receive(&self) {
            self.poll_then_park(note_channel_receive_pending);
        }

        fn park_on_send(&self) {
            self.poll_then_park(note_channel_send_pending);
        }

        fn park_on_sleep(&self) {
            self.poll_then_park(note_other_pending);
        }

        fn poll_then_park(&self, note_reason: fn()) {
            let scheduler_waker = Waker::from(Arc::new(DoNothingWaker));
            self.tracking.begin_poll(&scheduler_waker);
            note_reason();
            self.tracking.end_poll_pending();
        }

        fn wake(&self) {
            self.tracking.waker.wake_by_ref();
        }
    }

    fn start_clean() -> MutexGuard<'static, ()> {
        let held = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live_tasks::reopen();
        held
    }

    #[test]
    fn high_every_task_parked_on_a_channel_is_reported_with_its_name_and_wait() {
        let _held = start_clean();
        let receiver = TestTask::start(b"collect\0");
        let sender = TestTask::start(b"deliver\0");
        receiver.park_on_receive();
        sender.park_on_send();

        let report = prove_no_task_can_wake().expect("nothing can wake either task");

        let mut lines = report.task_lines();
        lines.sort();
        assert_eq!(
            lines,
            vec![
                "`collect` is waiting to receive a value",
                "`deliver` is waiting to send a value to a full channel",
            ]
        );
    }

    #[test]
    fn high_false_stop_when_the_last_task_to_park_just_woke_another() {
        let _held = start_clean();
        let receiver = TestTask::start(b"collect\0");
        let sender = TestTask::start(b"deliver\0");
        receiver.park_on_receive();

        sender.wake_target_then_park(&receiver);

        assert!(
            prove_no_task_can_wake().is_none(),
            "the receiver was woken and has not run yet, so it can still make progress"
        );
        receiver.park_on_receive();
        assert!(prove_no_task_can_wake().is_some());
    }

    #[test]
    fn high_false_stop_when_a_task_wakes_itself_during_its_own_poll() {
        let _held = start_clean();
        let receiver = TestTask::start(b"collect\0");
        let scheduler_waker = Waker::from(Arc::new(DoNothingWaker));
        receiver.tracking.begin_poll(&scheduler_waker);
        note_channel_receive_pending();
        receiver.wake();
        receiver.tracking.end_poll_pending();

        assert!(
            prove_no_task_can_wake().is_none(),
            "a poll that was woken while it ran is runnable again, never parked"
        );
    }

    #[test]
    fn high_false_stop_when_a_waiting_task_may_be_fed_by_a_sleeping_task() {
        let _held = start_clean();
        let receiver = TestTask::start(b"collect\0");
        let sleeper = TestTask::start(b"feed\0");
        receiver.park_on_receive();
        sleeper.park_on_sleep();

        assert!(prove_no_task_can_wake().is_none());
    }

    #[test]
    fn high_false_stop_when_work_without_a_task_record_is_still_alive() {
        let _held = start_clean();
        let receiver = TestTask::start(b"collect\0");
        receiver.park_on_receive();
        let handle_task_alive = UncountedWorkGuard::enter();
        assert!(prove_no_task_can_wake().is_none());
        drop(handle_task_alive);

        let cpu_task_alive = LiveTaskGuard::admit().expect("admission is open in tests");
        assert!(prove_no_task_can_wake().is_none());
        drop(cpu_task_alive);

        assert!(prove_no_task_can_wake().is_some());
    }

    impl TestTask {
        fn wake_target_then_park(&self, target: &TestTask) {
            let scheduler_waker = Waker::from(Arc::new(DoNothingWaker));
            self.tracking.begin_poll(&scheduler_waker);
            target.wake();
            note_channel_send_pending();
            self.tracking.end_poll_pending();
        }
    }
}
