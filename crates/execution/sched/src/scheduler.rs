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

pub struct Task<D> {
    pub state: State,
    pub parent: Option<Id>,
    pub name: String,
    /// Set by `kill`; the task exits at its next voluntary switch.
    pub killed: bool,
    pub data: D,
}

impl<D> Task<D> {
    pub fn new(name: &str, parent: Option<Id>, data: D) -> Self {
        Self {
            state: State::Ready,
            parent,
            name: String::from(name),
            killed: false,
            data,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: Id,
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
    current: Id,
    ready: VecDeque<Id>,
    /// child -> (parent, code), until the parent waits for it.
    exits: BTreeMap<Id, (Id, i32)>,
    next_id: Id,
    slice: Duration,
    slice_start: Duration,
}

impl<D> Scheduler<D> {
    pub fn new(boot: D, slice: Duration, now: Duration) -> Self {
        let mut task = Task::new("kernel", None, boot);
        task.state = State::Running;
        let mut tasks = BTreeMap::new();
        tasks.insert(IDLE, Box::new(task));
        Self {
            tasks,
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
            parent: t.parent,
            name: t.name.clone(),
            state: t.state,
        })
    }

    pub fn insert(&mut self, task: Box<Task<D>>) -> Id {
        let id = self.next_id;
        self.next_id += 1;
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

    /// Flags `id` and wakes it if blocked. Returns whether `id` is the current task.
    pub fn kill(&mut self, id: Id) -> Result<bool, KillError> {
        if id == IDLE {
            return Err(KillError::Protected);
        }
        let task = self.tasks.get_mut(&id).ok_or(KillError::NotFound)?;
        if task.state == State::Dead {
            return Err(KillError::NotFound);
        }
        task.killed = true;
        if task.state == State::Blocked {
            task.state = State::Ready;
            self.ready.push_back(id);
        }
        Ok(self.current == id)
    }

    /// Takes dead tasks out
    pub fn reap(&mut self) -> Vec<Box<Task<D>>> {
        let dead: Vec<Id> = self
            .tasks
            .iter()
            .filter(|(_, t)| t.state == State::Dead)
            .map(|(&id, _)| id)
            .collect();
        dead.iter().filter_map(|id| self.tasks.remove(id)).collect()
    }

    pub fn record_exit(&mut self, id: Id, code: i32) {
        self.exits.retain(|_, (parent, _)| *parent != id);
        // A dead parent can never wait, so a record for it would stay forever.
        if let Some(parent) = self.tasks[&id].parent
            && self.get(parent).is_some_and(|p| p.state != State::Dead)
        {
            self.exits.insert(id, (parent, code));
        }
    }

    /// Children of `parent` it can still wait for: running, or exited and not yet waited for.
    pub fn children(&self, parent: Id) -> Vec<Id> {
        let running = self
            .tasks
            .iter()
            .filter(|(_, t)| t.parent == Some(parent) && t.state != State::Dead)
            .map(|(&id, _)| id);
        let exited = self
            .exits
            .iter()
            .filter(|(_, (p, _))| *p == parent)
            .map(|(&id, _)| id);
        let mut ids: Vec<Id> = running.chain(exited).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn poll_wait(&mut self, me: Id, id: Id) -> Option<Option<i32>> {
        if self.exits.get(&id).is_some_and(|&(parent, _)| parent == me) {
            return Some(self.exits.remove(&id).map(|(_, code)| code));
        }
        match self.tasks.get(&id) {
            Some(t) if t.parent == Some(me) && t.state != State::Dead => None,
            _ => Some(None),
        }
    }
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
        assert!(s.get(a).unwrap().killed);
        assert_eq!(s.kill(IDLE), Err(KillError::Protected));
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
}
