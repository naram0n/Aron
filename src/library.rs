//! The songs in memory, with the artist, album and folder views derived from them.

use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::model::*;

/// Lowercase without accents, so "Beyonce" finds "Beyoncé".
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}

#[derive(Clone, Debug, Default)]
pub struct Artist {
    pub name: String,
    pub songs: Vec<SongId>,
    /// Titles of the albums they appear on.
    pub albums: Vec<String>,
    pub cover: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Album {
    pub title: String,
    pub artists: Vec<String>,
    pub songs: Vec<SongId>,
    pub year: u16,
    pub cover: u64,
}

struct Folded {
    title: String,
    artists: String,
}

#[derive(Default)]
pub struct Library {
    pub songs: HashMap<SongId, Song>,
    pub external: HashMap<SongId, Song>,
    pub stats: HashMap<SongId, Stats>,
    pub playlists: BTreeMap<u32, Playlist>,
    /// Goes up with every change, so views know when to refresh.
    pub version: u64,

    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub blocked: HashSet<SongId>,
    folded: HashMap<SongId, Folded>,
    artist_index: HashMap<String, usize>,
    album_index: HashMap<String, usize>,
    by_path: HashMap<String, SongId>,
}

impl Library {
    pub fn new(
        songs: HashMap<SongId, Song>,
        stats: HashMap<SongId, Stats>,
        playlists: BTreeMap<u32, Playlist>,
    ) -> Self {
        Self { songs, stats, playlists, ..Default::default() }
    }
    pub fn song(&self, id: SongId) -> Option<&Song> {
        self.songs.get(&id).or_else(|| self.external.get(&id))
    }
    pub fn artist(&self, name: &str) -> Option<&Artist> {
        self.artist_index.get(name).map(|i| &self.artists[*i])
    }
    pub fn album(&self, title: &str) -> Option<&Album> {
        self.album_index.get(title).map(|i| &self.albums[*i])
    }
    pub fn id_of(&self, path: &Path) -> Option<SongId> {
        self.by_path.get(&path_key(path)).copied()
    }
    pub fn next_id(&self) -> SongId {
        self.songs.keys().max().map_or(1, |m| m + 1)
    }
    pub fn seconds(&self, ids: &[SongId]) -> f64 {
        ids.iter().filter_map(|id| self.song(*id)).map(|s| f64::from(s.duration)).sum()
    }

    /// Puts the songs that aren't in any playlist into "Unorganized".
    pub fn playlists_changed(&mut self) {
        self.version += 1;
        self.playlists.remove(&UNORGANIZED);
        let used: HashSet<SongId> =
            self.playlists.values().flat_map(|p| p.songs.iter().copied()).collect();
        let mut songs: Vec<SongId> =
            self.songs.keys().copied().filter(|id| !used.contains(id)).collect();
        songs.sort_unstable();
        let name = "Unorganized".into();
        self.playlists
            .insert(UNORGANIZED, Playlist { id: UNORGANIZED, name, songs, ..Default::default() });
    }

    /// Recomputes everything derived from the songs.
    pub fn refresh(&mut self, settings: &Settings) {
        self.playlists_changed();
        let mut order: Vec<&Song> = self.songs.values().collect();
        order.sort_by_key(|s| s.id);

        self.blocked = order
            .iter()
            .filter(|s| {
                settings.blocked_songs.contains(&s.id)
                    || settings.blocked_folders.iter().any(|f| is_inside(&s.path, f))
            })
            .map(|s| s.id)
            .collect();
        self.by_path = order.iter().map(|s| (path_key(&s.path), s.id)).collect();
        self.folded = order
            .iter()
            .map(|s| (s.id, Folded { title: fold(&s.title), artists: fold(&s.artists.join(", ")) }))
            .collect();

        let (mut artists, mut albums) = (Vec::<Artist>::new(), Vec::<Album>::new());
        let (mut artist_index, mut album_index) = (HashMap::new(), HashMap::new());
        for song in order {
            for name in song
                .artists
                .iter()
                .chain(song.album_artists.iter().filter(|n| !song.artists.contains(n)))
            {
                let i = *artist_index.entry(name.clone()).or_insert_with(|| {
                    artists.push(Artist { name: name.clone(), ..Default::default() });
                    artists.len() - 1
                });
                let artist: &mut Artist = &mut artists[i];
                if song.artists.contains(name) {
                    artist.songs.push(song.id);
                }
                if artist.cover == 0 {
                    artist.cover = song.cover;
                }
                if !song.album.is_empty() && !artist.albums.contains(&song.album) {
                    artist.albums.push(song.album.clone());
                }
            }
            if song.album.is_empty() {
                continue;
            }
            let i = *album_index.entry(song.album.clone()).or_insert_with(|| {
                let title = song.album.clone();
                albums.push(Album { title, ..Default::default() });
                albums.len() - 1
            });
            let album: &mut Album = &mut albums[i];
            album.songs.push(song.id);
            album.year = album.year.max(song.year);
            if album.cover == 0 {
                album.cover = song.cover;
            }
            let from =
                if song.album_artists.is_empty() { &song.artists } else { &song.album_artists };
            for name in from {
                if !album.artists.contains(name) {
                    album.artists.push(name.clone());
                }
            }
        }
        (self.artists, self.albums) = (artists, albums);
        (self.artist_index, self.album_index) = (artist_index, album_index);
    }

