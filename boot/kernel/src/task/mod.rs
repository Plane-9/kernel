use core::time::Duration;

use crate::{
    arch::{
        fpu::FpuState,
        gdt,
        syscall::{self, TrapFrame},
    },
    fs::{self, File},
    task::switch::switch,
};
use alloc::{boxed::Box, collections::VecDeque, sync::Arc, vec::Vec};
use fsp::{Credentials, FileSystemError};
use memory::{self, space::AddressSpace};
use sched::{IDLE, Switch, Task};
use spin::Mutex;
use vfs::{Namespace, Path};
use x86_64::{
    VirtAddr,
    instructions::interrupts::{self, without_interrupts},
    registers::{
        control::{Cr3, Cr3Flags},
        model_specific::FsBase,
    },
};

pub mod futex;
pub mod note;
mod sleep;
mod switch;

pub use sched::{Action, Children, End, Fd, KillError, Select, Share, State, TaskInfo};
pub use sleep::{sleep, wake_at, wake_expired};

pub type FdTable = sched::FdTable<File>;
type Resources = sched::Resources<File>;

const TIME_SLICE: Duration = Duration::from_millis(10);
const STACK_SIZE: usize = 64 * 1024;

struct Hw {
    rsp: u64,
    _stack: Option<Box<[u8]>>,
    /// Loaded into the TSS's `rsp0` while the task runs; `None` for the boot stack.
    stack_top: Option<u64>,
    entry: Option<Box<dyn FnOnce() + Send>>,
    space: Option<Arc<AddressSpace>>,
    res: Resources,
    /// The thread pointer of user code; the kernel itself never uses FS.
    fs_base: u64,
    fpu: Box<FpuState>,
}

type Sched = sched::Scheduler<Hw>;
static SCHEDULER: Mutex<Option<Sched>> = Mutex::new(None);

fn try_with<R>(f: impl FnOnce(&mut Sched) -> R) -> Option<R> {
    without_interrupts(|| SCHEDULER.lock().as_mut().map(f))
}

fn with<R>(f: impl FnOnce(&mut Sched) -> R) -> R {
    try_with(f).expect("scheduler not initialized")
}

pub fn init() {
    let boot = Hw {
        rsp: 0,
        _stack: None,
        stack_top: None,
        entry: None,
        space: None,
        res: Resources::new(),
        fs_base: 0,
        fpu: Box::new(FpuState::default()),
    };
    without_interrupts(|| *SCHEDULER.lock() = Some(Sched::new(boot, TIME_SLICE, time::uptime())));
}

/// Applies the scheduler's decision to the hardware. Returns what `switch` needs.
fn switch_from(s: &mut Sched, state: State) -> Option<(*mut u64, u64)> {
    let Switch { prev, next } = s.switch_from(state, time::uptime())?;
    let prev = &mut s.get_mut(prev).unwrap().data;
    prev.fpu.save();
    let prev_fs_base = prev.fs_base;
    let old = &mut prev.rsp as *mut u64;
    let next = &s.get(next).unwrap().data;
    next.fpu.restore();
    if next.fs_base != prev_fs_base {
        FsBase::write(VirtAddr::new(next.fs_base));
    }
    if let Some(top) = next.stack_top {
        gdt::set_kernel_stack(top);
    }
    let pml4 = next
        .space
        .as_ref()
        .map_or_else(memory::kernel_pml4, |sp| sp.pml4());
    if Cr3::read().0 != pml4 {
        unsafe { Cr3::write(pml4, Cr3Flags::empty()) };
    }
    Some((old, next.rsp))
}

fn schedule(state: State) {
    without_interrupts(|| {
        let (target, dead) = with(|s| {
            let dead = s.reap();
            (switch_from(s, state), dead)
        });
        drop(dead);
        match target {
            Some((old, new)) => unsafe { switch(old, new) },
            None => assert!(state == State::Ready, "nothing to run"),
        }
    });
    // Only here, never on preemption: a voluntary switch holds no locks. User tasks leave
    // their syscall first, so what it holds is dropped.
    if state != State::Dead && space().is_none() && killed() {
        exit_killed();
    }
}

pub fn killed() -> bool {
    with(|s| s.current_task().killed.is_some())
}

/// Ends the task as its killer decided.
pub fn exit_killed() -> ! {
    let end = with(|s| s.current_task().killed.clone());
    exit_with(end.unwrap_or(End::killed(sched::KILL_NOTE)))
}

