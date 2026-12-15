use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::syscall::{self, TrapFrame};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    string::String,
    sync::Arc,
    vec::Vec,
};
use plane9_fs::{Namespace, Path};
use spin::Mutex;
use x86_64::{
    instructions::interrupts::{self, without_interrupts},
    registers::control::{Cr3, Cr3Flags},
};

use crate::{
    arch::gdt,
    fs::File,
    memory::{self, space::AddressSpace},
    task::switch::switch,
    time,
};

mod sleep;
mod switch;

pub use sleep::{sleep, sleep_until, wake_expired};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Running,
    Blocked,
    Dead,
}

pub type Fd = usize;

const TIME_SLICE: u64 = time::TICKS_PER_SECOND / 100;

#[derive(Clone, Default)]
pub struct FdTable {
    table: Vec<Option<Arc<File>>>,
}

impl FdTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts `file` in the lowest free descriptor.
    pub fn insert(&mut self, file: File) -> Fd {
        self.insert_shared(Arc::new(file))
    }

    fn insert_shared(&mut self, file: Arc<File>) -> Fd {
        if let Some(fd) = self.table.iter().position(Option::is_none) {
            self.table[fd] = Some(file);
            return fd;
        }
        self.table.push(Some(file));
        self.table.len() - 1
    }

    fn insert_shared_at(&mut self, fd: Fd, file: Arc<File>) {
        if self.table.len() <= fd {
            self.table.resize(fd + 1, None);
        }
        self.table[fd] = Some(file);
    }

    /// Release the table's lock before using the file: reads can block.
    pub fn get(&self, fd: Fd) -> Option<Arc<File>> {
        self.table.get(fd)?.clone()
    }

    /// Puts `file` at `fd`, closing what was there.
    pub fn set(&mut self, fd: Fd, file: File) {
        if self.table.len() <= fd {
            self.table.resize(fd + 1, None);
        }
        self.table[fd] = Some(Arc::new(file));
    }

    pub fn remove(&mut self, fd: Fd) -> Option<Arc<File>> {
        self.table.get_mut(fd)?.take()
    }

    /// Duplicates the file descriptor `fd` to the lowest free descriptor, returning it.
    pub fn dup(&mut self, fd: Fd) -> Option<Fd> {
        let file = self.get(fd)?;
        Some(self.insert_shared(file))
    }

    /// Makes `to` the same open file as `from`, closing what `to` held.
    pub fn dup_to(&mut self, from: Fd, to: Fd) -> Option<()> {
        let file = self.get(from)?;
        if self.table.len() <= to {
            self.table.resize(to + 1, None);
        }
        self.table[to] = Some(file);
        Some(())
    }

    /// Open descriptors, in order.
    pub fn fds(&self) -> impl Iterator<Item = (Fd, &Arc<File>)> {
        self.table
            .iter()
            .enumerate()
            .filter_map(|(fd, file)| Some((fd, file.as_ref()?)))
    }

    pub fn clone_with_fdmap(&self, fdmap: &[(u64, u64)]) -> Self {
        let mut new = Self::new();
        for &(from, to) in fdmap {
            if let Some(file) = self.get(from as usize) {
                new.insert_shared_at(to as usize, file);
            }
        }
        new
    }
}

/// Which resources a child shares with its parent; the others are copied.
#[derive(Debug, Clone, Copy, Default)]
pub struct Share {
    pub fds: bool,
    pub ns: bool,
    pub cwd: bool,
}

/// What a task owns, as opposed to what the scheduler needs to run it.
#[derive(Clone)]
struct Resources {
    fds: Arc<Mutex<FdTable>>,
    /// Copy-on-write, so readers take a snapshot instead of holding the lock.
    ns: Arc<Mutex<Arc<Namespace>>>,
    cwd: Arc<Mutex<Path>>,
}

impl Resources {
    fn new() -> Self {
        Self {
            fds: Arc::new(Mutex::new(FdTable::new())),
            ns: Arc::new(Mutex::new(Arc::new(Namespace::new()))),
            cwd: Arc::new(Mutex::new(Path::root())),
        }
    }

