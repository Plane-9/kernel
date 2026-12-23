use core::time::Duration;

use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    string::String,
    vec::Vec,
};

pub type Id = u64;
pub const IDLE: Id = 0;
pub const KILLED: i32 = -1;
/// Notes past this many pending are dropped.
pub const MAX_NOTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Running,
    Blocked,
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillError {
    NotFound,
    /// The idle/boot task cannot be killed.
    Protected,
}

/// A process is its tasks: they share one id, the id of the task that started it.
pub struct Task<D> {
    pub state: State,
    /// The process that can wait for this task.
    pub parent: Option<Id>,
    process: Option<Id>,
    group: Option<Id>,
    pub name: String,
    /// The code to exit with, set by `kill`; the task exits at its next chance.
    pub killed: Option<i32>,
    pub data: D,
}

impl<D> Task<D> {
    pub fn new(name: &str, parent: Option<Id>, data: D) -> Self {
        Self {
            state: State::Ready,
            parent,
            process: None,
            group: None,
            name: String::from(name),
            killed: None,
            data,
        }
    }

    /// Makes the task a thread of `process` instead of the start of a new one.
    pub fn joining(mut self, process: Id) -> Self {
        self.process = Some(process);
        self
    }

    /// Puts the process this task starts into `group` instead of a new one.
    pub fn in_group(mut self, group: Id) -> Self {
        self.group = Some(group);
        self
    }

    pub fn process(&self) -> Id {
        self.process.unwrap_or(IDLE)
    }
}

/// What a process's tasks have in common besides their resources.
struct Process {
    parent: Option<Id>,
    /// Notes posted to a group reach every process in it.
    group: Id,
    notes: VecDeque<String>,
    /// Where the process's tasks start running a note; 0: notes kill the process.
    handler: u64,
    /// A task is running the handler, so the next notes wait.
    noting: bool,
}

