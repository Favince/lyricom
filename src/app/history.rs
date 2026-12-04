//! Undo / redo as whole-project snapshots.

use lyricom::project::Project;
use std::time::{Duration, Instant};

const CAP: usize = 200;
/// Edits closer together than this (with no button held) become one undo step.
const SETTLE: Duration = Duration::from_millis(400);

pub struct History {
    undo: Vec<Project>,
    redo: Vec<Project>,
    /// The state the next undo step starts from.
    base: Project,
    /// Project as of the previous frame, to notice changes.
    seen: Project,
    changed_at: Instant,
}

impl History {
    pub fn new(p: &Project) -> History {
        History { undo: Vec::new(), redo: Vec::new(), base: p.clone(), seen: p.clone(), changed_at: Instant::now() }
    }

    /// Forgets all steps; for New / Open.
    pub fn reset(&mut self, p: &Project) {
        *self = History::new(p);
    }

    /// Call once per frame. Returns true when the project changed since the last call.
    pub fn track(&mut self, p: &Project) -> bool {
        if *p == self.seen {
            return false;
        }
        self.seen = p.clone();
        self.changed_at = Instant::now();
        true
    }

    /// Records a step once edits have settled, or right away when `now` is set (buttons, menus).
    pub fn settle(&mut self, p: &Project, pointer_down: bool, now: bool) {
        if *p == self.base {
            return;
        }
        if now || (!pointer_down && self.changed_at.elapsed() >= SETTLE) {
            self.commit(p);
        }
    }

    /// True while there are edits that are not an undo step yet.
    pub fn pending(&self, p: &Project) -> bool {
        *p != self.base
    }

    fn commit(&mut self, p: &Project) {
        let prev = std::mem::replace(&mut self.base, p.clone());
        self.undo.push(prev);
        if self.undo.len() > CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self, p: &Project) -> bool {
        !self.undo.is_empty() || *p != self.base
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, p: &mut Project) -> bool {
        if *p != self.base {
            self.commit(p);
        }
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(p, prev.clone()));
        self.base = prev.clone();
        self.seen = prev;
        true
    }

    pub fn redo(&mut self, p: &mut Project) -> bool {
        if *p != self.base {
            // a fresh edit replaces the redo branch
            self.commit(p);
            return false;
        }
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(p, next.clone()));
        self.base = next.clone();
        self.seen = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_speed(s: f64) -> Project {
        Project { speed: s, ..Project::default() }
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut p = with_speed(10.0);
        let mut h = History::new(&p);
        assert!(!h.can_undo(&p));
        p.speed = 20.0;
        h.track(&p);
        h.settle(&p, false, true);
        p.speed = 30.0;
        h.track(&p);
        h.settle(&p, false, true);
        assert!(h.undo(&mut p));
        assert_eq!(p.speed, 20.0);
        assert!(h.undo(&mut p));
        assert_eq!(p.speed, 10.0);
        assert!(!h.undo(&mut p));
        assert!(h.redo(&mut p));
        assert_eq!(p.speed, 20.0);
        // a new edit drops the redo branch
        p.speed = 99.0;
        h.settle(&p, false, true);
        assert!(!h.can_redo());
        assert!(h.undo(&mut p));
        assert_eq!(p.speed, 20.0);
    }

    #[test]
    fn unsettled_edit_is_undone_too() {
        let mut p = with_speed(10.0);
        let mut h = History::new(&p);
        p.speed = 50.0;
        assert!(h.track(&p));
        // still dragging: no step yet
        h.settle(&p, true, false);
        assert!(h.pending(&p));
        assert!(h.undo(&mut p));
        assert_eq!(p.speed, 10.0);
    }

    #[test]
    fn capped() {
        let mut p = with_speed(0.0);
        let mut h = History::new(&p);
        for i in 1..=(CAP + 20) {
            p.speed = i as f64;
            h.settle(&p, false, true);
        }
        let mut n = 0;
        while h.undo(&mut p) {
            n += 1;
        }
        assert_eq!(n, CAP);
    }
}