    fn fork(&self, share: Share) -> Self {
        Self {
            fds: fork(&self.fds, share.fds),
            ns: fork(&self.ns, share.ns),
            cwd: fork(&self.cwd, share.cwd),
        }
    }
}

fn fork<T: Clone>(res: &Arc<Mutex<T>>, share: bool) -> Arc<Mutex<T>> {
    if share {
        res.clone()
    } else {
        Arc::new(Mutex::new(res.lock().clone()))
    }
}

pub struct Task {
    rsp: u64,
    state: State,
    _stack: Option<Box<[u8]>>,
    /// Loaded into the TSS's `rsp0` while the task runs; `None` for the boot stack.
    stack_top: Option<u64>,
    entry: Option<Box<dyn FnOnce() + Send>>,

    parent: Option<u64>,
    name: String,
    res: Resources,
    /// Set by `kill`; the task exits at its next voluntary switch.
    killed: bool,
    space: Option<Arc<AddressSpace>>,
}

/// A snapshot of a task, for `/proc`.
#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: u64,
    pub parent: Option<u64>,
    pub name: String,
    pub state: State,
}

struct Scheduler {
    tasks: BTreeMap<u64, Box<Task>>,
    current: u64,
    ready: VecDeque<u64>,
    next_id: u64,
    slice_start: u64,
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
                stack_top: None,
                entry: None,
                parent: None,
                name: String::from("kernel"),
                res: Resources::new(),
                killed: false,
                space: None,
            }),
        );
        Self {
            tasks,
            current: 0,
            ready: VecDeque::new(),
            next_id: 1,
            slice_start: time::ticks(),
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
        if let Some(top) = next_task.stack_top {
            gdt::set_kernel_stack(top);
        }
        let pml4 = next_task
            .space
            .as_ref()
            .map_or_else(memory::kernel_pml4, |s| s.pml4());
        if Cr3::read().0 != pml4 {
            unsafe { Cr3::write(pml4, Cr3Flags::empty()) };
        }
        self.slice_start = time::ticks();
        Some((old, next_task.rsp))
    }

    /// Takes dead tasks out; drop them after releasing the lock, since closing
    /// their files can wake other tasks.
    fn reap(&mut self) -> Vec<Box<Task>> {
        let dead: Vec<u64> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.state == State::Dead)
            .map(|(&id, _)| id)
            .collect();
        dead.iter().filter_map(|id| self.tasks.remove(id)).collect()
    }
}

static SCHEDULER: spin::Mutex<Option<Scheduler>> = spin::Mutex::new(None);

