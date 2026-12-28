//! Everything that is saved to disk.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};

pub type SongId = u32;
/// Songs opened from outside the library get ids from here up and are never saved.
pub const EXTERNAL: SongId = 1 << 31;

pub const EXTENSIONS: [&str; 8] = ["mp3", "wav", "ogg", "aac", "m4r", "m4a", "opus", "flac"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Windows paths differ in case but name the same file.
pub fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// Whether `path` is inside `folder`, ignoring case.
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (path_key(path), path_key(folder));
    path.strip_prefix(folder.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with('\\'))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub id: SongId,
    pub path: PathBuf,
    pub title: String,
    pub artists: Vec<String>,
    /// Empty when unknown.
    pub album: String,
    pub album_artists: Vec<String>,
    pub duration: f32,
    /// 0 when unknown, like the next three.
    pub year: u16,
    pub track: u32,
    pub disc: u32,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub channels: u8,
    /// Milliseconds since 1970, like the next two.
    pub created: i64,
    pub modified: i64,
    pub added: i64,
    /// Key in the cover store, 0 for none.
    pub cover: u64,
}

impl Song {
    pub fn artist_line(&self) -> String {
        if self.artists.is_empty() { "Unknown Artist".into() } else { self.artists.join(", ") }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub skips: u32,
    pub full_listens: u32,
    /// Listens per day; the key is days since 0001-01-01.
    pub listens: BTreeMap<i32, u32>,
    /// (seconds, count)
    pub seeks: Vec<(f32, u32)>,
}

pub fn today() -> i32 {
    Local::now().date_naive().num_days_from_ce()
}

pub fn day_of(ms: i64) -> i32 {
    Local.timestamp_millis_opt(ms).earliest().map_or(0, |d| d.date_naive().num_days_from_ce())
}

pub fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

/// (year, month) of a day number.
pub fn month_of(day: i32) -> (i32, u32) {
    NaiveDate::from_num_days_from_ce_opt(day).map_or((0, 0), |d| (d.year(), d.month()))
}

pub fn format_date(ms: i64) -> String {
    match Local.timestamp_millis_opt(ms).earliest() {
        Some(d) if ms > 0 => d.format("%-d %B %Y, %H:%M").to_string(),
        _ => "Unknown".into(),
    }
}

impl Stats {
    pub fn total(&self) -> u32 {
        self.listens.values().sum()
    }
    pub fn in_month(&self, month: (i32, u32)) -> u32 {
        self.listens.iter().filter(|(d, _)| month_of(**d) == month).map(|(_, n)| n).sum()
    }
    pub fn in_year(&self, year: i32) -> u32 {
        self.listens.iter().filter(|(d, _)| month_of(**d).0 == year).map(|(_, n)| n).sum()
    }
    pub fn add_seeks(&mut self, new: &[(f32, u32)]) {
        for &(at, count) in new {
            match self.seeks.iter_mut().find(|(p, _)| (p - at).abs() < 5.0) {
                Some(near) => near.1 += count,
                None => self.seeks.push((at, count)),
            }
        }
    }
}

/// The playlist of all songs that aren't in another one. Worked out by the library, never saved.
pub const UNORGANIZED: u32 = 0;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub id: u32,
    pub name: String,
    pub songs: Vec<SongId>,
    pub created: i64,
    pub cover: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sort {
    // The aliases are sorts that no longer exist but may still be saved.
    #[default]
    #[serde(alias = "NewestYear", alias = "OldestYear")]
    AToZ,
    ZToA,
    NewestAdded,
    OldestAdded,
    MostListened,
    LeastListened,
    MostListenedMonth,
    LeastListenedMonth,
    ArtistAToZ,
    ArtistZToA,
    /// Artists, then their albums, then the tracks.
    ArtistAlbum,
    AlbumAToZ,
    AlbumZToA,
    TrackUp,
    TrackDown,
    /// As stored: playlist order.
    Custom,
    MostSongs,
    FewestSongs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    All,
    Blacklisted,
    Whitelisted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartPage {
    #[default]
    Songs,
    Search,
    Playlists,
    Folders,
    Artists,
    Albums,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folders: Vec<PathBuf>,
    pub blocked_songs: BTreeSet<SongId>,
    pub blocked_folders: BTreeSet<PathBuf>,

    pub theme: ThemeChoice,
    pub start_page: StartPage,
    pub show_remaining: bool,
    pub seek_step: f32,
    pub track_numbers: bool,
    pub artist_art_in_player: bool,
    pub background_art: bool,
    pub playlist_collage: bool,
    pub shuffle_collage: bool,
    pub reduced_motion: bool,
    pub reduced_motion_on_battery: bool,
    pub keep_awake: bool,
    pub start_with_windows: bool,
    pub start_hidden: bool,
    pub close_to_tray: bool,
    pub verbose_logs: bool,
    pub fuzzy_search: bool,
    pub confirm_blacklist: bool,
    pub mini_on_top: bool,
    pub queue_follows: bool,

    pub volume: f32,
    pub muted: bool,
    /// By name; the ones left alone are not in here.
    pub noise_volumes: BTreeMap<String, f32>,
    pub speed: f64,
    pub shuffle: bool,
    pub repeat: Repeat,

    pub song_sort: Sort,
    pub song_filter: Filter,
    pub album_sort: Sort,
    pub artist_sort: Sort,
    pub playlist_sort: Sort,
    pub folder_sort: Sort,
    pub album_song_sort: Sort,
    pub artist_song_sort: Sort,
    pub playlist_song_sort: Sort,
    pub recent_searches: Vec<String>,
    /// Artist suggestions the user dismissed.
    pub ignored: BTreeSet<String>,

    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    pub mini_window: Option<[i32; 4]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            blocked_songs: BTreeSet::new(),
            blocked_folders: BTreeSet::new(),
            theme: ThemeChoice::System,
            start_page: StartPage::Songs,
            show_remaining: false,
            seek_step: 5.0,
            track_numbers: true,
            artist_art_in_player: true,
            background_art: true,
            playlist_collage: true,
            shuffle_collage: false,
            reduced_motion: false,
            reduced_motion_on_battery: true,
            keep_awake: false,
            start_with_windows: false,
            start_hidden: false,
            close_to_tray: false,
            verbose_logs: false,
            fuzzy_search: true,
            confirm_blacklist: true,
            mini_on_top: false,
            queue_follows: true,
            volume: 0.5,
            muted: false,
            noise_volumes: BTreeMap::new(),
            speed: 1.0,
            shuffle: false,
            repeat: Repeat::Off,
            song_sort: Sort::ArtistAlbum,
            song_filter: Filter::All,
            album_sort: Sort::AToZ,
            artist_sort: Sort::AToZ,
            playlist_sort: Sort::AToZ,
            folder_sort: Sort::AToZ,
            album_song_sort: Sort::TrackUp,
            artist_song_sort: Sort::AToZ,
            playlist_song_sort: Sort::Custom,
            recent_searches: Vec::new(),
            ignored: BTreeSet::new(),
            window: None,
            maximized: false,
            mini_window: None,
        }
    }
}

