use std::collections::{HashMap, VecDeque};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}
impl State {
    fn terminal(self) -> bool {
        matches!(self, State::Succeeded | State::Failed | State::Cancelled)
    }
}
struct Task {
    depth: usize,
    state: State,
    children: Vec<String>,
}
pub struct Scheduler {
    max_parallel: usize,
    running: usize,
    tasks: HashMap<String, Task>,
    queue: VecDeque<String>,
}
impl Scheduler {
    pub fn new(max_parallel: usize) -> Self {
        Self {
            max_parallel,
            running: 0,
            tasks: HashMap::new(),
            queue: VecDeque::new(),
        }
    }
    pub fn enqueue(&mut self, id: String, parent: Option<String>) -> Result<(), String> {
        if self.tasks.contains_key(&id) {
            return Err(format!("duplicate id: {id}"));
        }
        let depth = match &parent {
            None => 0,
            Some(pid) => {
                let Some(p) = self.tasks.get(pid) else {
                    return Err(format!("unknown parent: {pid}"));
                };
                if p.state.terminal() {
                    return Err(format!("terminal parent: {pid}"));
                }
                p.depth + 1
            }
        };
        if depth > 3 {
            return Err(format!("depth {depth} exceeds 3"));
        }
        if let Some(pid) = &parent {
            self.tasks.get_mut(pid).unwrap().children.push(id.clone());
        }
        self.tasks.insert(
            id.clone(),
            Task {
                depth,
                state: State::Queued,
                children: Vec::new(),
            },
        );
        self.queue.push_back(id);
        Ok(())
    }
    pub fn start_next(&mut self) -> Option<String> {
        if self.running >= self.max_parallel {
            return None;
        }
        while let Some(id) = self.queue.pop_front() {
            let Some(t) = self.tasks.get_mut(&id) else {
                continue;
            };
            if t.state != State::Queued {
                continue;
            }
            t.state = State::Running;
            self.running += 1;
            return Some(id);
        }
        None
    }
    pub fn finish(&mut self, id: &str, ok: bool) -> Result<(), String> {
        let Some(t) = self.tasks.get_mut(id) else {
            return Err(format!("unknown task: {id}"));
        };
        if t.state != State::Running {
            return Err(format!("task {id} is not running"));
        }
        t.state = if ok { State::Succeeded } else { State::Failed };
        self.running -= 1;
        Ok(())
    }
    pub fn cancel(&mut self, id: &str) -> Vec<String> {
        let terminal = match self.tasks.get(id) {
            Some(t) => t.state.terminal(),
            None => return Vec::new(),
        };
        if terminal {
            return Vec::new();
        }
        let ids = self.subtree(id);
        let mut out = Vec::new();
        let mut dec = 0;
        for tid in ids {
            if let Some(t) = self.tasks.get_mut(&tid) {
                if !t.state.terminal() {
                    if t.state == State::Running {
                        dec += 1;
                    }
                    t.state = State::Cancelled;
                    out.push(tid);
                }
            }
        }
        self.running -= dec;
        out
    }
    /// Release a standalone session slot, including a queued turn cancelled before dispatch.
    pub fn release_session(&mut self, id: &str) {
        if self
            .tasks
            .get(id)
            .is_some_and(|t| t.depth == 0 && t.children.is_empty())
        {
            self.cancel(id);
            self.tasks.remove(id);
            self.queue.retain(|queued| queued != id);
        }
    }
    pub fn state(&self, id: &str) -> Option<State> {
        self.tasks.get(id).map(|t| t.state)
    }
    fn subtree(&self, root: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_string()];
        while let Some(id) = stack.pop() {
            let Some(t) = self.tasks.get(&id) else {
                continue;
            };
            out.push(id);
            for child in t.children.iter().rev() {
                stack.push(child.clone());
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn run(s: &mut Scheduler, id: &str) {
        assert_eq!(s.start_next().as_deref(), Some(id));
    }
    #[test]
    fn cancelled_session_can_requeue_without_jumping_the_line() {
        let mut s = Scheduler::new(1);
        for id in ["first", "second", "third"] {
            s.enqueue(id.into(), None).unwrap();
        }
        run(&mut s, "first");
        s.release_session("second");
        s.enqueue("second".into(), None).unwrap();
        s.release_session("first");
        run(&mut s, "third");
        s.finish("third", true).unwrap();
        s.release_session("third");
        run(&mut s, "second");
        assert_eq!(s.state("first"), None);
    }
    #[test]
    fn fifo_and_limit() {
        let mut s = Scheduler::new(2);
        for id in ["a", "b", "c"] {
            s.enqueue(id.into(), None).unwrap();
        }
        run(&mut s, "a");
        run(&mut s, "b");
        assert_eq!(s.start_next(), None);
        assert_eq!(s.state("c"), Some(State::Queued));
        s.finish("a", true).unwrap();
        assert_eq!(s.state("a"), Some(State::Succeeded));
        run(&mut s, "c");
        s.finish("c", false).unwrap();
        assert_eq!(s.state("c"), Some(State::Failed));
        s.finish("b", true).unwrap();
        assert_eq!(s.start_next(), None);
    }
    #[test]
    fn validation_and_depth() {
        let mut s = Scheduler::new(1);
        s.enqueue("root".into(), None).unwrap();
        assert!(s.enqueue("root".into(), None).is_err());
        assert!(s.enqueue("x".into(), Some("missing".into())).is_err());
        s.enqueue("c1".into(), Some("root".into())).unwrap();
        s.enqueue("c2".into(), Some("c1".into())).unwrap();
        s.enqueue("c3".into(), Some("c2".into())).unwrap();
        assert!(s.enqueue("c4".into(), Some("c3".into())).is_err());
        run(&mut s, "root");
        s.finish("root", true).unwrap();
        assert!(s.enqueue("late".into(), Some("root".into())).is_err());
    }
    #[test]
    fn cancel_subtree() {
        let mut s = Scheduler::new(1);
        s.enqueue("root".into(), None).unwrap();
        s.enqueue("c1".into(), Some("root".into())).unwrap();
        s.enqueue("c2".into(), Some("c1".into())).unwrap();
        s.enqueue("other".into(), None).unwrap();
        run(&mut s, "root");
        assert_eq!(s.cancel("root").join(","), "root,c1,c2");
        for id in ["root", "c1", "c2"] {
            assert_eq!(s.state(id), Some(State::Cancelled));
        }
        assert!(s.cancel("missing").is_empty());
        assert!(s.cancel("root").is_empty());
        run(&mut s, "other");
        assert_eq!(s.start_next(), None);
    }
    #[test]
    fn terminal_transitions() {
        let mut s = Scheduler::new(1);
        s.enqueue("t".into(), None).unwrap();
        assert!(s.finish("t", true).is_err());
        assert!(s.finish("missing", true).is_err());
        run(&mut s, "t");
        assert_eq!(s.cancel("t").join(","), "t");
        assert!(s.finish("t", true).is_err());
        assert!(s.cancel("t").is_empty());
        s.enqueue("u".into(), None).unwrap();
        run(&mut s, "u");
        s.finish("u", false).unwrap();
        assert_eq!(s.state("u"), Some(State::Failed));
        assert!(s.finish("u", true).is_err());
        assert!(s.cancel("u").is_empty());
    }
}
