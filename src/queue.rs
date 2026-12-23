//! What plays next.

use crate::model::{Repeat, Session, SongId};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    pub ids: Vec<SongId>,
    pub at: usize,
    /// The order from before shuffling.
    unshuffled: Option<Vec<SongId>>,
}

impl Queue {
    pub fn restore(session: &Session) -> Self {
        Self {
            ids: session.queue.clone(),
            at: session.at.min(session.queue.len().saturating_sub(1)),
            unshuffled: session.unshuffled.clone(),
        }
    }
    pub fn save(&self, position: f64) -> Session {
        Session {
            queue: self.ids.clone(),
            unshuffled: self.unshuffled.clone(),
            at: self.at,
            position,
        }
    }

    pub fn current(&self) -> Option<SongId> {
        self.ids.get(self.at).copied()
    }

    /// Starts a new queue at `first`, or wherever the order begins.
    pub fn set(&mut self, ids: Vec<SongId>, first: Option<SongId>, shuffle: bool) {
        self.unshuffled = None;
        self.ids = ids;
        self.at = first.and_then(|f| self.ids.iter().position(|i| *i == f)).unwrap_or(0);
        if shuffle {
            if first.is_none() && !self.ids.is_empty() {
                self.at = fastrand::usize(..self.ids.len());
            }
            self.shuffle();
        }
    }

    /// Puts the current song first and everything else in random order.
    pub fn shuffle(&mut self) {
        if self.ids.is_empty() {
            return;
        }
        self.unshuffled.get_or_insert_with(|| self.ids.clone());
        self.ids.swap(0, self.at);
        self.at = 0;
        fastrand::shuffle(&mut self.ids[1..]);
    }

    pub fn unshuffle(&mut self) {
        let current = self.current();
        if let Some(ids) = self.unshuffled.take() {
            self.ids = ids;
            self.at = current.and_then(|c| self.ids.iter().position(|i| *i == c)).unwrap_or(0);
        }
    }

    /// What plays when the current song ends.
    pub fn upcoming(&self, repeat: Repeat) -> Option<SongId> {
        let next = match repeat {
            Repeat::One => self.at,
            Repeat::All if self.at + 1 >= self.ids.len() => 0,
            _ => self.at + 1,
        };
        self.ids.get(next).copied()
    }

    /// Moves on. `auto` means the song ended by itself.
    pub fn next(&mut self, repeat: Repeat, auto: bool) -> Option<SongId> {
        if self.ids.is_empty() {
            return None;
        }
        if auto && repeat == Repeat::One {
            return self.current();
        }
        if self.at + 1 < self.ids.len() {
            self.at += 1;
        } else if repeat == Repeat::All || !auto {
            self.at = 0;
        } else {
            return None;
        }
        self.current()
    }

    pub fn previous(&mut self) -> Option<SongId> {
        self.at = self.at.checked_sub(1).unwrap_or(self.ids.len().saturating_sub(1));
        self.current()
    }

    /// Plays these right after the current song, moving any that are already waiting.
    pub fn play_next(&mut self, ids: &[SongId]) {
        let current = self.current();
        let ids: Vec<SongId> = ids.iter().copied().filter(|id| Some(*id) != current).collect();
        self.retain(|id| !ids.contains(&id));
        let at = (self.at + 1).min(self.ids.len());
        self.ids.splice(at..at, ids.iter().copied());
        if let Some(order) = &mut self.unshuffled {
            let at = current
                .and_then(|c| order.iter().position(|i| *i == c))
                .map_or(order.len(), |i| i + 1);
            order.splice(at..at, ids);
        }
    }

    pub fn add(&mut self, ids: &[SongId]) {
        self.ids.extend(ids);
        if let Some(order) = &mut self.unshuffled {
            order.extend(ids);
        }
    }

    /// Drops songs, staying on the current one or moving to the one after it.
    pub fn retain(&mut self, keep: impl Fn(SongId) -> bool) {
        let before = self.ids[..self.at.min(self.ids.len())].iter().filter(|id| keep(**id)).count();
        self.ids.retain(|id| keep(*id));
        self.at = before.min(self.ids.len().saturating_sub(1));
        if let Some(order) = &mut self.unshuffled {
            order.retain(|id| keep(*id));
        }
    }

    pub fn remove_at(&mut self, i: usize) {
        let id = self.ids.remove(i);
        if i < self.at || self.at >= self.ids.len() {
            self.at = self.at.saturating_sub(1);
        }
        if let Some(order) = &mut self.unshuffled
            && let Some(i) = order.iter().position(|x| *x == id)
        {
            order.remove(i);
        }
    }

    pub fn move_song(&mut self, from: usize, to: usize) {
        if from == to || from >= self.ids.len() || to >= self.ids.len() {
            return;
        }
        let id = self.ids.remove(from);
        self.ids.insert(to, id);
        self.at = if self.at == from {
            to
        } else if from < self.at && to >= self.at {
            self.at - 1
        } else if from > self.at && to <= self.at {
            self.at + 1
        } else {
            self.at
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(ids: &[SongId], at: usize) -> Queue {
        Queue { ids: ids.to_vec(), at, unshuffled: None }
    }

    #[test]
    fn next_and_previous_follow_repeat() {
        let mut q = queue(&[1, 2, 3], 1);
        assert_eq!((q.upcoming(Repeat::Off), q.upcoming(Repeat::One)), (Some(3), Some(2)));
        assert_eq!(q.next(Repeat::Off, true), Some(3));
        assert_eq!((q.upcoming(Repeat::Off), q.upcoming(Repeat::All)), (None, Some(1)));
        assert_eq!(q.next(Repeat::Off, true), None, "stops at the end");
        assert_eq!(q.next(Repeat::Off, false), Some(1), "pressing next wraps around");
        assert_eq!(q.previous(), Some(3));
        assert_eq!(q.next(Repeat::All, true), Some(1));
        assert_eq!(q.next(Repeat::One, true), Some(1));
        assert_eq!(q.next(Repeat::One, false), Some(2));
        assert_eq!(Queue::default().next(Repeat::All, true), None);
        assert_eq!(Queue::default().previous(), None);
    }

    #[test]
    fn shuffle_keeps_every_song_and_can_be_undone() {
        let ids: Vec<SongId> = (1..=100).collect();
        let mut q = Queue::default();
        q.set(ids.clone(), Some(40), true);
        assert_eq!(q.current(), Some(40));
        assert_ne!(q.ids, ids);
        let mut sorted = q.ids.clone();
        sorted.sort();
        assert_eq!(sorted, ids);
        q.next(Repeat::Off, false);
        let playing = q.current();
        q.unshuffle();
        assert_eq!((q.ids.clone(), q.current()), (ids, playing));
    }

    #[test]
    fn editing_never_changes_what_is_playing() {
        let mut q = queue(&[1, 2, 3, 4, 5], 2);
        q.play_next(&[1, 9, 3]);
        assert_eq!((q.ids.as_slice(), q.current()), (&[2, 3, 1, 9, 4, 5][..], Some(3)));
        for (from, to) in [(0, 5), (5, 0), (1, 4), (4, 0), (2, 3)] {
            q.move_song(from, to);
            assert_eq!(q.current(), Some(3), "{from} to {to}");
        }
        q.retain(|id| id != 9);
        assert_eq!(q.current(), Some(3));
        let at = q.at;
        q.remove_at(at);
        assert!(q.current().is_some_and(|id| id != 3));
        q.retain(|_| false);
        assert_eq!(q.current(), None);
        q.play_next(&[7]);
        assert_eq!(q.current(), Some(7));
    }
}
