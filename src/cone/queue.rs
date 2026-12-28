//! The files that play one after another, and which one is on.
use super::library::{self, stem};
use super::player::Source;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Queue {
    items: Vec<Source>,
    at: usize,
}

impl Queue {
    pub fn new(items: Vec<Source>, at: usize) -> Self {
        Self { items, at }
    }

    /// A file and the rest of its folder. One that is not in the list plays alone, never another one instead.
    pub fn around(path: &Path, folder: Vec<PathBuf>) -> Self {
        // Windows does not tell A.mp4 from a.mp4
        let name = path.to_string_lossy().to_lowercase();
        match folder.iter().position(|f| f == path || f.to_string_lossy().to_lowercase() == name) {
            Some(at) => Self::new(folder.into_iter().map(Source::File).collect(), at),
            None => Self::new(vec![Source::File(path.to_path_buf())], 0),
        }
    }

    pub fn items(&self) -> &[Source] {
        &self.items
    }
    pub fn at(&self) -> usize {
        self.at
    }
    pub fn current(&self) -> Option<&Source> {
        self.items.get(self.at)
    }
    pub fn next(&self) -> Option<&Source> {
        self.items.get(self.at + 1)
    }
    pub fn push(&mut self, source: Source) {
        self.items.push(source);
    }

    /// False when there is nothing at `to`.
    pub fn go(&mut self, to: usize) -> bool {
        let there = to < self.items.len();
        if there {
            self.at = to;
        }
        there
    }

    /// Takes a row out; the one that plays stays.
    pub fn remove(&mut self, i: usize) {
        if i < self.items.len() && i != self.at {
            self.items.remove(i);
            self.at -= (i < self.at) as usize;
        }
    }

    /// Swaps a row with the one below; what plays keeps playing.
    pub fn later(&mut self, i: usize) {
        if i + 1 < self.items.len() {
            self.items.swap(i, i + 1);
            self.at = if self.at == i { i + 1 } else if self.at == i + 1 { i } else { self.at };
        }
    }
}

/// The file after each finished one in the same folder, unless it was played already.
pub fn watch_next(library: &[library::Item], finished: &[PathBuf], played: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut next: Vec<PathBuf> = Vec::new();
    for path in finished {
        let mut folder: Vec<&Path> = library.iter().map(|i| i.path.as_path()).filter(|p| p.parent() == path.parent()).collect();
        folder.sort_by(|a, b| library::natural(&stem(a), &stem(b)));
        let after = folder.iter().position(|p| p == path).and_then(|i| folder.get(i + 1));
        if let Some(after) = after && !played(after) && !next.iter().any(|n| n == after) {
            next.push(after.to_path_buf());
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four(at: usize) -> Queue {
        Queue::new(["a", "b", "c", "d"].map(|n| Source::File(n.into())).to_vec(), at)
    }
    fn on(queue: &Queue) -> String {
        queue.current().unwrap().title()
    }

    #[test]
    fn what_plays_stays_when_rows_move() {
        let mut q = four(2);
        q.remove(0);
        assert_eq!((on(&q).as_str(), q.at()), ("c", 1));
        q.remove(1);
        assert_eq!(q.items().len(), 3, "the one that plays can't be removed");
        q.remove(2);
        assert!(on(&q) == "c" && q.next().is_none());

        let mut q = four(1);
        q.later(1);
        assert_eq!((on(&q).as_str(), q.at()), ("b", 2));
        q.later(1);
        assert_eq!((on(&q).as_str(), q.at()), ("b", 1));
        q.later(3);
        assert_eq!(q.items().last().unwrap().title(), "d");
    }

    #[test]
    fn go_stays_inside() {
        let mut q = four(3);
        assert!(!q.go(4) && q.at() == 3 && q.next().is_none());
        assert!(q.go(0) && q.next().unwrap().title() == "b");
        assert!(!Queue::default().go(0));
    }

    #[test]
    fn never_another_file() {
        let folder = || vec![PathBuf::from("C:/v/a.mp4"), "C:/v/hevc.mp4".into()];
        assert_eq!(on(&Queue::around(Path::new("C:/v/HEVC.MP4"), folder())), "hevc.mp4");
        let gone = Queue::around(Path::new("C:/v/gone.mp4"), folder());
        assert_eq!((on(&gone).as_str(), gone.items().len()), ("gone.mp4", 1));
    }

    #[test]
    fn next_episode() {
        let library: Vec<_> = ["C:/s/e10.mp4", "C:/s/e2.mp4", "C:/s/e1.mp4", "C:/x/e3.mp4"].map(|p| library::Item::new(p.into())).into();
        let next = |finished: &str, played: &str| watch_next(&library, &[finished.into()], |p| p == Path::new(played));
        assert_eq!(next("C:/s/e2.mp4", ""), [PathBuf::from("C:/s/e10.mp4")]);
        assert!(next("C:/s/e2.mp4", "C:/s/e10.mp4").is_empty() && next("C:/s/e10.mp4", "").is_empty());
    }
}
