use core::time::Duration;

use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    string::String,
    vec::Vec,
};

pub type Id = u64;
pub const IDLE: Id = 0;
/// The note of a process ended by force. No handler gets it.
pub const KILL_NOTE: &str = "kill";
/// Notes past this many pending are dropped.
pub const MAX_NOTES: usize = 32;
/// How many notes a process can set an action for.
pub const MAX_ACTIONS: usize = 32;
/// Notes that do nothing unless the process catches them.
const IGNORED_NOTES: &[&str] = &[
    "child", "winch", "urgent", "continue", "tstp", "ttin", "ttou",
];

/// How a task ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Exited(i32),
    /// The note that ended it.
    Killed(String),
}

impl End {
    pub fn killed(note: &str) -> Self {
        End::Killed(String::from(note))
    }
}

/// What a process does with a note.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Action {
    /// Runs the handler, or ends the process without one. Does nothing for a few notes.
    #[default]
    Default,
    /// Does nothing. The only action kept across exec.
    Ignore,
    /// Runs the handler, also for the notes that do nothing by default.
    Catch,
}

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
    /// How to end, set by `kill`; the task exits at its next chance.
    pub killed: Option<End>,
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
    actions: BTreeMap<String, Action>,
    /// The job the process is in. Its children are in it too, and none can leave.
    job: Option<Id>,
}

impl Process {
    fn new(parent: Option<Id>, group: Id) -> Self {
        Self {
            parent,
            group,
            notes: VecDeque::new(),
            handler: 0,
            noting: false,
            actions: BTreeMap::new(),
            job: None,
        }
    }

    fn action(&self, note: &str) -> Action {
        self.actions.get(note).copied().unwrap_or_default()
    }

