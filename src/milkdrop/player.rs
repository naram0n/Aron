//! Which effect plays next. No window, file or clock code in here, so the rules can be tested.

use crate::milkdrop::frand;
use std::collections::HashSet;

#[derive(Clone, Copy)]
enum Kind {
    Auto,
    User,
    /// Steps back in `shown`; 0 reloads the current effect.
    Back(usize),
}

struct Pending {
    index: usize,
    blend: f64,
    kind: Kind,
    sent: bool,
}

pub struct Player {
    count: usize,
    /// Every effect that reached the screen; the last one is playing.
    shown: Vec<usize>,
    pending: Option<Pending>,
    /// Number of the newest request; answers to older ones are ignored.
    id: u64,
    pub sequential: bool,
    pub locked: bool,
    /// Show every effect once before any comes back.
    pub no_repeat: bool,
    seen: HashSet<usize>,
}

impl Player {
    pub fn new(sequential: bool, locked: bool, no_repeat: bool) -> Self {
        let seen = HashSet::new();
        Player { count: 0, shown: vec![], pending: None, id: 0, sequential, locked, no_repeat, seen }
    }

    /// Starts over with a list of `count` effects.
    pub fn start(&mut self, count: usize, first: Option<usize>) {
        (self.count, self.pending) = (count, None);
        self.shown.clear();
        self.seen.clear();
        let first = first.unwrap_or_else(|| self.pick());
        self.go(first, 0.0, Kind::User);
    }

    /// An effect was added to the end of the list.
    pub fn grow(&mut self) {
        self.count += 1;
    }

    fn current(&self) -> Option<usize> {
        self.shown.last().copied()
    }

    fn pick(&mut self) -> usize {
        let n = self.count;
        let now = self.pending.as_ref().map(|p| p.index).or(self.current());
        if self.no_repeat && !self.sequential {
            let fresh: Vec<usize> = (0..n).filter(|i| !self.seen.contains(i) && Some(*i) != now).collect();
            if !fresh.is_empty() {
                return fresh[(frand() * fresh.len() as f32) as usize % fresh.len()];
            }
            self.seen.clear();
        }
        match now {
            Some(c) if self.sequential => (c + 1) % n,
            // Any effect except the current one.
            Some(c) if n > 1 => (c + 1 + (frand() * (n - 1) as f32) as usize) % n,
            _ => (frand() * n as f32) as usize % n,
        }
    }

    fn go(&mut self, index: usize, blend: f64, kind: Kind) {
        self.id += 1;
        self.pending = Some(Pending { index, blend, kind, sent: false });
    }

    /// Changes to a chosen effect.
    pub fn jump(&mut self, index: usize, blend: f64) {
        self.go(index, blend, Kind::User);
    }

    pub fn next(&mut self, blend: f64) {
        let i = self.pick();
        self.go(i, blend, Kind::User);
    }

    /// The timer's or a loud beat's change. Does nothing while looping or already changing.
    pub fn auto(&mut self, blend: f64) -> bool {
        let free = !self.locked && self.pending.is_none();
        if free {
            let i = self.pick();
            self.go(i, blend, Kind::Auto);
        }
        free
    }

    pub fn back(&mut self, blend: f64) {
        let steps = match self.pending {
            Some(Pending { kind: Kind::Back(k), .. }) => k + 1,
            _ => 1,
        };
        if let Some(i) = self.shown.len().checked_sub(steps + 1) {
            self.go(self.shown[i], blend, Kind::Back(steps));
        }
    }

    pub fn toggle_lock(&mut self) {
        self.locked = !self.locked;
        // Keep the effect on screen, not the one the timer was about to replace it with.
        if self.locked && matches!(self.pending, Some(Pending { kind: Kind::Auto, .. })) {
            self.pending = None;
        }
    }

    /// After the graphics device was lost: load again, or move on if this effect may be the cause.
    pub fn reload(&mut self, skip: bool) {
        match (&mut self.pending, self.shown.last()) {
            (Some(p), _) => p.sent = false,
            (None, Some(&i)) if !skip => self.go(i, 0.0, Kind::Back(0)),
            _ => self.next(0.0),
        }
    }

    /// The effect to start loading now, once per request.
    pub fn request(&mut self) -> Option<(u64, usize)> {
        let p = self.pending.as_mut().filter(|p| !p.sent)?;
        p.sent = true;
        Some((self.id, p.index))
    }