    pub fn is_shown(&self, id: SongId, filter: Filter) -> bool {
        match filter {
            Filter::All => true,
            Filter::Blacklisted => self.blocked.contains(&id),
            Filter::Whitelisted => !self.blocked.contains(&id),
        }
    }

    pub fn sort(&self, ids: &mut [SongId], sort: Sort) {
        if sort == Sort::Custom {
            return;
        }
        let empty = Folded { title: String::new(), artists: String::new() };
        let title = |id: &SongId| self.folded.get(id).unwrap_or(&empty).title.as_str();
        let artist = |id: &SongId| self.folded.get(id).unwrap_or(&empty).artists.as_str();
        // Ties always read A to Z, and unknown values come last either way.
        ids.sort_by(|a, b| title_order(title(a), title(b)).then(a.cmp(b)));
        let song = |id: &SongId| self.song(*id);
        let track = |id: &SongId| song(id).map_or((0, 0), |s| (s.disc, s.track));
        let month = month_of(today());
        let listens = |id: &SongId| self.stats.get(id).map_or(0, Stats::total);
        let monthly = |id: &SongId| self.stats.get(id).map_or(0, |s| s.in_month(month));
        match sort {
            Sort::AToZ | Sort::Custom | Sort::MostSongs | Sort::FewestSongs => {}
            Sort::ZToA => ids.reverse(),
            Sort::NewestAdded => ids.sort_by_key(|id| Reverse(song(id).map_or(0, |s| s.added))),
            Sort::OldestAdded => ids.sort_by_key(|id| song(id).map_or(0, |s| s.added)),
            Sort::MostListened => ids.sort_by_cached_key(|id| Reverse(listens(id))),
            Sort::LeastListened => ids.sort_by_cached_key(listens),
            Sort::MostListenedMonth => ids.sort_by_cached_key(|id| Reverse(monthly(id))),
            Sort::LeastListenedMonth => ids.sort_by_cached_key(monthly),
            Sort::ArtistAToZ => ids.sort_by(|a, b| {
                let key = |id| artist(id).is_empty();
                key(a).cmp(&key(b)).then_with(|| title_order(artist(a), artist(b)))
            }),
            Sort::ArtistZToA => ids.sort_by(|a, b| title_order(artist(b), artist(a))),
            Sort::ArtistAlbum => {
                // The album's artist keeps an album together when some songs have guests.
                let keys: HashMap<SongId, (String, String)> = ids
                    .iter()
                    .filter_map(|id| {
                        let s = song(id)?;
                        let artist = s.album_artists.first().or(s.artists.first());
                        Some((*id, (artist.map_or(String::new(), |a| fold(a)), fold(&s.album))))
                    })
                    .collect();
                let none = Default::default();
                let name = |x: &str, y: &str| {
                    x.is_empty().cmp(&y.is_empty()).then_with(|| title_order(x, y))
                };
                let place = |id: &SongId| {
                    let (disc, track) = track(id);
                    (track == 0, disc.max(1), track)
                };
                ids.sort_by(|a, b| {
                    let (x, y) = (keys.get(a).unwrap_or(&none), keys.get(b).unwrap_or(&none));
                    name(&x.0, &y.0)
                        .then_with(|| name(&x.1, &y.1))
                        .then_with(|| place(a).cmp(&place(b)))
                });
            }
            Sort::AlbumAToZ | Sort::AlbumZToA => {
                let names: HashMap<SongId, String> = ids
                    .iter()
                    .map(|id| (*id, song(id).map_or(String::new(), |s| fold(&s.album))))
                    .collect();
                ids.sort_by(|a, b| {
                    let (x, y) = (&names[a], &names[b]);
                    let by_name = match sort {
                        Sort::AlbumAToZ => {
                            x.is_empty().cmp(&y.is_empty()).then_with(|| title_order(x, y))
                        }
                        _ => title_order(y, x),
                    };
                    by_name.then_with(|| track(a).cmp(&track(b)))
                });
            }
            Sort::TrackUp => ids.sort_by_key(|id| (track(id).1 == 0, track(id))),
            Sort::TrackDown => ids.sort_by_key(|id| Reverse(track(id))),
        }
    }

