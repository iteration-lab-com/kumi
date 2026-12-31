//! A gate with a fixed number of slots and a first-come, first-served line in front of it.
//! The server uses one to bound how many requests run at once, and the SQLite driver uses a
//! one-slot gate so that writers queue in order instead of polling the database lock.
//!
//! A slot that is held for microseconds costs less than waking the thread that gets it next.
//! A holder of such a slot can say that it is about to give it back (`wake_next`): the first
//! in line then wakes while the holder finishes, and takes the slot without a pause between.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::Thread;
use std::time::{Duration, Instant};

struct Waiter {
    thread: Thread,
    /// `WAITING`, `NEXT` or `GRANTED`.
    state: Arc<AtomicU8>,
}

thread_local! {
    /// Reusable waiter handle for this thread so contended `Gate::enter` allocates nothing.
    static LOCAL_WAITER: RefCell<(Thread, Arc<AtomicU8>)> = RefCell::new((std::thread::current(), Arc::new(AtomicU8::new(WAITING))));
}

const WAITING: u8 = 0;
/// Told that the slot is about to be given back to it (`Gate::wake_next`).
const NEXT: u8 = 1;
const GRANTED: u8 = 2;

/// High bit of `Gate::avail`: set whenever the slow path has waiters or is inspecting the line.
const HAS_WAITERS: usize = 1 << (usize::BITS - 1);

/// How long a waiter that was told it is next stays awake for the slot. If the holder takes
/// longer than this after all, the waiter goes back to sleep and is woken like any other.
const AWAKE: Duration = Duration::from_micros(50);

struct State {
    /// Non-empty only while free slots are 0: a slot that is given back goes straight to the head of the line.
    line: VecDeque<Waiter>,
}

pub struct Gate {
    /// Lower bits: currently free slots. High bit (`HAS_WAITERS`): slow-path / waiting line active.
    avail: AtomicUsize,
    state: Mutex<State>,
}

/// A slot in a gate, given back when dropped.
pub struct Slot<'a>(&'a Gate);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.leave();
    }
}

impl Gate {
    pub fn new(slots: usize) -> Gate {
        let free = slots.max(1) & !HAS_WAITERS;
        Gate { avail: AtomicUsize::new(free), state: Mutex::new(State { line: VecDeque::new() }) }
    }

    /// True when at least one other thread is currently waiting in line for a slot.
    #[inline]
    pub fn has_waiters(&self) -> bool {
        (self.avail.load(Ordering::Relaxed) & HAS_WAITERS) != 0
    }

