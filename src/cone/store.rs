//! Everything Cone remembers: settings, folders, progress, playlists. One JSON file.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Sort {
    Name,
    Newest,
    Largest,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: f32,
    pub muted: bool,
    pub resume: bool,
    pub autoplay_next: bool,
    pub loop_file: bool,
    pub keep_history: bool,
    pub skip_short: f64,
    pub skip_long: f64,
    pub hide_after: f32,
    pub sort: Sort,
    pub grid: bool,
    pub eq_on: bool,
    pub eq: [f32; 10],
    pub sub_on: bool,
    pub sub_size: f32,
    pub sub_color: [u8; 3],
    pub sub_background: f32,
    pub sub_bottom: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            resume: true,
            autoplay_next: true,
            loop_file: false,
            keep_history: true,
            skip_short: 10.0,
            skip_long: 60.0,
            hide_after: 3.0,
            sort: Sort::Name,
            grid: true,
            eq_on: false,
            eq: [0.0; 10],
            sub_on: true,
            sub_size: 1.0,
            sub_color: [255, 255, 255],
            sub_background: 0.0,
            sub_bottom: 0.06,
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub position: f64,
    pub duration: f64,
    pub last_played: u64,
    pub favorite: bool,
    pub bookmarks: Vec<f64>,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        if self.duration > 0.0 { (self.position / self.duration).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    /// Worth resuming: past the first seconds and not in the last ones.
    pub fn resumable(&self) -> bool {
        self.position > 10.0 && self.duration - self.position > 15.0
    }
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub items: Vec<PathBuf>,
}

impl Playlist {
    /// Each video once: rows are found by their file.
    pub fn add(&mut self, path: PathBuf) {
        if !self.items.contains(&path) {
            self.items.push(path);
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub settings: Settings,
    pub folders: Vec<PathBuf>,
    progress: HashMap<PathBuf, Progress>,
    pub playlists: Vec<Playlist>,
    pub streams: Vec<String>,
}

impl Data {
    pub fn clear_history(&mut self) {
        // favorites and bookmarks are the user's own work, they stay
        self.progress.retain(|_, p| {
            (p.position, p.last_played) = (0.0, 0);
            p.favorite || !p.bookmarks.is_empty()
        });
        self.streams.clear();
    }
}

pub struct Store {
    pub data: Data,
    file: PathBuf,
    saved: Data,
    /// The file is there but could not be read: saving would wipe it.
    pub locked: bool,
    /// Counts the changes to the progress, for lists made from it.
    pub version: u64,
}

impl Store {
    pub fn open(file: PathBuf) -> Self {
        let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        let mut read = fs::read(&file);
        // a virus scanner or a backup lets go of it soon
        for _ in 0..10 {
            if read.as_ref().err().is_none_or(missing) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            read = fs::read(&file);
        }
        let mut locked = read.as_ref().is_err_and(|e| !missing(e));
        let data = read.ok().map(|bytes| {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                // never overwrite a file we could not read: keep it for the user
                locked = fs::rename(&file, file.with_extension("json.broken")).is_err();
                Data::default()
            })
        });
        let data: Data = data.unwrap_or_default();
        Self { saved: data.clone(), data, file, locked, version: 0 }
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if self.locked || self.data == self.saved {
            return Ok(());
        }
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        // a crash in the middle leaves the old file whole
        let temp = self.file.with_extension("json.new");
        let mut out = fs::File::create(&temp)?;
        out.write_all(&serde_json::to_vec_pretty(&self.data)?)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, &self.file)?;
        self.saved = self.data.clone();
        Ok(())
    }

    pub fn progress(&self, path: &Path) -> Option<&Progress> {
        self.data.progress.get(path)
    }
    pub fn all_progress(&self) -> &HashMap<PathBuf, Progress> {
        &self.data.progress
    }
    pub fn change_progress(&mut self, path: &Path) -> &mut Progress {
        self.version += 1;
        self.data.progress.entry(path.to_path_buf()).or_default()
    }
    pub fn clear_history(&mut self) {
        self.version += 1;
        self.data.clear_history();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cone-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("cone.json")
    }

    #[test]
    fn survives_a_restart() {
        let file = temp("restart");
        let mut store = Store::open(file.clone());
        store.data.settings.volume = 0.4;
        store.data.progress.insert("C:/a.mp4".into(), Progress { position: 30.0, duration: 90.0, ..Default::default() });
        store.save().unwrap();
        assert_eq!(Store::open(file.clone()).data, store.data);
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn keeps_a_broken_file() {
        let file = temp("broken");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(Store::open(file.clone()).data, Data::default());
        assert_eq!(fs::read_to_string(file.with_extension("json.broken")).unwrap(), "{ not json");
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_locked_file_is_never_overwritten() {
        use std::os::windows::fs::OpenOptionsExt;
        let file = temp("locked");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, r#"{"streams":["mine"]}"#).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let mut store = Store::open(file.clone());
        drop(lock);
        assert!(store.locked);
        store.data.settings.volume = 0.1;
        store.save().unwrap();
        assert_eq!(Store::open(file.clone()).data.streams, ["mine"]);
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn clearing_history_keeps_bookmarks() {
        let mut data = Data { streams: vec!["https://name:password@example.com".into()], ..Default::default() };
        data.progress.insert("a".into(), Progress { position: 5.0, last_played: 9, bookmarks: vec![1.0], ..Default::default() });
        data.progress.insert("b".into(), Progress { position: 5.0, last_played: 9, ..Default::default() });
        data.clear_history();
        assert!(data.progress.len() == 1 && data.streams.is_empty());
        assert_eq!((data.progress[Path::new("a")].position, data.progress[Path::new("a")].last_played), (0.0, 0));
    }

    #[test]
    fn a_playlist_has_each_video_once() {
        let mut list = Playlist::default();
        ["a", "b", "a"].into_iter().for_each(|p| list.add(p.into()));
        assert_eq!(list.items, [PathBuf::from("a"), "b".into()]);
    }

    #[test]
    fn unknown_and_missing_fields_are_fine() {
        let data: Data = serde_json::from_str(r#"{"settings":{"volume":0.5,"future":1}}"#).unwrap();
        assert_eq!(data.settings.volume, 0.5);
        assert!(data.settings.resume);
    }

    #[test]
    fn resume_skips_start_and_end() {
        let at = |position| Progress { position, duration: 100.0, ..Default::default() }.resumable();
        assert!(!at(5.0) && at(50.0) && !at(95.0));
    }
}
