//! Finds new, changed, moved and deleted songs in the music folders.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use rayon::prelude::*;

use crate::{
    model::{Song, is_audio, is_inside, now_ms, path_key},
    store::Covers,
    tags,
};

pub enum Progress {
    /// Songs to add or replace. New ones have id 0.
    Songs(Vec<Song>),
    Step {
        done: usize,
        total: usize,
    },
    Done {
        gone: Vec<Song>,
        failed: Vec<PathBuf>,
    },
}

struct Walked {
    files: Vec<(PathBuf, i64)>,
    /// Places that couldn't be read, such as an unplugged drive. Their songs are kept.
    unreadable: Vec<PathBuf>,
}

fn walk(folders: &[PathBuf]) -> Walked {
    let (mut files, mut unreadable, mut seen) = (Vec::new(), Vec::new(), HashSet::new());
    for folder in folders {
        for entry in walkdir::WalkDir::new(folder) {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    unreadable.push(e.path().unwrap_or(folder).to_path_buf());
                    continue;
                }
            };
            if !entry.file_type().is_file() || !is_audio(entry.path()) {
                continue;
            }
            if entry.path().to_str().is_none() {
                log::warn!("Skipped a file with an unreadable name: {}", entry.path().display());
                continue;
            }
            let modified = entry.metadata().map_or(0, |m| tags::millis(m.modified()));
            // One music folder can be inside another.
            if seen.insert(path_key(entry.path())) {
                files.push((entry.into_path(), modified));
            }
        }
    }
    Walked { files, unreadable }
}

/// Reads one song and puts its cover in the store.
pub fn read_song(path: &Path, covers: &Covers) -> anyhow::Result<Song> {
    let (mut song, cover) = tags::read(path)?;
    song.added = now_ms();
    if let Some(bytes) = cover {
        let key = tags::cover_key(&bytes);
        if covers.contains(key) {
            song.cover = key;
        } else {
            match tags::shrink_cover(&bytes) {
                Ok(small) => {
                    covers.put(key, small);
                    song.cover = key;
                }
                Err(e) => log::warn!("Unusable cover in {}: {e}", path.display()),
            }
        }
    }
    Ok(song)
}

/// `known` are the library's songs. With `reread`, unchanged files are read again too.
pub fn run(
    folders: &[PathBuf],
    known: &[Song],
    reread: bool,
    covers: &Covers,
    cancel: &AtomicBool,
    send: &(dyn Fn(Progress) + Sync),
) {
    let walked = walk(folders);
    let by_path: HashMap<String, &Song> = known.iter().map(|s| (path_key(&s.path), s)).collect();
    let present: HashSet<String> = walked.files.iter().map(|(p, _)| path_key(p)).collect();
    let mut gone: Vec<&Song> = known
        .iter()
        .filter(|s| {
            folders.iter().any(|f| is_inside(&s.path, f))
                && !present.contains(&path_key(&s.path))
                && !walked
                    .unreadable
                    .iter()
                    .any(|u| path_key(u) == path_key(&s.path) || is_inside(&s.path, u))
        })
        .collect();

    let todo: Vec<(&PathBuf, Option<&Song>)> = walked
        .files
        .iter()
        .filter_map(|(path, modified)| {
            let song = by_path.get(&path_key(path)).copied();
            (reread || song.is_none_or(|s| s.modified != *modified)).then_some((path, song))
        })
        .collect();

    let total = todo.len();
    let done = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let moved = Mutex::new(&mut gone);
    for chunk in todo.chunks(256) {
        if cancel.load(Relaxed) {
            return;
        }
        let songs: Vec<Song> = chunk
            .par_iter()
            .filter_map(|(path, old)| {
                let result = read_song(path, covers);
                let n = done.fetch_add(1, Relaxed) + 1;
                if n.is_multiple_of(50) {
                    send(Progress::Step { done: n, total });
                }
                match result {
                    Ok(mut song) => {
                        if let Some(old) = old {
                            (song.id, song.added) = (old.id, old.added);
                        } else {
                            // A renamed or moved file keeps its playlists and listening history.
                            let mut gone = moved.lock().unwrap();
                            let same = |g: &&Song| {
                                g.title == song.title
                                    && g.artists == song.artists
                                    && (g.duration - song.duration).abs() < 0.5
                            };
                            if let Some(i) = gone.iter().position(same) {
                                let old = gone.swap_remove(i);
                                (song.id, song.added) = (old.id, old.added);
                            }
                        }
                        Some(song)
                    }
                    Err(e) => {
                        log::warn!("{e:#}");
                        failed.lock().unwrap().push((*path).clone());
                        None
                    }
                }
            })
            .collect();
        send(Progress::Songs(songs));
    }
    send(Progress::Done {
        gone: gone.into_iter().cloned().collect(),
        failed: failed.into_inner().unwrap(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn wav(path: &Path, frames: u32) {
        let data = frames * 2;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        b.extend(8000u32.to_le_bytes());
        b.extend(16000u32.to_le_bytes());
        b.extend(b"\x02\0\x10\0data");
        b.extend(data.to_le_bytes());
        b.resize(b.len() + data as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    fn scan(folders: &[PathBuf], known: &[Song], covers: &Covers) -> (Vec<Song>, Vec<Song>, usize) {
        let out = Mutex::new((Vec::new(), Vec::new(), 0));
        run(folders, known, false, covers, &AtomicBool::new(false), &|p| {
            let mut out = out.lock().unwrap();
            match p {
                Progress::Songs(s) => out.0.extend(s),
                Progress::Done { gone, failed } => (out.1, out.2) = (gone, failed.len()),
                Progress::Step { .. } => {}
            }
        });
        out.into_inner().unwrap()
    }

    #[test]
    fn finds_new_moved_and_deleted_songs() {
        let dir = crate::test_dir("scan");
        let music = dir.join("Music");
        std::fs::create_dir_all(music.join("sub")).unwrap();
        wav(&music.join("a.wav"), 8000);
        wav(&music.join("sub/b.WAV"), 16000);
        std::fs::write(music.join("broken.mp3"), "nope").unwrap();
        std::fs::write(music.join("notes.txt"), "nope").unwrap();
        let store = Store::open(&dir.join("data")).unwrap();
        let folders = [music.clone(), music.join("sub")];

        let (mut songs, gone, failed) = scan(&folders, &[], &store.covers());
        assert_eq!((songs.len(), gone.len(), failed), (2, 0, 1));
        songs.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(songs[1].title, "b");
        (songs[0].id, songs[1].id, songs[1].added) = (1, 2, 5);

        // Nothing changed: nothing is read again.
        assert_eq!(scan(&folders, &songs, &store.covers()).0.len(), 0);

        // Moving keeps the id; deleting reports it.
        std::fs::rename(music.join("sub/b.WAV"), music.join("b.WAV")).unwrap();
        std::fs::remove_file(music.join("a.wav")).unwrap();
        let (found, gone, _) = scan(&folders, &songs, &store.covers());
        assert_eq!(found.iter().map(|s| (s.id, s.added)).collect::<Vec<_>>(), [(2, 5)]);
        assert_eq!(gone.iter().map(|s| s.id).collect::<Vec<_>>(), [1]);

        // An unplugged drive must not empty the library.
        std::fs::rename(&music, dir.join("away")).unwrap();
        assert_eq!(scan(&folders, &songs, &store.covers()).1.len(), 0);
    }
}