    /// Take a slot, waiting in line for at most `timeout`. False when the wait timed out.
    /// Every `true` must be matched by one `leave`.
    pub fn enter(&self, timeout: Duration) -> bool {
        // Lock-free fast path: free slot available and no one waiting in line.
        let mut cur = self.avail.load(Ordering::Acquire);
        loop {
            if cur == 0 || (cur & HAS_WAITERS) != 0 {
                break;
            }
            match self.avail.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(next) => cur = next,
            }
        }
        let state = {
            let mut g = self.state.lock().unwrap();
            // Mark slow path active so concurrent `leave` calls take the lock rather than
            // returning a slot behind our back.
            let prev = self.avail.fetch_or(HAS_WAITERS, Ordering::AcqRel) | HAS_WAITERS;
            if g.line.is_empty() && (prev & !HAS_WAITERS) > 0 {
                // A slot freed up while we were acquiring the lock; claim it and clear HAS_WAITERS.
                let mut cur = prev;
                loop {
                    let next = (cur & !HAS_WAITERS) - 1;
                    match self.avail.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                        Ok(_) => return true,
                        Err(v) => cur = v,
                    }
                }
            }
            let (thread, state) = LOCAL_WAITER.with(|cell| {
                let pair = cell.borrow_mut();
                if Arc::strong_count(&pair.1) == 1 {
                    pair.1.store(WAITING, Ordering::Relaxed);
                    (pair.0.clone(), pair.1.clone())
                } else {
                    (pair.0.clone(), Arc::new(AtomicU8::new(WAITING)))
                }
            });
            g.line.push_back(Waiter { thread, state: state.clone() });
            state
        };
        if timeout.is_zero() {
            if state.load(Ordering::Acquire) == GRANTED {
                return true;
            }
            let mut g = self.state.lock().unwrap();
            if state.load(Ordering::Acquire) == GRANTED {
                return true;
            }
            g.line.retain(|w| !Arc::ptr_eq(&w.state, &state));
            if g.line.is_empty() {
                self.avail.fetch_and(!HAS_WAITERS, Ordering::Release);
            }
            return false;
        }
        let mut deadline: Option<Instant> = None;
        let mut awake_until: Option<Instant> = None;
        loop {
            match state.load(Ordering::Acquire) {
                GRANTED => return true,
                NEXT => {
                    let now = Instant::now();
                    if now < *awake_until.get_or_insert(now + AWAKE) {
                        for _ in 0..32 {
                            if state.load(Ordering::Relaxed) == GRANTED {
                                return true;
                            }
                            std::hint::spin_loop();
                        }
                        continue;
                    }
                }
                _ => {}
            }
            let left = match deadline {
                None => {
                    deadline = Some(Instant::now() + timeout);
                    timeout
                }
                Some(dl) => match dl.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
                    Some(d) => d,
                    None => break,
                },
            };
            std::thread::park_timeout(left);
        }
        // Timed out, unless the slot was handed over in the meantime.
        let mut g = self.state.lock().unwrap();
        if state.load(Ordering::Acquire) == GRANTED {
            return true;
        }
        g.line.retain(|w| !Arc::ptr_eq(&w.state, &state));
        if g.line.is_empty() {
            self.avail.fetch_and(!HAS_WAITERS, Ordering::Release);
        }
        false
    }

    pub fn leave(&self) {
        // Lock-free fast path: nobody waiting in line.
        let mut cur = self.avail.load(Ordering::Acquire);
        loop {
            if (cur & HAS_WAITERS) != 0 {
                break;
            }
            match self.avail.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(next) => cur = next,
            }
        }
        let mut g = self.state.lock().unwrap();
        match g.line.pop_front() {
            Some(w) => {
                if g.line.is_empty() {
                    self.avail.fetch_and(!HAS_WAITERS, Ordering::Release);
                }
                w.state.store(GRANTED, Ordering::Release);
                drop(g);
                w.thread.unpark();
            }
            None => {
                let mut cur = self.avail.load(Ordering::Acquire);
                loop {
                    let next = (cur & !HAS_WAITERS) + 1;
                    match self.avail.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                        Ok(_) => return,
                        Err(v) => cur = v,
                    }
                }
            }
        }
    }

    /// The holder of a slot is about to give it back: wake the first in line now, so that
    /// the slot passes to a thread that is already running. That thread stays awake for at
    /// most `AWAKE`. The order of the line does not change, and nothing happens when nobody
    /// waits or the first in line was told already.
    pub fn wake_next(&self) {
        if (self.avail.load(Ordering::Acquire) & HAS_WAITERS) == 0 {
            return;
        }
        let first = {
            let g = self.state.lock().unwrap();
            let Some(first) = g.line.front() else { return };
            if first.state.compare_exchange(WAITING, NEXT, Ordering::AcqRel, Ordering::Acquire).is_err() {
                return;
            }
            first.thread.clone()
        };
        first.unpark();
    }

    /// `enter`, with the slot given back when the returned value is dropped.
    pub fn hold(&self, timeout: Duration) -> Option<Slot<'_>> {
        self.enter(timeout).then(|| Slot(self))
    }

    /// How many callers are waiting in line.
    pub fn waiting(&self) -> usize {
        if (self.avail.load(Ordering::Acquire) & HAS_WAITERS) == 0 {
            return 0;
        }
        self.state.lock().unwrap().line.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn failing_to_hold_a_slot_does_not_release_someone_elses() {
        let gate = Gate::new(1);
        let held = gate.hold(Duration::ZERO).unwrap();
        assert!(gate.hold(Duration::ZERO).is_none());
        assert!(gate.hold(Duration::ZERO).is_none());
        drop(held);
        assert!(gate.hold(Duration::ZERO).is_some());
    }

    #[test]
    fn never_more_inside_than_slots_and_everyone_gets_through() {
        let gate = Arc::new(Gate::new(3));
        let inside = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..24)
            .map(|_| {
                let (gate, inside, most) = (gate.clone(), inside.clone(), most.clone());
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        let _slot = gate.hold(Duration::from_secs(30)).expect("a slot");
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        std::hint::spin_loop();
                        inside.fetch_sub(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert!(most.load(Ordering::SeqCst) <= 3);
        assert_eq!(gate.waiting(), 0);
        assert_eq!(gate.avail.load(Ordering::Acquire), 3);
    }

    #[test]
    fn a_wait_times_out_and_leaves_the_line() {
        let gate = Gate::new(1);
        assert!(gate.enter(Duration::ZERO));
        assert!(!gate.enter(Duration::from_millis(20)));
        assert_eq!(gate.waiting(), 0);
        gate.leave();
        assert!(gate.enter(Duration::ZERO));
    }

    #[test]
    fn slots_are_handed_over_in_arrival_order() {
        let gate = Arc::new(Gate::new(1));
        let order = Arc::new(Mutex::new(Vec::new()));
        assert!(gate.enter(Duration::ZERO));
        let mut threads = Vec::new();
        for i in 0..5 {
            let (g, o) = (gate.clone(), order.clone());
            threads.push(std::thread::spawn(move || {
                assert!(g.enter(Duration::from_secs(30)));
                o.lock().unwrap().push(i);
                g.leave();
            }));
            while gate.waiting() <= i {
                std::thread::yield_now();
            }
        }
        gate.leave();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn telling_the_first_in_line_changes_neither_the_order_nor_who_holds_the_slot() {
        let gate = Arc::new(Gate::new(1));
        let order = Arc::new(Mutex::new(Vec::new()));
        let inside = Arc::new(AtomicUsize::new(0));
        // Nobody waits: nothing to tell.
        gate.wake_next();
        assert!(gate.enter(Duration::ZERO));
        let mut threads = Vec::new();
        for i in 0..4 {
            let (g, o, n) = (gate.clone(), order.clone(), inside.clone());
            threads.push(std::thread::spawn(move || {
                assert!(g.enter(Duration::from_secs(30)));
                assert_eq!(n.fetch_add(1, Ordering::SeqCst), 0, "two holders of one slot");
                o.lock().unwrap().push(i);
                // Each holder tells the next one before it leaves, as a writer does.
                g.wake_next();
                n.fetch_sub(1, Ordering::SeqCst);
                g.leave();
            }));
            while gate.waiting() <= i {
                std::thread::yield_now();
            }
        }
        // Told once, told twice, and then kept waiting far longer than it stays awake:
        // the first in line still has no slot, and still gets it first.
        gate.wake_next();
        gate.wake_next();
        std::thread::sleep(Duration::from_millis(20));
        assert!(order.lock().unwrap().is_empty());
        assert_eq!(gate.waiting(), 4);
        gate.leave();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
        assert_eq!(gate.avail.load(Ordering::Acquire), 1);
    }

    #[test]
    fn a_waiter_that_was_told_it_is_next_can_still_time_out() {
        let gate = Gate::new(1);
        assert!(gate.enter(Duration::ZERO));
        std::thread::scope(|s| {
            let waiter = s.spawn(|| gate.enter(Duration::from_millis(40)));
            while gate.waiting() == 0 {
                std::thread::yield_now();
            }
            gate.wake_next();
            assert!(!waiter.join().unwrap());
        });
        assert_eq!(gate.waiting(), 0);
        gate.leave();
        assert!(gate.enter(Duration::ZERO));
    }
}