/// Whether a wait should stop: the task was killed, or its process has a note to run.
pub fn interrupted() -> bool {
    with(|s| s.interrupted(s.current()))
}

pub fn yield_now() {
    schedule(State::Ready)
}

/// Parks the current task until `wake`. Register on a queue first, with interrupts off.
pub fn block() {
    schedule(State::Blocked)
}

/// Called by the timer IRQ after its EOI. Skips reaping, since the interrupted
/// task may hold locks that dropping files takes.
pub fn preempt() {
    let target = {
        let Some(mut guard) = SCHEDULER.try_lock() else {
            return;
        };
        let Some(s) = guard.as_mut() else { return };
        if !s.should_preempt(time::uptime()) {
            return;
        }
        switch_from(s, State::Ready)
    };
    if let Some((old, new)) = target {
        unsafe { switch(old, new) }
    }
}

/// Safe in IRQ handlers: it never allocates.
pub fn wake(id: u64) {
    let _ = try_with(|s| s.wake(id));
}

pub fn kill(id: u64) -> Result<(), KillError> {
    if with(|s| s.kill(id))? {
        yield_now();
    }
    Ok(())
}

// ---- spawning ---------------------------------------------------------------

type Stack = (Box<[u8]>, u64, u64); // memory, top, initial rsp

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

extern "C" fn task_entry() -> ! {
    let entry = with(|s| {
        let id = s.current();
        s.get_mut(id).and_then(|t| t.data.entry.take())
    });
    interrupts::enable();
    entry.expect("task without entry")();
    exit();
}

enum Start {
    Thread(u64),
    /// A new process: in the creator's group, or a group of its own.
    Process {
        new_group: bool,
    },
}

/// Whether the creator's process can wait for a new task.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Waitable {
    Yes,
    No,
}

/// User registers the switch does not keep on the stack.
struct UserRegs {
    fs_base: u64,
    fpu: FpuState,
}

impl UserRegs {
    fn fresh() -> Self {
        Self {
            fs_base: 0,
            fpu: FpuState::default(),
        }
    }

    /// The caller's floating-point state, which threads and forks carry on with.
    fn inherited(fs_base: u64) -> Self {
        Self {
            fs_base,
            fpu: FpuState::current(),
        }
    }
}

fn insert_task(
    name: &str,
    start: Start,
    waitable: Waitable,
    res: Resources,
    space: Option<Arc<AddressSpace>>,
    entry: Option<Box<dyn FnOnce() + Send>>,
    (stack, top, rsp): Stack,
    UserRegs { fs_base, fpu }: UserRegs,
    space_is_copy: bool,
) -> Option<u64> {
    let fpu = Box::try_new(fpu).ok()?;
    let hw = Hw {
        rsp,
        _stack: Some(stack),
        stack_top: Some(top),
        entry,
        space,
        res,
        fs_base,
        fpu,
    };
    let creator = with(|s| s.current_task().process());
    let forked = matches!(start, Start::Process { .. }) && space_is_copy;
    let parent = (waitable == Waitable::Yes).then_some(creator);
    let mut task = Task::new(name, parent, hw);
    let group = with(|s| s.group_of(creator));
    task = match (start, group) {
        (Start::Thread(process), _) => task.joining(process),
        // The kernel's children each lead their own group.
        (Start::Process { new_group: false }, Some(group)) if group != IDLE => task.in_group(group),
        (Start::Process { .. }, _) => task,
    };
    let task = Box::try_new(task).ok()?;
    Some(with(|s| {
        let id = s.insert(task);
        s.inherit(s.current(), id, forked);
        id
    }))
}

fn spawn_task(name: &str, res: Resources, f: impl FnOnce() + Send + 'static) -> u64 {
    let start = Start::Process { new_group: true };
    insert_task(
        name,
        start,
        Waitable::Yes,
        res,
        None,
        Some(Box::new(f)),
        new_stack(),
        UserRegs::fresh(),
        false,
    )
    .expect("out of memory")
}

pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> u64 {
    spawn_with(name, Share::default(), f)
}

pub fn spawn_with(name: &str, share: Share, f: impl FnOnce() + Send + 'static) -> u64 {
    spawn_task(name, resources().fork(share), f)
}

pub fn spawn_with_fds(name: &str, fds: FdTable, f: impl FnOnce() + Send + 'static) -> u64 {
    spawn_task(name, resources().with_fds(fds), f)
}

