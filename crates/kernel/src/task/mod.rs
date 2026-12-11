use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
};
use x86_64::instructions::interrupts::{self, without_interrupts};

use crate::task::switch::switch;

mod switch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Running,
    Blocked,
    Dead,
}

pub struct Task {
    rsp: u64,
    state: State,
    _stack: Option<Box<[u8]>>,
    entry: Option<Box<dyn FnOnce() + Send>>,
}

struct Scheduler {
    tasks: BTreeMap<u64, Box<Task>>,
    current: u64,
    ready: VecDeque<u64>,
    next_id: u64,
}

impl Scheduler {
    pub fn new() -> Self {
        let mut tasks = BTreeMap::new();
        tasks.insert(
            0,
            Box::new(Task {
                rsp: 0,
                state: State::Running,
                _stack: None,
                entry: None,
            }),
        );
        Self {
            tasks,
            current: 0,
            ready: VecDeque::new(),
            next_id: 1,
        }
    }

    fn switch_from(&mut self, state: State) -> Option<(*mut u64, u64)> {
        let next = self.ready.pop_front()?;
        let prev = core::mem::replace(&mut self.current, next);
        let prev_task = self.tasks.get_mut(&prev).unwrap();
        prev_task.state = state;
        if state == State::Ready {
            self.ready.push_back(prev);
        }
        let old = &mut prev_task.rsp as *mut u64;
        let next_task = self.tasks.get_mut(&next).unwrap();
        next_task.state = State::Running;
        Some((old, next_task.rsp))
    }

    fn reap(&mut self) {
        self.tasks.retain(|_, task| task.state != State::Dead);
    }
}

static SCHEDULER: spin::Mutex<Option<Scheduler>> = spin::Mutex::new(None);

pub fn init() {
    without_interrupts(|| *SCHEDULER.lock() = Some(Scheduler::new()));

    // Spawns a background task that yields the CPU when there is nothing to run.
    // This is necessary because the scheduler will not yield the CPU if there are
    // no ready tasks, which would cause the system to hang.
    spawn(|| {
        loop {
            interrupts::disable();
            if SCHEDULER.lock().as_ref().unwrap().ready.is_empty() {
                interrupts::enable_and_hlt(); // atomic: no IRQ can slip in between the check and hlt
            } else {
                interrupts::enable();
                yield_now();
            }
        }
    });
}

const STACK_SIZE: usize = 64 * 1024; // debug builds use big stack frames

fn new_stack() -> (Box<[u8]>, u64) {
    let mut stack = alloc::vec![0u8; STACK_SIZE].into_boxed_slice();
    let top = (stack.as_mut_ptr() as u64 + STACK_SIZE as u64) & !0xf;
    let mut sp = top as *mut u64;
    let mut push = |value: u64| unsafe {
        sp = sp.sub(1);
        sp.write(value);
    };
    push(0);
    push(task_entry as *const () as u64);
    for _ in 0..6 {
        push(0);
    }
    (stack, sp as u64)
}

/// First code a new task runs; `switch`'s `ret` lands here with interrupts off.
extern "C" fn task_entry() -> ! {
    let entry = without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let s = guard.as_mut().unwrap();
        let current = s.current;
        s.tasks.get_mut(&current).and_then(|task| task.entry.take())
    });
    interrupts::enable();
    entry.expect("task without entry")();
    exit();
}

pub fn spawn(f: impl FnOnce() + Send + 'static) {
    let (stack, rsp) = new_stack();
    without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let s = guard.as_mut().unwrap();
        let id = s.next_id;
        s.next_id += 1;
        s.tasks.insert(
            id,
            Box::new(Task {
                rsp,
                state: State::Ready,
                _stack: Some(stack),
                entry: Some(Box::new(f)),
            }),
        );
        s.ready.push_back(id);
        s.ready.reserve(s.tasks.len());
    })
}

fn schedule(state: State) {
    without_interrupts(|| {
        let target = {
            let mut guard = SCHEDULER.lock();
            let s = guard.as_mut().unwrap();
            s.reap();
            s.switch_from(state)
        };
        match target {
            Some((old, new)) => unsafe { switch(old, new) },
            None => assert!(state == State::Ready, "nothing to run"),
        }
    });
}

pub fn yield_now() {
    schedule(State::Ready)
}
pub fn exit() -> ! {
    schedule(State::Dead);
    unreachable!()
}
/// Parks the current task until `wake`. Register on a queue first, with interrupts off.
pub fn block() {
    schedule(State::Blocked)
}
pub fn current() -> u64 {
    without_interrupts(|| SCHEDULER.lock().as_ref().unwrap().current)
}

/// Safe in IRQ handlers: it never allocates.
pub fn wake(id: u64) {
    without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let Some(s) = guard.as_mut() else { return };
        if let Some(task) = s.tasks.get_mut(&id) {
            if task.state == State::Blocked {
                task.state = State::Ready;
                s.ready.push_back(id);
            }
        }
    });
}

pub struct WaitQueue {
    waiters: spin::Mutex<VecDeque<u64>>,
}

impl WaitQueue {
    pub const fn new() -> Self {
        Self {
            waiters: spin::Mutex::new(VecDeque::new()),
        }
    }

    /// Blocks until `poll` returns Some; interrupts stay off between checking and blocking.
    pub fn wait_until<T>(&self, mut poll: impl FnMut() -> Option<T>) -> T {
        let enabled = interrupts::are_enabled();
        interrupts::disable();
        let value = loop {
            if let Some(value) = poll() {
                break value;
            }
            self.waiters.lock().push_back(current());
            block();
        };
        if enabled {
            interrupts::enable();
        }
        value
    }

    /// Safe in IRQ handlers.
    pub fn wake_all(&self) {
        without_interrupts(|| loop {
            let Some(id) = self.waiters.lock().pop_front() else { break };
            wake(id);
        });
    }
}