impl Process {
    fn new(parent: Option<Id>, group: Id) -> Self {
        Self {
            parent,
            group,
            notes: VecDeque::new(),
            handler: 0,
            noting: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: Id,
    pub process: Id,
    pub group: Id,
    /// The parent of the task's process.
    pub parent: Option<Id>,
    pub name: String,
    pub state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub prev: Id,
    pub next: Id,
}

pub struct Scheduler<D> {
    tasks: BTreeMap<Id, Box<Task<D>>>,
    processes: BTreeMap<Id, Process>,
    current: Id,
    ready: VecDeque<Id>,
    /// child -> (parent, code), until the parent waits for it.
    exits: BTreeMap<Id, Exit>,
    next_id: Id,
    slice: Duration,
    slice_start: Duration,
}

impl<D> Scheduler<D> {
    pub fn new(boot: D, slice: Duration, now: Duration) -> Self {
        let mut task = Task::new("kernel", None, boot).joining(IDLE);
        task.state = State::Running;
        let mut tasks = BTreeMap::new();
        tasks.insert(IDLE, Box::new(task));
        let mut processes = BTreeMap::new();
        processes.insert(IDLE, Process::new(None, IDLE));
        Self {
            tasks,
            processes,
            current: IDLE,
            ready: VecDeque::new(),
            exits: BTreeMap::new(),
            next_id: 1,
            slice,
            slice_start: now,
        }
    }

    pub fn current(&self) -> Id {
        self.current
    }
    pub fn has_ready(&self) -> bool {
        !self.ready.is_empty()
    }
    pub fn get(&self, id: Id) -> Option<&Task<D>> {
        self.tasks.get(&id).map(|t| &**t)
    }
    pub fn get_mut(&mut self, id: Id) -> Option<&mut Task<D>> {
        self.tasks.get_mut(&id).map(|t| &mut **t)
    }
    pub fn current_task(&self) -> &Task<D> {
        &self.tasks[&self.current]
    }
    pub fn ids(&self) -> Vec<Id> {
        self.tasks.keys().copied().collect()
    }

    pub fn info(&self, id: Id) -> Option<TaskInfo> {
        let t = self.tasks.get(&id)?;
        Some(TaskInfo {
            id,
            process: t.process(),
            group: self
                .processes
                .get(&t.process())
                .map_or(t.process(), |p| p.group),
            parent: self.processes.get(&t.process()).and_then(|p| p.parent),
            name: t.name.clone(),
            state: t.state,
        })
    }

    pub fn insert(&mut self, mut task: Box<Task<D>>) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        if *task.process.get_or_insert(id) == id {
            let process = Process::new(task.parent, task.group.unwrap_or(id));
            self.processes.insert(id, process);
        }
        self.tasks.insert(id, task);
        self.ready.push_back(id);
        // `wake` runs in IRQs and must never allocate.
        self.ready.reserve(self.tasks.len());
        id
    }

    /// Picks the next task
    pub fn switch_from(&mut self, state: State, now: Duration) -> Option<Switch> {
        assert!(
            self.current != IDLE || state == State::Ready,
            "the idle task cannot block"
        );
        let next = match self.ready.pop_front() {
            Some(id) => id,
            None if state != State::Ready => IDLE, // current blocked or died
            None => return None,
        };
        let prev = core::mem::replace(&mut self.current, next);
        self.tasks.get_mut(&prev).unwrap().state = state;
        if state == State::Ready && prev != IDLE {
            self.ready.push_back(prev);
        }
        self.tasks.get_mut(&next).unwrap().state = State::Running;
        self.slice_start = now;
        Some(Switch { prev, next })
    }

    /// True when the timer IRQ should switch away from the current task.
    pub fn should_preempt(&self, now: Duration) -> bool {
        self.has_ready()
            && (self.current == IDLE || now.saturating_sub(self.slice_start) >= self.slice)
    }

    pub fn wake(&mut self, id: Id) {
        if let Some(task) = self.tasks.get_mut(&id)
            && task.state == State::Blocked
        {
            task.state = State::Ready;
            self.ready.push_back(id);
        }
    }

    /// Flags every task of `id`'s process and wakes the blocked ones.
    /// Returns whether the current task is one of them.
    pub fn kill(&mut self, id: Id) -> Result<bool, KillError> {
        let task = self.tasks.get(&id).ok_or(KillError::NotFound)?;
        if task.process() == IDLE {
            return Err(KillError::Protected);
        }
        if task.state == State::Dead {
            return Err(KillError::NotFound);
        }
        self.flag(task.process(), None, KILLED);
        Ok(self.current_task().killed.is_some())
    }

    /// Flags the other tasks of `id`'s process to exit with `code`, as when the process exits.
    pub fn kill_others(&mut self, id: Id, code: i32) {
        if let Some(task) = self.tasks.get(&id) {
            self.flag(task.process(), Some(id), code);
        }
    }

    fn flag(&mut self, process: Id, spare: Option<Id>, code: i32) {
        for (&id, task) in self.tasks.iter_mut() {
            if task.process() != process || Some(id) == spare || task.state == State::Dead {
                continue;
            }
            task.killed.get_or_insert(code);
            if task.state == State::Blocked {
                task.state = State::Ready;
                self.ready.push_back(id);
            }
        }
    }

    /// Takes dead tasks out
    pub fn reap(&mut self) -> Vec<Box<Task<D>>> {
        let dead: Vec<Id> = self
            .tasks
            .iter()
            .filter(|(_, t)| t.state == State::Dead)
            .map(|(&id, _)| id)
            .collect();
        let dead: Vec<_> = dead.iter().filter_map(|id| self.tasks.remove(id)).collect();
        let tasks = &self.tasks;
        self.processes
            .retain(|&process, _| tasks.values().any(|t| t.process() == process));
        dead
    }

    pub fn group_of(&self, process: Id) -> Option<Id> {
        self.processes.get(&process).map(|p| p.group)
    }

    /// Moves `process` into `group`: its own id, or a group some process is already in.
    pub fn set_group(&mut self, process: Id, group: Id) -> Result<(), KillError> {
        let exists = group == process || self.processes.values().any(|p| p.group == group);
        if process == IDLE || group == IDLE || !exists {
            return Err(KillError::Protected);
        }
        self.processes
            .get_mut(&process)
            .ok_or(KillError::NotFound)?
            .group = group;
        Ok(())
    }

    pub fn handler(&self, process: Id) -> u64 {
        self.processes.get(&process).map_or(0, |p| p.handler)
    }

    pub fn set_handler(&mut self, process: Id, handler: u64) {
        if let Some(p) = self.processes.get_mut(&process) {
            p.handler = handler;
        }
    }

    /// Gives `note` to `process`, waking one of its blocked tasks to run the handler.
    /// Without a handler the note kills the process instead.
    pub fn post(&mut self, process: Id, note: &str) -> Result<(), KillError> {
        if process == IDLE {
            return Err(KillError::Protected);
        }
        let p = self
            .processes
            .get_mut(&process)
            .ok_or(KillError::NotFound)?;
        if p.handler == 0 {
            self.flag(process, None, KILLED);
            return Ok(());
        }
        if p.notes.len() < MAX_NOTES {
            p.notes.push_back(String::from(note));
        }
        let blocked = self
            .tasks
            .iter_mut()
            .find(|(_, t)| t.process() == process && t.state == State::Blocked);
        if let Some((&id, task)) = blocked {
            task.state = State::Ready;
            self.ready.push_back(id);
        }
        Ok(())
    }

    pub fn post_group(&mut self, group: Id, note: &str) -> usize {
        let members: Vec<Id> = self
            .processes
            .iter()
            .filter(|(_, p)| p.group == group)
            .map(|(&id, _)| id)
            .collect();
        members
            .iter()
            .filter(|&&process| self.post(process, note).is_ok())
            .count()
    }

    /// The next note for task `id` to run, with the handler to run it on.
    pub fn take_note(&mut self, id: Id) -> Option<(u64, String)> {
        let process = self.tasks.get(&id)?.process();
        let p = self.processes.get_mut(&process)?;
        if p.noting || p.handler == 0 {
            return None;
        }
        let note = p.notes.pop_front()?;
        p.noting = true;
        Some((p.handler, note))
    }

    /// The handler of `id`'s process is done with its note.
    pub fn noted(&mut self, id: Id) {
        if let Some(t) = self.tasks.get(&id)
            && let Some(p) = self.processes.get_mut(&t.process())
        {
            p.noting = false;
        }
    }

    /// Whether task `id` should stop waiting: it was killed, or a note waits to be run.
    pub fn interrupted(&self, id: Id) -> bool {
        let Some(t) = self.tasks.get(&id) else {
            return false;
        };
        t.killed.is_some()
            || self
                .processes
                .get(&t.process())
                .is_some_and(|p| p.handler != 0 && !p.noting && !p.notes.is_empty())
    }

    /// The process of task `id`, which its children belong to.
    fn process_of(&self, id: Id) -> Id {
        self.tasks.get(&id).map_or(id, |t| t.process())
    }

    fn has_live_task(&self, process: Id, except: Id) -> bool {
        self.tasks
            .iter()
            .any(|(&id, t)| id != except && t.process() == process && t.state != State::Dead)
    }

    pub fn record_exit(&mut self, id: Id, code: i32) {
        let process = self.process_of(id);
        if !self.has_live_task(process, id) {
            self.exits.retain(|_, exit| exit.parent != process);
        }
        // A dead parent can never wait, so a record for it would stay forever.
        if let Some(parent) = self.tasks[&id].parent
            && self.has_live_task(parent, id)
        {
            let exit = Exit {
                parent,
                code,
                is_process: process == id,
                group: self.group_of(process).unwrap_or(process),
            };
            self.exits.insert(id, exit);
        }
    }

    /// Children the process of `parent` can still wait for: running, or exited and not yet
    /// waited for.
    pub fn children(&self, parent: Id) -> Vec<Id> {
        let parent = self.process_of(parent);
        let running = self
            .tasks
            .iter()
            .filter(|(_, t)| t.parent == Some(parent) && t.state != State::Dead)
            .map(|(&id, _)| id);
        let exited = self
            .exits
            .iter()
            .filter(|(_, exit)| exit.parent == parent)
            .map(|(&id, _)| id);
        let mut ids: Vec<Id> = running.chain(exited).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn poll_wait(&mut self, me: Id, id: Id) -> Option<Option<i32>> {
        let me = self.process_of(me);
        if self.exits.get(&id).is_some_and(|exit| exit.parent == me) {
            return Some(self.exits.remove(&id).map(|exit| exit.code));
        }
        match self.tasks.get(&id) {
            Some(t) if t.parent == Some(me) && t.state != State::Dead => None,
            _ => Some(None),
        }
    }

    /// Collects one exited child of `me` that `select` matches. Threads are only
    /// matched by their id, so waiting for any child does not take a join away.
    pub fn poll_children(&mut self, me: Id, select: Select) -> Children {
        let me = self.process_of(me);
        let exited = self.exits.iter().find(|&(&id, exit)| {
            exit.parent == me
                && match select {
                    Select::Child(child) => id == child,
                    Select::Group(group) => exit.is_process && exit.group == group,
                    Select::Any => exit.is_process,
                }
        });
        if let Some((&id, &Exit { code, .. })) = exited {
            self.exits.remove(&id);
            return Children::Exited(id, code);
        }
        let running = self.tasks.iter().any(|(&id, t)| {
            let process = t.process();
            t.parent == Some(me)
                && t.state != State::Dead
                && match select {
                    Select::Child(child) => id == child,
                    Select::Group(group) => process == id && self.group_of(process) == Some(group),
                    Select::Any => process == id,
                }
        });
        if running {
            Children::Running
        } else {
            Children::None
        }
    }
}

/// Which children a wait is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Select {
    Child(Id),
    Group(Id),
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Children {
    Exited(Id, i32),
    Running,
    None,
}

/// What is kept of an exited task until its parent collects it.
#[derive(Debug, Clone, Copy)]
struct Exit {
    parent: Id,
    code: i32,
    is_process: bool,
    group: Id,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn new_scheduler() -> Scheduler<()> {
        Scheduler::new((), ms(10), ms(0))
    }

    fn spawn(s: &mut Scheduler<()>, name: &str) -> Id {
        let parent = s.current();
        s.insert(Box::new(Task::new(name, Some(parent), ())))
    }

    #[test]
    fn round_robin() {
        let mut s = new_scheduler();
        let (a, b) = (spawn(&mut s, "a"), spawn(&mut s, "b"));
        assert_eq!(s.switch_from(State::Ready, ms(0)).unwrap().next, a);
        assert_eq!(s.switch_from(State::Ready, ms(1)).unwrap().next, b);
        assert_eq!(s.switch_from(State::Ready, ms(2)).unwrap().next, a);
    }

    #[test]
    fn idle_runs_only_when_nothing_else_can() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        s.switch_from(State::Ready, ms(0));
        assert_eq!(s.switch_from(State::Ready, ms(1)), None); // alone: keeps running
        assert_eq!(s.switch_from(State::Blocked, ms(2)).unwrap().next, IDLE);
        s.wake(a);
        assert!(s.should_preempt(ms(2))); // idle is preempted immediately
    }

    #[test]
    fn slice_expiry() {
        let mut s = new_scheduler();
        spawn(&mut s, "a");
        spawn(&mut s, "b");
        s.switch_from(State::Ready, ms(0));
        assert!(!s.should_preempt(ms(9)));
        assert!(s.should_preempt(ms(10)));
    }

    #[test]
    fn kill_wakes_blocked_and_protects_idle() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        s.switch_from(State::Ready, ms(0));
        s.switch_from(State::Blocked, ms(1));
        assert_eq!(s.kill(a), Ok(false));
        assert!(s.get(a).unwrap().killed.is_some());
        assert_eq!(s.kill(IDLE), Err(KillError::Protected));
    }