/// What was playing, to continue after a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub queue: Vec<SongId>,
    pub unshuffled: Option<Vec<SongId>>,
    pub at: usize,
    pub position: f64,
}

pub fn format_time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// "3 hours 12 minutes"
pub fn format_long(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let part = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match (s / 3600, s / 60 % 60) {
        (0, 0) => part(s, "second"),
        (0, m) => part(m, "minute"),
        (h, 0) => part(h, "hour"),
        (h, m) => format!("{} {}", part(h, "hour"), part(m, "minute")),
    }
}

pub fn count(n: usize, what: &str) -> String {
    format!("{} {what}{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// 12701 -> "12,701"
pub fn thousands(n: usize) -> String {
    if n < 1000 { n.to_string() } else { format!("{},{:03}", thousands(n / 1000), n % 1000) }
}

pub fn format_size(bytes: u64) -> String {
    match bytes as f64 {
        b if b >= 1e9 => format!("{:.2} GB", b / 1e9),
        b if b >= 1e6 => format!("{:.1} MB", b / 1e6),
        b => format!("{:.0} KB", b / 1e3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_with_a_removed_sort_still_load() {
        let old =
            r#"{"folders": ["C:\\M"], "song_sort": "NewestYear", "album_sort": "OldestYear"}"#;
        let got: Settings = serde_json::from_str(old).unwrap();
        assert_eq!((got.song_sort, got.album_sort), (Sort::AToZ, Sort::AToZ));
        assert_eq!(got.folders, [PathBuf::from("C:\\M")]);
        assert_eq!(Settings::default().song_sort, Sort::ArtistAlbum);
    }

    #[test]
    fn numbers_and_times_read_well() {
        assert_eq!(count(1_012_701, "song"), "1,012,701 songs");
        assert_eq!(count(1, "song"), "1 song");
        assert_eq!((format_time(59.9), format_time(3725.0)), ("0:59".into(), "1:02:05".into()));
        assert_eq!(format_long(7260.0), "2 hours 1 minute");
        assert!(is_inside(Path::new("C:\\Music\\a.mp3"), Path::new("c:/music/")));
        assert!(!is_inside(Path::new("C:\\Music2\\a.mp3"), Path::new("C:\\Music")));
    }
}