pub fn init() {
    without_interrupts(|| *SCHEDULER.lock() = Some(Scheduler::new()));

    // Spawns a background task that yields the CPU when there is nothing to run.
    // This is necessary because the scheduler will not yield the CPU if there are
    // no ready tasks, which would cause the system to hang.
    let idle = spawn("idle", || {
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
    IDLE.store(idle, Ordering::Relaxed);
}

static IDLE: AtomicU64 = AtomicU64::new(u64::MAX);

const STACK_SIZE: usize = 64 * 1024; // debug builds use big stack frames

/// Returns the stack, its top and the initial `rsp` for `switch`.
fn new_stack() -> (Box<[u8]>, u64, u64) {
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
    (stack, top, sp as u64)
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

/// Spawns a child of the current task with copies of its resources. Returns its id.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> u64 {
    spawn_with(name, Share::default(), f)
}

/// Like `spawn`, sharing the resources `share` picks with the parent instead of copying them.
pub fn spawn_with(name: &str, share: Share, f: impl FnOnce() + Send + 'static) -> u64 {
    // Copied outside the scheduler lock, which is never taken while holding a resource's.
    let res = resources().fork(share);
    spawn_task(name, res, f)
}

/// Like `spawn`, with `fds` as the child's open files instead of a copy of the parent's.
pub fn spawn_with_fds(name: &str, fds: FdTable, f: impl FnOnce() + Send + 'static) -> u64 {
    let parent = resources();
    let res = Resources {
        fds: Arc::new(Mutex::new(fds)),
        ns: fork(&parent.ns, false),
        cwd: fork(&parent.cwd, false),
    };
    spawn_task(name, res, f)
}

type Stack = (Box<[u8]>, u64, u64); // memory, top, initial rsp

fn new_user_stack(frame: &TrapFrame) -> Option<Stack> {
    let mut stack = Vec::new();
    stack.try_reserve_exact(STACK_SIZE).ok()?;
    stack.resize(STACK_SIZE, 0u8);
    let mut stack = stack.into_boxed_slice();
    let top = (stack.as_mut_ptr() as u64 + STACK_SIZE as u64) & !0xf;
    let frame_ptr = (top - size_of::<TrapFrame>() as u64) as *mut TrapFrame;
    unsafe { frame_ptr.write(*frame) };
    let mut sp = frame_ptr as *mut u64;
    let mut push = |value: u64| unsafe {
        sp = sp.sub(1);
        sp.write(value);
    };
    push(syscall::return_to_user as *const () as u64);
    for _ in 0..6 {
        push(0);
    }
    Some((stack, top, sp as u64))
}

fn insert_task(
    name: &str,
    res: Resources,
    space: Option<Arc<AddressSpace>>,
    entry: Option<Box<dyn FnOnce() + Send>>,
    (stack, top, rsp): Stack,
) -> Option<u64> {
    let task = Box::try_new(Task {
        rsp,
        state: State::Ready,
        _stack: Some(stack),
        stack_top: Some(top),
        entry,
        parent: Some(current()),
        name: String::from(name),
        res,
        killed: false,
        space,
    })
    .ok()?;
    Some(without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let s = guard.as_mut().unwrap();
        let id = s.next_id;
        s.next_id += 1;
        s.tasks.insert(id, task);
        s.ready.push_back(id);
        s.ready.reserve(s.tasks.len());
        id
    }))
}

fn spawn_task(name: &str, res: Resources, f: impl FnOnce() + Send + 'static) -> u64 {
    insert_task(name, res, None, Some(Box::new(f)), new_stack()).expect("out of memory")
}

pub fn spawn_user_with_fds(
    name: &str,
    space: Arc<AddressSpace>,
    fds: FdTable,
    frame: &TrapFrame,
) -> Option<u64> {
    let parent = resources();
    let res = Resources {
        fds: Arc::new(Mutex::new(fds)),
        ns: fork(&parent.ns, false),
        cwd: fork(&parent.cwd, false),
    };
    insert_task(name, res, Some(space), None, new_user_stack(frame)?)
}

pub fn fork_current(space: Arc<AddressSpace>, share_ns: bool, frame: &TrapFrame) -> Option<u64> {
    let res = resources().fork(Share {
        fds: false,
        ns: share_ns,
        cwd: false,
    });
    let name = info(current())?.name;
    insert_task(&name, res, Some(space), None, new_user_stack(frame)?)
}

/// Closes this task's files now, so pipe readers see EOF without waiting for reaping.
fn close_files() {
    let empty = Arc::new(Mutex::new(FdTable::new()));
    let old = without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let s = guard.as_mut().unwrap();
        let task = s.tasks.get_mut(&s.current).unwrap();
        core::mem::replace(&mut task.res.fds, empty)
    });
    drop(old); // outside the lock: closing can wake tasks
}

fn schedule(state: State) {
    without_interrupts(|| {
        let (target, dead) = {
            let mut guard = SCHEDULER.lock();
            let s = guard.as_mut().unwrap();
            let dead = s.reap();
            (s.switch_from(state), dead)
        };
        drop(dead);
        match target {
            Some((old, new)) => unsafe { switch(old, new) },
            None => assert!(state == State::Ready, "nothing to run"),
        }
    });
    // Only here, never on preemption: a voluntary switch holds no locks.
    if state != State::Dead && killed() {
        exit_with(KILLED);
    }
}