    fn ignores(&self, note: &str) -> bool {
        match self.action(note) {
            Action::Default => IGNORED_NOTES.contains(&note),
            Action::Ignore => true,
            Action::Catch => self.handler == 0 && IGNORED_NOTES.contains(&note),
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
    pub job: Option<Id>,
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
    /// what is left of each ended child, until the parent waits for it.
    exits: BTreeMap<Id, Exit>,
    /// Each job in use and the job it was started in.
    jobs: BTreeMap<Id, Option<Id>>,
    /// The process that adopts orphans.
    init: Option<Id>,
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
            jobs: BTreeMap::new(),
            init: None,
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
            job: self.job_of(t.process()),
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

    /// Passes on to the new task `id` what `creator` leaves its children: its job, its ignored
    /// notes, and for a fork its handler too. A killed creator leaves a killed task.
    pub fn inherit(&mut self, creator: Id, id: Id, forked: bool) {
        let killed = self.tasks.get(&creator).and_then(|t| t.killed.clone());
        let Some(task) = self.tasks.get_mut(&id) else {
            return;
        };
        task.killed = killed;
        if task.process() != id {
            return;
        }
        let Some(from) = self.processes.get(&self.process_of(creator)) else {
            return;
        };
        let (job, handler) = (from.job, from.handler);
        let mut actions = from.actions.clone();
        if !forked {
            actions.retain(|_, action| *action == Action::Ignore);
        }
        if let Some(process) = self.processes.get_mut(&id) {
            process.job = job;
            process.actions = actions;
            process.handler = if forked { handler } else { 0 };
        }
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
        self.flag(task.process(), None, End::killed(KILL_NOTE));
        Ok(self.current_task().killed.is_some())
    }

    /// Flags the other tasks of `id`'s process to end with `end`, as when the process exits.
    pub fn kill_others(&mut self, id: Id, end: End) {
        if let Some(task) = self.tasks.get(&id) {
            self.flag(task.process(), Some(id), end);
        }
    }

    fn flag(&mut self, process: Id, spare: Option<Id>, end: End) {
        for (&id, task) in self.tasks.iter_mut() {
            if task.process() != process || Some(id) == spare || task.state == State::Dead {
                continue;
            }
            task.killed.get_or_insert_with(|| end.clone());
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
        if !dead.is_empty() {
            self.forget_empty_jobs();
        }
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

    /// Makes notes start `handler`, or with 0 end the process, which the pending ones then do.
    pub fn set_handler(&mut self, process: Id, handler: u64) {
        let Some(p) = self.processes.get_mut(&process) else {
            return;
        };
        p.handler = handler;
        if handler != 0 {
            return;
        }
        p.noting = false;
        let notes = core::mem::take(&mut p.notes);
        if let Some(note) = notes.into_iter().find(|note| !p.ignores(note)) {
            self.flag(process, None, End::Killed(note));
        }
    }

    /// Drops what a new program does not keep: the handler and all but the ignored notes.
    pub fn reset_notes(&mut self, process: Id) {
        if let Some(p) = self.processes.get_mut(&process) {
            p.actions.retain(|_, action| *action == Action::Ignore);
        }
        self.set_handler(process, 0);
    }

    pub fn action(&self, process: Id, note: &str) -> Action {
        self.processes
            .get(&process)
            .map_or(Action::Default, |p| p.action(note))
    }

    /// Returns false if the action cannot be set.
    pub fn set_action(&mut self, process: Id, note: &str, action: Action) -> bool {
        let Some(p) = self.processes.get_mut(&process) else {
            return false;
        };
        if note == KILL_NOTE {
            return false;
        }
        if action == Action::Default {
            p.actions.remove(note);
        } else {
            if p.actions.len() >= MAX_ACTIONS && !p.actions.contains_key(note) {
                return false;
            }
            p.actions.insert(String::from(note), action);
        }
        if p.ignores(note) {
            p.notes.retain(|pending| pending != note);
        }
        true
    }

    /// Gives `note` to `process`, waking one of its blocked tasks to run the handler.
    /// Without a handler the note kills the process instead, unless it is an ignored one.
    pub fn post(&mut self, process: Id, note: &str) -> Result<(), KillError> {
        if process == IDLE {
            return Err(KillError::Protected);
        }
        let p = self
            .processes
            .get_mut(&process)
            .ok_or(KillError::NotFound)?;
        if note != KILL_NOTE && p.ignores(note) {
            return Ok(());
        }
        if note == KILL_NOTE || p.handler == 0 {
            self.flag(process, None, End::killed(note));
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

    /// Starts `note` on task `id`, which caused it. Returns the handler to run it on, or `None`
    /// if the process must end: it has none, ignores the note or is already in the handler.
    pub fn take_fault(&mut self, id: Id, note: &str) -> Option<u64> {
        let process = self.tasks.get(&id)?.process();
        let p = self.processes.get_mut(&process)?;
        if p.handler == 0 || p.noting || p.action(note) == Action::Ignore {
            return None;
        }
        p.noting = true;
        Some(p.handler)
    }

    pub fn job_of(&self, process: Id) -> Option<Id> {
        self.processes.get(&process)?.job
    }

    /// Puts `process` in a new job named after it, inside the job it was in.
    pub fn start_job(&mut self, process: Id) -> Result<(), KillError> {
        if process == IDLE || self.jobs.contains_key(&process) {
            return Err(KillError::Protected);
        }
        let p = self
            .processes
            .get_mut(&process)
            .ok_or(KillError::NotFound)?;
        self.jobs.insert(process, p.job);
        p.job = Some(process);
        Ok(())
    }

    /// Whether `inner` is `job` or was started inside it.
    fn is_within(&self, inner: Option<Id>, job: Id) -> bool {
        let up = |&at: &Id| self.jobs.get(&at).copied().flatten();
        core::iter::successors(inner, up).any(|at| at == job)
    }

    /// Posts `note` to every process in `job` and the jobs inside it. A sender that is itself
    /// in a job only reaches those inside its own.
    pub fn post_job(&mut self, sender: Id, job: Id, note: &str) -> Result<(), KillError> {
        if !self.jobs.contains_key(&job) {
            return Err(KillError::NotFound);
        }
        if let Some(own) = self.job_of(sender)
            && !self.is_within(Some(job), own)
        {
            return Err(KillError::Protected);
        }
        let members: Vec<Id> = self
            .processes
            .iter()
            .filter(|(_, p)| self.is_within(p.job, job))
            .map(|(&id, _)| id)
            .collect();
        for process in members {
            self.post(process, note)?;
        }
        Ok(())
    }

    fn forget_empty_jobs(&mut self) {
        let empty: Vec<Id> = self
            .jobs
            .keys()
            .copied()
            .filter(|&job| !self.processes.values().any(|p| self.is_within(p.job, job)))
            .collect();
        for job in empty {
            self.jobs.remove(&job);
        }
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

    /// Makes `process` adopt the children of processes that end.
    pub fn set_init(&mut self, process: Id) {
        self.init = Some(process);
    }

    /// Gives the children of `process` to init, or drops their records without one.
    fn orphan_children(&mut self, process: Id) {
        let init = self.init.filter(|&init| init != process);
        let mut ended = false;
        self.exits.retain(|_, exit| {
            if exit.parent != process {
                return true;
            }
            let Some(init) = init.filter(|_| exit.is_process) else {
                return false;
            };
            exit.parent = init;
            ended = true;
            true
        });
        let Some(init) = init else { return };
        for (&id, task) in self.tasks.iter_mut() {
            if task.parent == Some(process) && task.process() == id {
                task.parent = Some(init);
            }
        }
        for child in self.processes.values_mut() {
            if child.parent == Some(process) {
                child.parent = Some(init);
            }
        }
        if ended {
            let _ = self.post(init, "child");
        }
    }

    pub fn record_exit(&mut self, id: Id, end: End) {
        let process = self.process_of(id);
        if !self.has_live_task(process, id) {
            self.orphan_children(process);
        }
        // A dead parent can never wait, so a record for it would stay forever.
        if let Some(parent) = self.tasks[&id].parent
            && self.has_live_task(parent, id)
        {
            let is_process = process == id;
            let exit = Exit {
                parent,
                end,
                is_process,
                group: self.group_of(process).unwrap_or(process),
            };
            self.exits.insert(id, exit);
            if is_process {
                let _ = self.post(parent, "child");
            }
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

    pub fn poll_wait(&mut self, me: Id, id: Id) -> Option<Option<End>> {
        let me = self.process_of(me);
        if self.exits.get(&id).is_some_and(|exit| exit.parent == me) {
            return Some(self.exits.remove(&id).map(|exit| exit.end));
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
        if let Some(id) = exited.map(|(&id, _)| id)
            && let Some(exit) = self.exits.remove(&id)
        {
            return Children::Exited(id, exit.end);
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Children {
    Exited(Id, End),
    Running,
    None,
}

/// What is kept of an exited task until its parent collects it.
#[derive(Debug, Clone)]
struct Exit {
    parent: Id,
    end: End,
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
        assert_eq!(s.get(a).unwrap().killed, Some(End::killed(KILL_NOTE)));
        assert_eq!(s.get(other).unwrap().killed, None);

        s.kill_others(other, End::Exited(3));
        assert_eq!(s.get(other).unwrap().killed, None);
        let sibling = s.insert(Box::new(Task::new("s", Some(other), ()).joining(other)));
        s.kill_others(other, End::Exited(3));
        assert_eq!(s.get(sibling).unwrap().killed, Some(End::Exited(3)));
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
        assert_eq!(s.get(other).unwrap().killed, Some(End::killed("interrupt")));
        assert_eq!(s.get(shell).unwrap().killed, None);
    }

    #[test]
    fn wait_reports_code_once() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        assert_eq!(s.poll_wait(IDLE, a), None);
        s.switch_from(State::Ready, ms(0));
        s.record_exit(a, End::Exited(7));
        s.switch_from(State::Dead, ms(1));
        assert_eq!(s.poll_wait(IDLE, a), Some(Some(End::Exited(7))));
        assert_eq!(s.poll_wait(IDLE, a), Some(None));
    }

    #[test]
    fn children_lists_until_waited() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let b = spawn(&mut s, "b");
        assert_eq!(s.children(IDLE), [a, b]);
        s.switch_from(State::Ready, ms(0));
        s.record_exit(a, End::Exited(0));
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
        s.record_exit(parent, End::Exited(0));
        s.switch_from(State::Dead, ms(1)); // to the child
        s.reap();
        s.record_exit(child, End::Exited(0));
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
        s.record_exit(a, End::Exited(0));
        s.get_mut(a).unwrap().state = State::Dead;
        s.record_exit(child, End::Exited(5));
        s.get_mut(child).unwrap().state = State::Dead;
        assert_eq!(
            s.poll_children(thread, Select::Any),
            Children::Exited(child, End::Exited(5))
        );
    }

    #[test]
    fn unwaitable_tasks_leave_no_record() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        let thread = s.insert(Box::new(Task::new("t", None, ()).joining(a)));
        s.record_exit(thread, End::Exited(0));
        assert!(s.exits.is_empty());
    }

    #[test]
    fn waits_for_any_child_or_group() {
        let mut s = new_scheduler();
        let me = s.current();
        assert_eq!(s.poll_children(me, Select::Any), Children::None);
        let child = spawn(&mut s, "child");
        assert_eq!(s.poll_children(me, Select::Any), Children::Running);
        s.record_exit(child, End::Exited(3));
        s.get_mut(child).unwrap().state = State::Dead;
        assert_eq!(
            s.poll_children(me, Select::Group(child + 1)),
            Children::None
        );
        assert_eq!(
            s.poll_children(me, Select::Group(child)),
            Children::Exited(child, End::Exited(3))
        );
        assert_eq!(s.poll_children(me, Select::Any), Children::None);
    }

    fn child_of(s: &mut Scheduler<()>, parent: Id, name: &str) -> Id {
        let id = s.insert(Box::new(Task::new(name, Some(parent), ())));
        s.inherit(parent, id, true);
        id
    }

    fn end(s: &mut Scheduler<()>, id: Id, how: End) {
        s.record_exit(id, how);
        s.get_mut(id).unwrap().state = State::Dead;
        s.reap();
    }

    #[test]
    fn some_notes_are_ignored_until_caught() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        s.post(a, "child").unwrap();
        assert_eq!(s.get(a).unwrap().killed, None);
        s.set_handler(a, 0x1000);
        s.post(a, "child").unwrap();
        assert_eq!(s.take_note(a), None);
        assert!(s.set_action(a, "child", Action::Catch));
        s.post(a, "child").unwrap();
        assert_eq!(s.take_note(a).unwrap().1, "child");
        s.noted(a);

        assert!(s.set_action(a, "interrupt", Action::Ignore));
        s.post(a, "interrupt").unwrap();
        assert!(!s.interrupted(a));
        assert!(!s.set_action(a, KILL_NOTE, Action::Ignore));
        s.post(a, KILL_NOTE).unwrap();
        assert_eq!(s.get(a).unwrap().killed, Some(End::killed(KILL_NOTE)));
    }

    #[test]
    fn a_new_program_keeps_only_ignored_notes() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        s.set_handler(a, 0x1000);
        s.set_action(a, "interrupt", Action::Ignore);
        s.set_action(a, "child", Action::Catch);
        let forked = child_of(&mut s, a, "forked");
        assert_eq!(s.handler(forked), 0x1000);
        assert_eq!(s.action(forked, "child"), Action::Catch);

        s.reset_notes(a);
        assert_eq!(s.handler(a), 0);
        assert_eq!(s.action(a, "interrupt"), Action::Ignore);
        assert_eq!(s.action(a, "child"), Action::Default);
        s.post(a, "interrupt").unwrap();
        assert_eq!(s.get(a).unwrap().killed, None);

        // One that waited for the handler is not lost.
        s.post(forked, "hangup").unwrap();
        s.reset_notes(forked);
        assert_eq!(s.get(forked).unwrap().killed, Some(End::killed("hangup")));
    }

    #[test]
    fn faults_run_the_handler_unless_it_faults() {
        let mut s = new_scheduler();
        let a = spawn(&mut s, "a");
        assert_eq!(s.take_fault(a, "segv"), None);
        s.set_handler(a, 0x1000);
        assert_eq!(s.take_fault(a, "segv"), Some(0x1000));
        assert_eq!(s.take_fault(a, "segv"), None);
        s.noted(a);
        s.set_action(a, "segv", Action::Ignore);
        assert_eq!(s.take_fault(a, "segv"), None);
    }

    #[test]
    fn init_adopts_orphans() {
        let mut s = new_scheduler();
        let init = spawn(&mut s, "init");
        s.set_init(init);
        let parent = child_of(&mut s, init, "parent");
        let running = child_of(&mut s, parent, "running");
        let ended = child_of(&mut s, parent, "ended");
        end(&mut s, ended, End::Exited(4));
        end(&mut s, parent, End::Exited(0));

        assert_eq!(s.info(running).unwrap().parent, Some(init));
        assert_eq!(s.children(init), [parent, running, ended]);
        end(&mut s, running, End::killed("segv"));
        assert_eq!(s.poll_wait(init, running), Some(Some(End::killed("segv"))));
        assert_eq!(s.poll_wait(init, ended), Some(Some(End::Exited(4))));
    }

    #[test]
    fn a_job_holds_every_descendant() {
        let mut s = new_scheduler();
        let boss = spawn(&mut s, "boss");
        let main = child_of(&mut s, boss, "main");
        s.start_job(main).unwrap();
        assert_eq!(s.start_job(main), Err(KillError::Protected));
        let daemon = child_of(&mut s, main, "daemon");
        s.set_group(daemon, daemon).unwrap();
        s.start_job(daemon).unwrap();
        let inner = child_of(&mut s, daemon, "inner");
        end(&mut s, main, End::Exited(0));
        end(&mut s, daemon, End::Exited(0));

        // From inside, only what is below can be reached.
        assert_eq!(
            s.post_job(inner, main, KILL_NOTE),
            Err(KillError::Protected)
        );
        s.post_job(boss, main, KILL_NOTE).unwrap();
        assert_eq!(s.get(inner).unwrap().killed, Some(End::killed(KILL_NOTE)));
        assert_eq!(s.get(boss).unwrap().killed, None);

        // What a killed task was about to start does not escape.
        let late = child_of(&mut s, inner, "late");
        assert!(s.get(late).unwrap().killed.is_some());
        end(&mut s, inner, End::killed(KILL_NOTE));
        end(&mut s, late, End::killed(KILL_NOTE));
        assert_eq!(s.post_job(boss, main, "x"), Err(KillError::NotFound));
        assert!(s.jobs.is_empty());
    }
}