    #[test]
    fn killing_a_task_kills_its_process() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let thread = s.insert(Box::new(Task::new("t", Some(a), ()).joining(a)));
        let other = spawn(&mut s, "other");
        assert_eq!(s.info(thread).unwrap().process, a);

        assert_eq!(s.kill(thread), Ok(false));
        assert_eq!(s.get(a).unwrap().killed, Some(KILLED));
        assert_eq!(s.get(other).unwrap().killed, None);

        s.kill_others(other, 3);
        assert_eq!(s.get(other).unwrap().killed, None);
        let sibling = s.insert(Box::new(Task::new("s", Some(other), ()).joining(other)));
        s.kill_others(other, 3);
        assert_eq!(s.get(sibling).unwrap().killed, Some(3));
        assert_eq!(s.get(other).unwrap().killed, None);
    }

    #[test]
    fn notes_reach_groups_and_wait_for_the_handler() {
        let mut s = new_scheduler();
        let shell = spawn(&mut s, "sh");
        let job = s.insert(Box::new(Task::new("job", Some(shell), ()).in_group(shell)));
        let other = spawn(&mut s, "other");
        assert_eq!(s.group_of(job), Some(shell));
        assert_eq!(s.set_group(job, 99), Err(KillError::Protected));
        s.set_group(job, job).unwrap();

        s.set_handler(job, 0x1000);
        assert_eq!(s.post_group(job, "interrupt"), 1);
        assert!(s.interrupted(job));
        assert_eq!(s.take_note(job), Some((0x1000, String::from("interrupt"))));
        s.post(job, "second").unwrap();
        assert!(!s.interrupted(job));
        assert_eq!(s.take_note(job), None);
        s.noted(job);
        assert_eq!(
            s.take_note(job).map(|(_, note)| note),
            Some(String::from("second"))
        );

        s.post(other, "interrupt").unwrap();
        assert_eq!(s.get(other).unwrap().killed, Some(KILLED));
        assert_eq!(s.get(shell).unwrap().killed, None);
    }

    #[test]
    fn wait_reports_code_once() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        assert_eq!(s.poll_wait(IDLE, a), None);
        s.switch_from(State::Ready, ms(0));
        s.record_exit(a, 7);
        s.switch_from(State::Dead, ms(1));
        assert_eq!(s.poll_wait(IDLE, a), Some(Some(7)));
        assert_eq!(s.poll_wait(IDLE, a), Some(None));
    }

    #[test]
    fn children_lists_until_waited() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let b = spawn(&mut s, "b");
        assert_eq!(s.children(IDLE), [a, b]);
        s.switch_from(State::Ready, ms(0));
        s.record_exit(a, 0);
        s.switch_from(State::Dead, ms(1));
        s.reap();
        assert_eq!(s.children(IDLE), [a, b]);
        s.poll_wait(IDLE, a);
        assert_eq!(s.children(IDLE), [b]);
        assert!(s.children(a).is_empty());
    }

    #[test]
    fn orphan_exit_leaves_no_record() {
        let mut s = new_scheduler();
        let parent = spawn(&mut s, "parent");
        s.switch_from(State::Ready, ms(0));
        let child = spawn(&mut s, "child");
        s.record_exit(parent, 0);
        s.switch_from(State::Dead, ms(1)); // to the child
        s.reap();
        s.record_exit(child, 0);
        assert!(!s.exits.contains_key(&child));
    }

    #[test]
    fn children_belong_to_the_process() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let thread = s.insert(Box::new(Task::new("t", None, ()).joining(a)));
        let child = s.insert(Box::new(Task::new("c", Some(a), ())));
        assert_eq!(s.info(thread).unwrap().parent, Some(IDLE));
        assert_eq!(s.children(thread), [child]);
        assert_eq!(s.poll_children(thread, Select::Any), Children::Running);

        // The child outlives the thread that started the process.
        s.record_exit(a, 0);
        s.get_mut(a).unwrap().state = State::Dead;
        s.record_exit(child, 5);
        s.get_mut(child).unwrap().state = State::Dead;
        assert_eq!(
            s.poll_children(thread, Select::Any),
            Children::Exited(child, 5)
        );
    }

    #[test]
    fn unwaitable_tasks_leave_no_record() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let thread = s.insert(Box::new(Task::new("t", None, ()).joining(a)));
        s.record_exit(thread, 0);
        assert!(s.exits.is_empty());
    }

    #[test]
    fn waits_for_any_child_or_group() {
        let mut s = new_scheduler();
        let me = s.current();
        assert_eq!(s.poll_children(me, Select::Any), Children::None);
        let child = spawn(&mut s, "child");
        assert_eq!(s.poll_children(me, Select::Any), Children::Running);
        s.record_exit(child, 3);
        s.get_mut(child).unwrap().state = State::Dead;
        assert_eq!(
            s.poll_children(me, Select::Group(child + 1)),
            Children::None
        );
        assert_eq!(
            s.poll_children(me, Select::Group(child)),
            Children::Exited(child, 3)
        );
        assert_eq!(s.poll_children(me, Select::Any), Children::None);
    }
}