fn killed() -> bool {
    without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref().unwrap();
        s.tasks[&s.current].killed
    })
}

/// The exit code `wait` reports for a killed task.
pub const KILLED: i32 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillError {
    NotFound,
    /// The idle task and the boot task cannot be killed.
    Protected,
}

/// Makes `id` exit with `KILLED` the next time it yields or blocks; a blocked task is woken.
/// Values on its stack are leaked, not dropped.
pub fn kill(id: u64) -> Result<(), KillError> {
    if id == 0 || id == IDLE.load(Ordering::Relaxed) {
        return Err(KillError::Protected);
    }
    let me = without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let s = guard.as_mut().unwrap();
        let task = s.tasks.get_mut(&id).ok_or(KillError::NotFound)?;
        if task.state == State::Dead {
            return Err(KillError::NotFound);
        }
        task.killed = true;
        if task.state == State::Blocked {
            task.state = State::Ready;
            s.ready.push_back(id);
        }
        Ok(s.current == id)
    })?;
    if me {
        yield_now();
    }
    Ok(())
}

pub fn yield_now() {
    schedule(State::Ready)
}

/// Called by the timer IRQ after its EOI: switches out a task that used up its slice.
/// Skips reaping, since the interrupted task may hold locks that dropping files takes.
pub fn preempt() {
    let target = {
        let Some(mut guard) = SCHEDULER.try_lock() else {
            return;
        };
        let Some(s) = guard.as_mut() else { return };
        if time::ticks().wrapping_sub(s.slice_start) < TIME_SLICE {
            return;
        }
        s.switch_from(State::Ready)
    };
    if let Some((old, new)) = target {
        unsafe { switch(old, new) }
    }
}

static EXITS: Mutex<BTreeMap<u64, (u64, i32)>> = Mutex::new(BTreeMap::new());
static EXITED: WaitQueue = WaitQueue::new();

pub fn exit() -> ! {
    exit_with(0)
}

/// Ends the current task; its parent gets `code` from `wait`. 0 means success.
pub fn exit_with(code: i32) -> ! {
    let (id, parent) = without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref().unwrap();
        (s.current, s.tasks[&s.current].parent)
    });
    close_files();
    // Let wait observe exit only after the user address space has been released.
    drop(detach_current_space());

    // `wait` locks EXITS with interrupts off, so it must never be held preempted.
    without_interrupts(|| {
        let mut exits = EXITS.lock();
        // Nobody is left to wait for this task's children.
        exits.retain(|_, (p, _)| *p != id);
        if let Some(parent) = parent {
            exits.insert(id, (parent, code));
        }
    });
    EXITED.wake_all();
    schedule(State::Dead);
    unreachable!()
}

fn detach_current_space() -> Option<Arc<AddressSpace>> {
    without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let scheduler = guard.as_mut().unwrap();
        let task = scheduler.tasks.get_mut(&scheduler.current).unwrap();
        let space = task.space.as_ref()?;

        assert_eq!(
            Cr3::read().0,
            space.pml4(),
            "current task address space is not loaded"
        );
        unsafe { Cr3::write(memory::kernel_pml4(), Cr3Flags::empty()) };
        task.space.take()
    })
}

/// Blocks until the child `id` exits and returns its code.
/// `None` if `id` is not a child of the current task, or was already waited for.
pub fn wait(id: u64) -> Option<i32> {
    let me = current();
    EXITED.wait_until(|| {
        {
            let mut exits = EXITS.lock();
            if exits.get(&id).is_some_and(|&(parent, _)| parent == me) {
                return Some(exits.remove(&id).map(|(_, code)| code));
            }
        }
        let running = without_interrupts(|| {
            let guard = SCHEDULER.lock();
            let task = guard.as_ref()?.tasks.get(&id)?;
            Some(task.parent == Some(me) && task.state != State::Dead)
        });
        if running == Some(true) {
            None
        } else {
            Some(None)
        }
    })
}
/// Parks the current task until `wake`. Register on a queue first, with interrupts off.
pub fn block() {
    schedule(State::Blocked)
}
pub fn current() -> u64 {
    without_interrupts(|| SCHEDULER.lock().as_ref().unwrap().current)
}
fn resources() -> Resources {
    without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref().unwrap();
        s.tasks[&s.current].res.clone()
    })
}