    /// Keeps the songs with every word of the search in their title or artists.
    pub fn filter(&self, ids: &mut Vec<SongId>, query: &str) {
        let query = fold(query);
        ids.retain(|id| {
            self.folded.get(id).is_some_and(|f| {
                query.split_whitespace().all(|w| f.title.contains(w) || f.artists.contains(w))
            })
        });
    }

    /// Finds songs, artists, albums and playlists. Separate keywords with ";" to search for each.
    pub fn search(&self, query: &str, fuzzy: bool) -> Found {
        let queries: Vec<Vec<String>> = query
            .split(';')
            .map(|q| fold(q).split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .filter(|words| !words.is_empty())
            .collect();
        if queries.is_empty() {
            return Found::default();
        }
        let best = |main: &str, more: &str| {
            queries.iter().filter_map(|words| rank(words, main, more, fuzzy)).max()
        };
        fn top<T>(mut all: Vec<(u32, String, T)>) -> Vec<T> {
            all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| title_order(&a.1, &b.1)));
            all.into_iter().map(|x| x.2).collect()
        }
        let songs = self
            .folded
            .iter()
            .filter_map(|(id, f)| Some((best(&f.title, &f.artists)?, f.title.clone(), *id)));
        let artists = self.artists.iter().filter_map(|a| {
            let name = fold(&a.name);
            Some((best(&name, "")?, name, a.name.clone()))
        });
        let albums = self.albums.iter().filter_map(|a| {
            let title = fold(&a.title);
            Some((best(&title, "")?, title, a.title.clone()))
        });
        let playlists = self.playlists.values().filter_map(|p| {
            let name = fold(&p.name);
            Some((best(&name, "")?, name, p.id))
        });
        Found {
            songs: top(songs.collect()),
            artists: top(artists.collect()),
            albums: top(albums.collect()),
            playlists: top(playlists.collect()),
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct Found {
    pub songs: Vec<SongId>,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
    pub playlists: Vec<u32>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.songs.is_empty()
            && self.artists.is_empty()
            && self.albums.is_empty()
            && self.playlists.is_empty()
    }
}

/// Symbols and digits before letters, "2" before "10".
pub fn title_order(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u64;
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(d.into());
                        it.next();
                    }
                    n
                };
                match number(&mut x).cmp(&number(&mut y)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(p), Some(q)) => match (p.is_alphanumeric(), p).cmp(&(q.is_alphanumeric(), q)) {
                Ordering::Equal => {
                    x.next();
                    y.next();
                }
                other => return other,
            },
        }
    }
}

/// Whether a name has every word of the search in it.
pub fn matches(name: &str, query: &str) -> bool {
    let name = fold(name);
    fold(query).split_whitespace().all(|w| name.contains(w))
}

/// How well all words match; None when one of them doesn't.
fn rank(words: &[String], main: &str, more: &str, fuzzy: bool) -> Option<u32> {
    let whole = words.join(" ");
    let mut score = if main == whole {
        1000
    } else if main.starts_with(&whole) {
        500
    } else if main.contains(&whole) {
        250
    } else {
        0
    };
    for word in words {
        score += if starts_a_word(main, word) {
            60
        } else if main.contains(word.as_str()) {
            40
        } else if starts_a_word(more, word) {
            30
        } else if more.contains(word.as_str()) {
            20
        } else if fuzzy && (nearly_contains(main, word) || nearly_contains(more, word)) {
            5
        } else {
            return None;
        };
    }
    Some(score)
}

fn starts_a_word(text: &str, word: &str) -> bool {
    text.match_indices(word)
        .any(|(i, _)| text[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric()))
}

/// Allows one typo in words of four letters and two from eight.
fn nearly_contains(text: &str, word: &str) -> bool {
    let word: Vec<char> = word.chars().collect();
    let allowed = match word.len() {
        0..=3 => return false,
        4..=7 => 1,
        _ => 2,
    };
    let mut other = Vec::new();
    text.split(|c: char| !c.is_alphanumeric()).any(|w| {
        other.clear();
        // Compare with the beginning of longer words, so half-typed ones match too.
        other.extend(w.chars().take(word.len() + allowed));
        other.len() + allowed >= word.len() && distance(&word, &other) <= allowed
    })
}