    pub fn expects(&self, id: u64) -> bool {
        self.pending.is_some() && id == self.id
    }

    /// The expected effect is on screen. Returns its blend time.
    pub fn arrived(&mut self) -> f64 {
        let Some(p) = self.pending.take() else { return 0.0 };
        self.seen.insert(p.index);
        match p.kind {
            Kind::Back(k) => self.shown.truncate(self.shown.len() - k),
            _ => self.shown.push(p.index),
        }
        p.blend
    }

    /// The expected effect could not be loaded: try another one in the same direction.
    pub fn failed(&mut self) {
        let Some(p) = &self.pending else { return };
        let (blend, kind, id) = (p.blend, p.kind, self.id);
        if let Kind::Back(_) = kind {
            self.back(blend);
            if self.id == id {
                self.pending = None;
            }
        } else {
            let i = self.pick();
            self.go(i, blend, kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(p: &mut Player) -> usize {
        let (id, index) = p.request().unwrap();
        assert!(p.expects(id));
        p.arrived();
        index
    }

    /// Ten effects in order, with 0, 1 and 2 already shown.
    fn playing() -> Player {
        let mut p = Player::new(true, false, false);
        p.start(10, Some(0));
        show(&mut p);
        for want in [1, 2] {
            p.next(1.0);
            assert_eq!(show(&mut p), want);
        }
        p
    }

    #[test]
    fn back_skips_effects_that_never_appeared() {
        let mut p = playing();
        p.next(1.0);
        let (old, _) = p.request().unwrap();
        p.next(1.0);
        assert!(!p.expects(old));
        assert_eq!(show(&mut p), 4);
        p.back(1.0);
        assert_eq!(show(&mut p), 2);
        p.back(1.0);
        p.back(1.0);
        assert_eq!(show(&mut p), 0);
        p.back(1.0);
        assert!(p.request().is_none());
    }

    #[test]
    fn back_during_an_automatic_change_goes_back() {
        let mut p = playing();
        assert!(p.auto(1.0) && !p.auto(1.0));
        p.back(1.0);
        assert_eq!(show(&mut p), 1);
    }

    #[test]
    fn looping_stops_the_timer_but_not_the_user() {
        let mut p = playing();
        p.auto(1.0);
        let (id, _) = p.request().unwrap();
        p.toggle_lock();
        assert!(!p.expects(id) && !p.auto(1.0));
        p.next(1.0);
        assert_eq!(show(&mut p), 3);
        p.toggle_lock();
        p.next(1.0);
        p.toggle_lock();
        assert_eq!(show(&mut p), 4);
    }

    #[test]
    fn failures_move_on_and_reload_keeps_history() {
        let mut p = playing();
        p.next(1.0);
        p.failed();
        assert_eq!(show(&mut p), 4);
        p.back(1.0);
        p.failed(); // 2 is broken, so 1
        assert_eq!(show(&mut p), 1);
        p.back(1.0);
        p.failed();
        assert!(p.request().is_none());
        p.reload(false);
        assert_eq!(show(&mut p), 1);
        p.back(1.0);
        assert_eq!(show(&mut p), 0);
        p.reload(true);
        assert_eq!(show(&mut p), 1);
    }

    #[test]
    fn no_repeat_shows_every_effect_once() {
        let mut p = Player::new(false, false, true);
        p.start(20, None);
        let mut seen = HashSet::from([show(&mut p)]);
        for _ in 1..20 {
            p.next(0.0);
            assert!(seen.insert(show(&mut p)));
        }
        p.next(0.0);
        show(&mut p);
    }

    #[test]
    fn a_new_list_ignores_answers_for_the_old_one() {
        let mut p = playing();
        p.next(0.0);
        let (old, _) = p.request().unwrap();
        p.start(2, Some(1));
        assert!(!p.expects(old));
        assert_eq!(show(&mut p), 1);
        p.next(0.0);
        assert_eq!(show(&mut p), 0);
    }

    #[test]
    fn random_order_never_repeats_the_current_effect() {
        let mut p = Player::new(false, false, false);
        p.start(3, None);
        let mut last = show(&mut p);
        for _ in 0..200 {
            p.next(0.0);
            let i = show(&mut p);
            assert!(i != last && i < 3);
            last = i;
        }
    }
}