pub fn spawn_user_with_fds(
    name: &str,
    space: Arc<AddressSpace>,
    fds: FdTable,
    frame: &TrapFrame,
) -> Option<u64> {
    insert_task(
        name,
        Start::Process { new_group: false },
        Waitable::Yes,
        resources().with_fds(fds),
        Some(space),
        None,
        new_user_stack(frame)?,
        UserRegs::fresh(),
        false,
    )
}

pub fn fork_current(
    space: Arc<AddressSpace>,
    share: Share,
    new_group: bool,
    waitable: Waitable,
    frame: &TrapFrame,
) -> Option<u64> {
    let res = resources().fork(share);
    let name = info(current())?.name;
    // The child's memory is a copy, so its handler and thread-local storage are still there.
    let fs_base = with(|s| s.current_task().data.fs_base);
    let start = Start::Process { new_group };
    insert_task(
        &name,
        start,
        waitable,
        res,
        Some(space),
        None,
        new_user_stack(frame)?,
        UserRegs::inherited(fs_base),
        true,
    )
}

/// A new thread of the current process: it shares everything but its registers.
pub fn spawn_thread(fs_base: u64, waitable: Waitable, frame: &TrapFrame) -> Option<u64> {
    let me = info(current())?;
    insert_task(
        &me.name,
        Start::Thread(me.process),
        waitable,
        resources(),
        space(),
        None,
        new_user_stack(frame)?,
        UserRegs::inherited(fs_base),
        false,
    )
}

/// Makes `addr` the thread pointer of the current task.
pub fn set_fs_base(addr: u64) {
    with(|s| {
        let id = s.current();
        s.get_mut(id).unwrap().data.fs_base = addr;
        FsBase::write(VirtAddr::new(addr));
    });
}

/// Ends the whole process: the other tasks end the same way.
pub fn exit_process(end: End) -> ! {
    kill_others(end.clone());
    exit_with(end)
}

pub fn kill_others(end: End) {
    with(|s| s.kill_others(s.current(), end));
}

/// Makes `process` adopt the children of processes that end.
pub fn set_init(process: u64) {
    with(|s| s.set_init(process));
}

// ---- exit and wait ----------------------------------------------------------

static EXITED: WaitQueue = WaitQueue::new();

pub fn exit() -> ! {
    exit_with(End::Exited(0))
}

pub fn exit_with(end: End) -> ! {
    close_files();
    release_namespace();
    // Let wait observe exit only after the user address space has been released.
    drop(detach_current_space());
    with(|s| {
        let id = s.current();
        s.record_exit(id, end);
    });
    EXITED.wake_all();
    schedule(State::Dead);
    unreachable!()
}

fn close_files() {
    let empty = Arc::new(Mutex::new(FdTable::new()));
    let old = with(|s| {
        let id = s.current();
        core::mem::replace(&mut s.get_mut(id).unwrap().data.res.fds, empty)
    });
    drop(old);
}

/// Drops this task's hold on its namespace, so mounts only it used get detached.
fn release_namespace() {
    let empty = Arc::new(Mutex::new(Arc::new(Namespace::new())));
    let old = with(|s| {
        let id = s.current();
        core::mem::replace(&mut s.get_mut(id).unwrap().data.res.ns, empty)
    });
    drop(old);
    fs::release_unused();
}

/// `None`: still running. `Some(None)`: not our child, or already waited for.
fn try_wait(id: u64) -> Option<Option<End>> {
    with(|s| {
        let me = s.current();
        s.poll_wait(me, id)
    })
}

/// Collects a child that `select` matches, blocking while they all run unless `nohang`.
pub fn wait_children(select: Select, nohang: bool) -> Result<Children, Interrupted> {
    EXITED.wait_until(|| match with(|s| s.poll_children(s.current(), select)) {
        Children::Running if !nohang => None,
        found => Some(found),
    })
}

pub fn idle_until_exit(pid: u64) -> Option<End> {
    loop {
        interrupts::disable();
        match try_wait(pid) {
            Some(end) => {
                interrupts::enable();
                return end;
            }
            None if with(|s| s.has_ready()) => {
                interrupts::enable();
                yield_now();
            }
            None => interrupts::enable_and_hlt(),
        }
    }
}