/// A snapshot of the current task's namespace; later changes do not affect it.
pub fn namespace() -> Arc<Namespace> {
    resources().ns.lock().clone()
}

/// Like `namespace`, but `None` before `task::init`.
pub fn try_namespace() -> Option<Arc<Namespace>> {
    let ns = without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref()?;
        Some(s.tasks[&s.current].res.ns.clone())
    })?;
    Some(ns.lock().clone())
}

/// Changes the current task's namespace, and that of every task sharing it.
/// Resolve the rule's paths before calling: `f` runs under the namespace lock.
pub fn update_namespace(f: impl FnOnce(&mut Namespace)) {
    f(Arc::make_mut(&mut resources().ns.lock()))
}

pub fn update_namespace_of(id: u64, f: impl FnOnce(&mut Namespace)) -> Option<()> {
    let ns = without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref()?;
        let task = s.tasks.get(&id)?;
        Some(task.res.ns.clone())
    })?;
    f(Arc::make_mut(&mut ns.lock()));
    Some(())
}

/// The current task's open files.
pub fn fds() -> Arc<Mutex<FdTable>> {
    resources().fds
}

pub fn cwd() -> Path {
    resources().cwd.lock().clone()
}

pub fn space() -> Option<Arc<AddressSpace>> {
    without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let s = guard.as_ref()?;
        s.tasks[&s.current].space.clone()
    })
}

pub fn replace_current_space(
    new_space: Arc<AddressSpace>,
) -> Result<Arc<AddressSpace>, Arc<AddressSpace>> {
    without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let scheduler = guard.as_mut().expect("scheduler not initialized");
        let task = scheduler.tasks.get_mut(&scheduler.current).unwrap();
        let Some(old_space) = task.space.as_ref() else {
            return Err(new_space);
        };
        assert_eq!(
            Cr3::read().0,
            old_space.pml4(),
            "current task address space is not loaded"
        );

        let new_pml4 = new_space.pml4();
        let old_space = task.space.replace(new_space).unwrap();
        unsafe { Cr3::write(new_pml4, Cr3Flags::empty()) };
        Ok(old_space)
    })
}

/// Also moves every task sharing the current task's directory.
pub fn set_cwd(path: Path) {
    *resources().cwd.lock() = path;
}

pub fn resources_of(id: u64) -> Option<Resources> {
    without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let task = guard.as_ref()?.tasks.get(&id)?;
        (task.state != State::Dead).then(|| task.res.clone())
    })
}

pub fn fds_of(id: u64) -> Option<Arc<Mutex<FdTable>>> {
    Some(resources_of(id)?.fds)
}

pub fn namespace_of(id: u64) -> Option<Arc<Namespace>> {
    Some(resources_of(id)?.ns.lock().clone())
}

pub fn cwd_of(id: u64) -> Option<Path> {
    Some(resources_of(id)?.cwd.lock().clone())
}

pub fn info(id: u64) -> Option<TaskInfo> {
    without_interrupts(|| {
        let guard = SCHEDULER.lock();
        let task = guard.as_ref()?.tasks.get(&id)?;
        Some(TaskInfo {
            id,
            parent: task.parent,
            name: task.name.clone(),
            state: task.state,
        })
    })
}

/// Ids of every task alive, ascending.
pub fn ids() -> Vec<u64> {
    without_interrupts(|| match SCHEDULER.lock().as_ref() {
        Some(s) => s.tasks.keys().copied().collect(),
        None => Vec::new(),
    })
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
        without_interrupts(|| {
            loop {
                let Some(id) = self.waiters.lock().pop_front() else {
                    break;
                };
                wake(id);
            }
        });
    }
}
