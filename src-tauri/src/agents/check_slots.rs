//! Turns for the projects' checks: how many run at once, which the user can change in Settings
//! while some run and others wait. The rules it keeps:
//!
//! - A check starts only while fewer run than the limit at that moment.
//! - A slot is given back once, when it's dropped, however its check ended.
//! - Nothing waits while there's room, and those that wait start in the order they came.
//! - A lower limit stops no check that runs: new ones wait until enough have ended.
//!
//! A semaphore can't keep the first rule: its permits can't be taken back from checks that hold
//! them, nor from one that was just handed a permit and is stopped before it starts.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// The checks that run and wait now.
struct Turns {
    limit: usize,
    running: usize,
    /// The numbers of the checks that wait, first come first.
    waiting: VecDeque<u64>,
    /// The number the next one that waits gets.
    next: u64,
}

/// Room for a number of checks at a time.
pub(super) struct CheckSlots {
    /// Never held while another lock is taken.
    turns: Mutex<Turns>,
    /// Told whenever one that waits may be able to start.
    changed: Notify,
}

/// A running check's place, given back when it's dropped.
pub(super) struct CheckSlot {
    slots: Arc<CheckSlots>,
    at_once: usize,
}

/// A waiting check's place in the queue, left when it's dropped.
struct Ticket<'a> {
    slots: &'a CheckSlots,
    number: u64,
}

impl CheckSlots {
    /// Room for `limit` checks, at least one.
    pub(super) fn new(limit: usize) -> Arc<Self> {
        let turns = Turns { limit: limit.max(1), running: 0, waiting: VecDeque::new(), next: 0 };
        Arc::new(Self { turns: Mutex::new(turns), changed: Notify::new() })
    }

    /// Let `limit` checks run at once from now on, at least one. Those that run go on.
    pub(super) fn set_limit(&self, limit: usize) {
        self.turns.lock().unwrap().limit = limit.max(1);
        self.changed.notify_waiters();
    }

    /// A slot if there's room now and nobody waits for one.
    pub(super) fn try_take(self: &Arc<Self>) -> Option<CheckSlot> {
        let mut turns = self.turns.lock().unwrap();
        let free = turns.waiting.is_empty() && turns.running < turns.limit;
        free.then(|| self.start(&mut turns))
    }

    /// Wait for a slot. Dropped before it has one, it leaves the queue.
    pub(super) async fn take(self: &Arc<Self>) -> CheckSlot {
        let ticket = {
            let mut turns = self.turns.lock().unwrap();
            let number = turns.next;
            turns.next += 1;
            turns.waiting.push_back(number);
            Ticket { slots: self, number }
        };
        loop {
            // Listening before it looks, so a change in between isn't missed.
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            {
                let mut turns = self.turns.lock().unwrap();
                if turns.waiting.front() == Some(&ticket.number) && turns.running < turns.limit {
                    turns.waiting.pop_front();
                    // The next in line may start too, which it hears once `ticket` is dropped.
                    return self.start(&mut turns);
                }
            }
            changed.await;
        }
    }

    fn start(self: &Arc<Self>, turns: &mut Turns) -> CheckSlot {
        turns.running += 1;
        CheckSlot { slots: self.clone(), at_once: turns.limit }
    }
}

impl CheckSlot {
    /// How many checks could run at once when this one started, to share the cores with.
    pub(super) fn at_once(&self) -> usize {
        self.at_once
    }
}

impl Drop for CheckSlot {
    fn drop(&mut self) {
        self.slots.turns.lock().unwrap().running -= 1;
        self.slots.changed.notify_waiters();
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.slots.turns.lock().unwrap().waiting.retain(|number| *number != self.number);
        self.slots.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Waker};
    use std::time::Duration;

    type Waiting = Pin<Box<dyn Future<Output = CheckSlot> + Send>>;

    /// A check that waits, asked once whether it can start.
    fn waiting(slots: &Arc<CheckSlots>) -> Waiting {
        let slots = slots.clone();
        let mut waiting: Waiting = Box::pin(async move { slots.take().await });
        assert!(started(&mut waiting).is_none(), "it has to wait");
        waiting
    }