pub fn current() -> u64 {
    with(|s| s.current())
}
fn resources() -> Resources {
    with(|s| s.current_task().data.res.clone())
}
pub fn resources_of(id: u64) -> Option<Resources> {
    with(|s| {
        let t = s.get(id)?;
        (t.state != State::Dead).then(|| t.data.res.clone())
    })
}
pub fn info(id: u64) -> Option<TaskInfo> {
    try_with(|s| s.info(id)).flatten()
}
pub fn ids() -> Vec<u64> {
    try_with(|s| s.ids()).unwrap_or_default()
}
pub fn space() -> Option<Arc<AddressSpace>> {
    try_with(|s| s.current_task().data.space.clone()).flatten()
}
pub fn fds() -> Arc<Mutex<FdTable>> {
    resources().fds
}
pub fn cwd() -> Path {
    resources().cwd.lock().clone()
}
pub fn namespace() -> Arc<Namespace> {
    resources().ns.lock().clone()
}
pub fn try_namespace() -> Option<Arc<Namespace>> {
    let ns = try_with(|s| s.current_task().data.res.ns.clone())?;
    Some(ns.lock().clone())
}
pub fn update_namespace(f: impl FnOnce(&mut Namespace)) {
    f(Arc::make_mut(&mut resources().ns.lock()))
}
pub fn update_namespace_of(id: u64, f: impl FnOnce(&mut Namespace)) -> Option<()> {
    let ns = try_with(|s| s.get(id).map(|t| t.data.res.ns.clone()))??;
    f(Arc::make_mut(&mut ns.lock()));
    Some(())
}
pub fn try_credentials() -> Option<Arc<Credentials>> {
    let cred = try_with(|s| s.current_task().data.res.cred.clone())?;
    Some(cred.lock().clone())
}
pub fn set_credentials(cred: Credentials) {
    *resources().cred.lock() = Arc::new(cred);
}
pub fn credentials_of(id: u64) -> Option<Arc<Credentials>> {
    Some(resources_of(id)?.cred.lock().clone())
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
pub fn set_cwd_of(id: u64, path: Path) -> Option<()> {
    *resources_of(id)?.cwd.lock() = path;
    Some(())
}
pub fn children_of(id: u64) -> Vec<u64> {
    try_with(|s| s.children(id)).unwrap_or_default()
}

/// Gives the current task its own descriptor table, leaving the one it shared.
pub fn unshare_fds() {
    let copy = fds().lock().clone();
    let copy = Arc::new(Mutex::new(copy));
    let old = with(|s| {
        let id = s.current();
        core::mem::replace(&mut s.get_mut(id).unwrap().data.res.fds, copy)
    });
    drop(old);
}

pub fn replace_current_space(
    new_space: Arc<AddressSpace>,
) -> Result<Arc<AddressSpace>, Arc<AddressSpace>> {
    with(|s| {
        let id = s.current();
        let hw = &mut s.get_mut(id).unwrap().data;
        let Some(old_space) = hw.space.as_ref() else {
            return Err(new_space);
        };
        assert_eq!(
            Cr3::read().0,
            old_space.pml4(),
            "current task address space is not loaded"
        );

        let new_pml4 = new_space.pml4();
        let old_space = hw.space.replace(new_space).unwrap();
        unsafe { Cr3::write(new_pml4, Cr3Flags::empty()) };
        hw.fs_base = 0;
        FsBase::write(VirtAddr::zero());
        FpuState::default().restore();
        Ok(old_space)
    })
}

fn detach_current_space() -> Option<Arc<AddressSpace>> {
    with(|s| {
        let id = s.current();
        let hw = &mut s.get_mut(id).unwrap().data;
        let space = hw.space.as_ref()?;

        assert_eq!(
            Cr3::read().0,
            space.pml4(),
            "current task address space is not loaded"
        );
        unsafe { Cr3::write(memory::kernel_pml4(), Cr3Flags::empty()) };
        hw.space.take()
    })
}

#[derive(Debug)]
pub struct Interrupted;

impl From<Interrupted> for FileSystemError {
    fn from(_: Interrupted) -> Self {
        FileSystemError::Interrupted
    }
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

    /// Blocks until `poll` returns Some, or the task is killed or has a note to run;
    /// interrupts stay off between checking and blocking.
    pub fn wait_until<T>(&self, mut poll: impl FnMut() -> Option<T>) -> Result<T, Interrupted> {
        let enabled = interrupts::are_enabled();
        interrupts::disable();
        let value = loop {
            if let Some(value) = poll() {
                break Ok(value);
            }
            if interrupted() {
                break Err(Interrupted);
            }
            self.waiters.lock().push_back(current());
            block();
        };
        if enabled {
            interrupts::enable();
        }
        value
    }

    pub fn forget(&self, id: u64) {
        without_interrupts(|| self.waiters.lock().retain(|&waiter| waiter != id));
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