/// Edits (insert, delete, replace, swap neighbours) from `a` to any beginning of `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut next = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            next[j] = (row[j - 1] + same).min(row[j] + 1).min(next[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                next[j] = next[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut row, next);
    }
    row.into_iter().min().unwrap_or(0)
}

/// Splits names like "A feat. B & C".
pub fn split_artists(name: &str) -> Vec<String> {
    let mut parts = vec![name.to_owned()];
    for by in
        [" feat. ", " Feat. ", " ft. ", " Ft. ", " and ", " | ", " / ", " \\ ", "&", ",", ";", "·"]
    {
        parts = parts.iter().flat_map(|p| p.split(by)).map(|p| p.trim().to_owned()).collect();
    }
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Finds "(feat. X)" in a title: the names, and the title without it.
pub fn featured_in_title(title: &str) -> Option<(Vec<String>, String)> {
    let lower = title.to_ascii_lowercase();
    let (start, len) = ["feat. ", "ft. ", "featuring "].iter().find_map(|w| {
        lower
            .match_indices(w)
            .find(|(i, _)| *i > 0 && matches!(lower.as_bytes()[i - 1], b' ' | b'(' | b'['))
            .map(|(i, _)| (i, w.len()))
    })?;
    let bracket = title[..start].chars().next_back().filter(|c| matches!(c, '(' | '['));
    let close = match bracket {
        Some('(') => ')',
        Some(_) => ']',
        None => '\0',
    };
    let rest = &title[start + len..];
    let end = rest.find(close).unwrap_or(rest.len());
    let names = split_artists(&rest[..end]);
    let head = title[..start - bracket.map_or(0, char::len_utf8)].trim_end();
    let tail = rest[end..].trim_start_matches(close);
    (!names.is_empty() && !head.is_empty()).then(|| (names, format!("{head}{tail}")))
}

/// Folders that hold songs, as a tree.
#[derive(Clone, Debug, Default)]
pub struct Folder {
    pub path: PathBuf,
    pub songs: Vec<SongId>,
    pub children: Vec<Folder>,
}

impl Folder {
    pub fn all_songs(&self) -> Vec<SongId> {
        let mut out = self.songs.clone();
        for child in &self.children {
            out.extend(child.all_songs());
        }
        out
    }
    pub fn find(&self, path: &Path) -> Option<&Folder> {
        if self.path == path {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(path))
    }
}

pub fn folder_tree(lib: &Library, roots: &[PathBuf]) -> Vec<Folder> {
    let mut by_folder: BTreeMap<PathBuf, Vec<SongId>> = BTreeMap::new();
    for song in lib.songs.values() {
        if let Some(parent) = song.path.parent() {
            by_folder.entry(parent.to_path_buf()).or_default().push(song.id);
        }
    }
    fn insert(folder: &mut Folder, path: &Path, songs: Vec<SongId>) {
        let Ok(rest) = path.strip_prefix(&folder.path) else { return };
        let Some(first) = rest.components().next() else {
            folder.songs = songs;
            return;
        };
        let child = folder.path.join(first);
        let i = folder.children.iter().position(|c| c.path == child).unwrap_or_else(|| {
            folder.children.push(Folder { path: child, ..Default::default() });
            folder.children.len() - 1
        });
        insert(&mut folder.children[i], path, songs);
    }
    // A music folder inside another one shows up as part of that one.
    let tops = roots.iter().filter(|r| !roots.iter().any(|o| is_inside(r, o)));
    let mut out: Vec<Folder> =
        tops.map(|r| Folder { path: r.clone(), ..Default::default() }).collect();
    for (path, songs) in by_folder {
        if let Some(root) = out.iter_mut().find(|r| path.starts_with(&r.path)) {
            insert(root, &path, songs);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(songs: &[(&str, &[&str], &str, u16)]) -> Library {
        let mut lib = Library::default();
        for (i, (title, artists, album, year)) in songs.iter().enumerate() {
            let id = i as SongId + 1;
            lib.songs.insert(
                id,
                Song {
                    id,
                    title: (*title).into(),
                    artists: artists.iter().map(|a| (*a).into()).collect(),
                    album: (*album).into(),
                    year: *year,
                    path: format!("C:\\Music\\{album}\\{title}.mp3").into(),
                    ..Default::default()
                },
            );
        }
        lib.refresh(&Settings::default());
        lib
    }

    #[test]
    fn groups_sorts_and_blocks() {
        let mut lib = library(&[
            ("Zebra", &["Ann", "Bob"], "One", 2001),
            ("apple 10", &["Bob"], "One", 0),
            ("Apple 2", &["Cy"], "", 1999),
            ("Élan", &[], "Two", 2005),
        ]);
        let sorted = |lib: &Library, sort| {
            let mut ids = vec![1, 2, 3, 4];
            lib.sort(&mut ids, sort);
            ids
        };
        assert_eq!(sorted(&lib, Sort::AToZ), [3, 2, 4, 1]);
        assert_eq!(sorted(&lib, Sort::ZToA), [1, 4, 2, 3]);
        assert_eq!(sorted(&lib, Sort::ArtistAToZ), [1, 2, 3, 4]);
        assert_eq!(sorted(&lib, Sort::Custom), [1, 2, 3, 4]);
        assert_eq!(lib.artist("Bob").unwrap().songs, [1, 2]);
        assert_eq!(lib.album("One").unwrap().artists, ["Ann", "Bob"]);

        let settings = Settings {
            blocked_songs: [3].into(),
            blocked_folders: ["c:\\music\\one".into()].into(),
            ..Default::default()
        };
        lib.refresh(&settings);
        assert_eq!(lib.blocked, [1, 2, 3].into());
    }

    #[test]
    fn artist_then_album_keeps_albums_together() {
        let mut lib = library(&[
            ("No artist", &[], "One", 0),
            ("Second", &["Bob", "Ann"], "Two", 0),
            ("Loose", &["Bob"], "", 0),
            ("Disc 2", &["Bob"], "Two", 0),
            ("Guest first", &["Zed", "Bob"], "Two", 0),
            ("Later", &["Bob"], "One", 0),
            ("Other", &["ann"], "Zoo", 0),
        ]);
        for (id, disc, track) in [(2, 0, 2), (4, 2, 1), (5, 1, 1)] {
            let song = lib.songs.get_mut(&id).unwrap();
            (song.disc, song.track, song.album_artists) = (disc, track, vec!["Bob".into()]);
        }
        lib.refresh(&Settings::default());
        let mut ids = vec![1, 2, 3, 4, 5, 6, 7];
        lib.sort(&mut ids, Sort::ArtistAlbum);
        assert_eq!(ids, [7, 6, 5, 2, 4, 3, 1]);
    }

    #[test]
    fn search_finds_typos_accents_and_several_keywords() {
        let lib = library(&[
            ("Halo", &["Beyoncé"], "I Am", 2008),
            ("Runaway", &["Kanye West"], "Twisted Fantasy", 2010),
            ("Run", &["Other"], "", 0),
        ]);
        assert_eq!(lib.search("beyonce", false).songs, [1]);
        assert_eq!(lib.search("run", false).songs, [3, 2], "exact match first");
        assert_eq!(lib.search("kanye runaway", false).songs, [2]);
        assert_eq!(lib.search("rnuaway", true).songs, [2]);
        assert!(lib.search("rnuaway", false).is_empty());
        assert_eq!(lib.search("halo; run", false).songs.len(), 3);
        assert_eq!(lib.search("fantasy", false).albums, ["Twisted Fantasy"]);
        assert!(lib.search(" ; ", true).is_empty());
    }

    #[test]
    fn splits_names_and_finds_features() {
        assert_eq!(split_artists("A feat. B & C, D"), ["A", "B", "C", "D"]);
        assert_eq!(split_artists("AC/DC"), ["AC/DC"]);
        assert_eq!(
            featured_in_title("Song (feat. X & Y) [Live]"),
            Some((vec!["X".into(), "Y".into()], "Song [Live]".into()))
        );
        assert_eq!(featured_in_title("Song ft. X"), Some((vec!["X".into()], "Song".into())));
        assert_eq!(featured_in_title("Defeat. It"), None);
    }

    #[test]
    fn builds_the_folder_tree() {
        let lib = library(&[("a", &[], "x", 0), ("b", &[], "x\\y", 0)]);
        let tree = folder_tree(&lib, &["C:\\Music".into(), "C:\\Music\\x".into()]);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].all_songs().len(), 2);
        assert_eq!(tree[0].find(Path::new("C:\\Music\\x\\y")).unwrap().songs, [2]);
    }
}