    /// The slot of a check that waited, if it can start now.
    fn started(waiting: &mut Waiting) -> Option<CheckSlot> {
        match waiting.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(slot) => Some(slot),
            Poll::Pending => None,
        }
    }

    #[test]
    fn a_higher_limit_starts_waiting_checks_at_once_in_the_order_they_came() {
        let slots = CheckSlots::new(1);
        let first = slots.try_take().unwrap();
        let (mut second, mut third, mut fourth) = (waiting(&slots), waiting(&slots), waiting(&slots));
        slots.set_limit(3);
        assert!(started(&mut third).is_none(), "the second goes first");
        let second = started(&mut second).unwrap();
        let third = started(&mut third).unwrap();
        assert!(started(&mut fourth).is_none(), "three at most");
        assert_eq!((first.at_once(), second.at_once(), third.at_once()), (1, 3, 3), "each shares the cores as the limit was when it started");
        drop(first);
        assert!(started(&mut fourth).is_some());
    }

    #[test]
    fn a_lower_limit_leaves_running_checks_and_starts_none_until_enough_ended() {
        let slots = CheckSlots::new(3);
        let mut running: Vec<CheckSlot> = (0..3).map(|_| slots.try_take().unwrap()).collect();
        let mut next = waiting(&slots);
        slots.set_limit(1);
        for _ in 0..2 {
            running.pop();
            assert!(started(&mut next).is_none(), "{} still run", running.len());
            assert!(slots.try_take().is_none());
        }
        running.pop();
        let slot = started(&mut next).unwrap();
        assert_eq!(slot.at_once(), 1);
        drop(slot);
        assert!(slots.try_take().is_some(), "and its slot came back");
    }

    #[test]
    fn a_new_check_never_passes_one_that_waits() {
        let slots = CheckSlots::new(1);
        let running = slots.try_take().unwrap();
        let mut first = waiting(&slots);
        drop(running);
        assert!(slots.try_take().is_none(), "the free slot is the waiting one's");
        assert!(started(&mut first).is_some());
    }

    #[test]
    fn a_check_stopped_while_it_waits_leaves_its_turn_to_the_next() {
        let slots = CheckSlots::new(1);
        let running = slots.try_take().unwrap();
        let (first, mut second) = (waiting(&slots), waiting(&slots));
        // Stopped once the slot is free, but before it could take it.
        drop(running);
        drop(first);
        let slot = started(&mut second).unwrap();
        drop(slot);
        let turns = slots.turns.lock().unwrap();
        assert!(turns.running == 0 && turns.waiting.is_empty());
    }

    #[test]
    fn a_limit_lowered_as_a_slot_comes_free_holds_for_the_one_that_waits() {
        let slots = CheckSlots::new(2);
        let (first, second) = (slots.try_take().unwrap(), slots.try_take().unwrap());
        let mut next = waiting(&slots);
        drop(first);
        slots.set_limit(1);
        assert!(started(&mut next).is_none(), "one runs, which is all that may now");
        drop(second);
        assert!(started(&mut next).is_some());
    }

    #[test]
    fn no_limit_lets_nothing_run() {
        let slots = CheckSlots::new(0);
        assert!(slots.try_take().is_some());
        slots.set_limit(0);
        assert!(slots.try_take().is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn many_checks_end_and_stop_while_the_limit_changes_and_every_slot_comes_back() {
        let slots = CheckSlots::new(2);
        let done = Arc::new(AtomicUsize::new(0));
        let checks: Vec<_> = (0..200)
            .map(|number| {
                let (slots, done) = (slots.clone(), done.clone());
                tokio::spawn(async move {
                    // Some are stopped while they wait.
                    let patience = if number % 5 == 0 { Duration::from_micros(200) } else { Duration::from_mins(1) };
                    if let Ok(slot) = tokio::time::timeout(patience, slots.take()).await {
                        assert!(slot.at_once() <= 6);
                        tokio::time::sleep(Duration::from_micros(300)).await;
                    } else {
                        assert_eq!(number % 5, 0, "a check was left waiting");
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                })
            })
            .collect();
        for limit in [1, 6, 2, 4, 1, 3].into_iter().cycle() {
            if done.load(Ordering::Relaxed) == checks.len() {
                break;
            }
            slots.set_limit(limit);
            tokio::time::sleep(Duration::from_micros(500)).await;
        }
        for check in checks {
            check.await.unwrap();
        }
        let turns = slots.turns.lock().unwrap();
        assert!(turns.running == 0 && turns.waiting.is_empty(), "{} run, {} wait", turns.running, turns.waiting.len());
    }
}
