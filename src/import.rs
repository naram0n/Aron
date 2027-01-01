//! Reads the data folder of Nora or the earlier, Electron-based Aron, and playlist files.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{model::*, tags};

#[derive(Default)]
pub struct Imported {
    /// Songs with id 0; `modified` is 0 so that the next scan reads the files themselves.
    pub songs: Vec<Song>,
    pub stats: HashMap<usize, Stats>,
    /// Playlists whose songs are indexes into `songs`, with their artwork.
    pub playlists: Vec<(Playlist, Option<Vec<u8>>)>,
    pub blocked_songs: Vec<usize>,
    pub blocked_folders: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    pub theme: Option<ThemeChoice>,
    pub settings: Option<Settings>,
}

/// Bassed's own export file.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Backup {
    pub settings: Settings,
    pub songs: Vec<Song>,
    pub stats: HashMap<SongId, Stats>,
    pub playlists: Vec<Playlist>,
    /// Playlist pictures; everything else is read from the songs again.
    pub covers: Vec<(u64, Vec<u8>)>,
}

pub fn read_backup(path: &Path) -> Result<Imported> {
    let backup: Backup =
        serde_json::from_slice(&fs::read(path)?).context("This isn't a Bassed data file")?;
    let index: HashMap<SongId, usize> =
        backup.songs.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let covers: HashMap<u64, Vec<u8>> = backup.covers.into_iter().collect();
    let find = |id: &SongId| index.get(id).copied();
    Ok(Imported {
        stats: backup.stats.into_iter().filter_map(|(id, s)| Some((find(&id)?, s))).collect(),
        playlists: backup
            .playlists
            .into_iter()
            .map(|mut p| {
                p.songs = p.songs.iter().filter_map(|id| Some(find(id)? as SongId)).collect();
                let art = covers.get(&p.cover).cloned();
                (p, art)
            })
            .collect(),
        blocked_songs: backup.settings.blocked_songs.iter().filter_map(find).collect(),
        blocked_folders: backup.settings.blocked_folders.iter().cloned().collect(),
        folders: backup.settings.folders.clone(),
        theme: None,
        settings: Some(backup.settings),
        // Modified 0 makes the next scan read each file, which also restores the covers.
        songs: backup
            .songs
            .into_iter()
            .map(|s| Song { id: 0, modified: 0, cover: 0, ..s })
            .collect(),
    })
}

fn load(dir: &Path, name: &str) -> Result<Value> {
    let bytes = fs::read(dir.join(name)).with_context(|| format!("Couldn't read {name}"))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{name} is damaged"))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn people(v: &Value, key: &str) -> Vec<String> {
    list(v, key).iter().map(|a| string(&a["name"])).filter(|n| !n.is_empty()).collect()
}

pub fn read(dir: &Path) -> Result<Imported> {
    let songs = load(dir, "songs.json")?;
    let mut out = Imported::default();
    let mut index = HashMap::new();
    let mut by_path = HashMap::new();
    for s in list(&songs, "songs") {
        let path = PathBuf::from(string(&s["path"]));
        if !path.is_absolute() || !is_audio(&path) {
            continue;
        }
        // Nora sometimes lists one file twice.
        let new = out.songs.len();
        let i = *by_path.entry(path_key(&path)).or_insert(new);
        index.insert(string(&s["songId"]), i);
        if i != new {
            continue;
        }
        out.songs.push(Song {
            path,
            title: string(&s["title"]),
            artists: people(s, "artists"),
            album: string(&s["album"]["name"]),
            album_artists: people(s, "albumArtists"),
            duration: number(&s["duration"]) as f32,
            year: number(&s["year"]) as u16,
            track: number(&s["trackNo"]) as u32,
            disc: number(&s["discNo"]) as u32,
            bitrate: (number(&s["bitrate"]) / 1000.0) as u32,
            sample_rate: number(&s["sampleRate"]) as u32,
            channels: number(&s["noOfChannels"]) as u8,
            created: number(&s["createdDate"]) as i64,
            added: number(&s["addedDate"]) as i64,
            ..Default::default()
        });
    }

    // Any of the others may not exist yet. One that's there but unreadable is an error, so that
    // nothing gets lost without a word.
    let optional = |name: &str| {
        if dir.join(name).exists() { load(dir, name) } else { Ok(Value::Null) }
    };
    for d in list(&optional("listening_data.json")?, "listeningData") {
        let Some(i) = index.get(d["songId"].as_str().unwrap_or_default()) else { continue };
        let mut listens = std::collections::BTreeMap::new();
        for year in list(d, "listens") {
            for pair in list(year, "listens") {
                let (at, n) = (number(&pair[0]) as i64, number(&pair[1]) as u32);
                if at > 0 && n > 0 {
                    *listens.entry(day_of(at)).or_insert(0) += n;
                }
            }
        }
        let stats: &mut Stats = out.stats.entry(*i).or_default();
        // Nora sometimes keeps several copies of one record; take the highest of each.
        stats.skips = stats.skips.max(number(&d["skips"]) as u32);
        stats.full_listens = stats.full_listens.max(number(&d["fullListens"]) as u32);
        for (day, n) in listens {
            let known = stats.listens.entry(day).or_insert(0);
            *known = n.max(*known);
        }
        if stats.seeks.is_empty() {
            let seeks: Vec<_> = list(d, "seeks")
                .iter()
                .map(|s| (number(&s["position"]) as f32, number(&s["seeks"]) as u32))
                .collect();
            stats.add_seeks(&seeks);
        }
    }
    out.stats.retain(|_, s| *s != Stats::default());

    for p in list(&optional("playlists.json")?, "playlists") {
        let (id, name) = (string(&p["playlistId"]), string(&p["name"]));
        if matches!(id.as_str(), "Favorites" | "History") {
            continue;
        }
        let songs = list(p, "songs")
            .iter()
            .filter_map(|s| index.get(s.as_str()?).map(|i| *i as SongId))
            .collect();
        let created = p["createdDate"]
            .as_i64()
            .or_else(|| {
                let date = chrono::DateTime::parse_from_rfc3339(p["createdDate"].as_str()?);
                Some(date.ok()?.timestamp_millis())
            })
            .unwrap_or_else(now_ms);
        // Ids are plain letters and digits; anything else can't be one of its files.
        let art = (p["isArtworkAvailable"] == true && id.chars().all(char::is_alphanumeric))
            .then(|| fs::read(dir.join(format!("song_covers/playlists/{id}.webp"))).ok())
            .flatten()
            .and_then(|bytes| tags::shrink_cover(&bytes).ok());
        out.playlists.push((Playlist { name, songs, created, ..Default::default() }, art));
    }

    let blocked = optional("blacklist.json")?;
    let blocked = if blocked["blacklist"].is_object() { &blocked["blacklist"] } else { &blocked };
    out.blocked_songs = list(blocked, "songBlacklist")
        .iter()
        .filter_map(|s| index.get(s.as_str()?).copied())
        .collect();
    out.blocked_folders =
        list(blocked, "folderBlacklist").iter().map(|f| PathBuf::from(string(f))).collect();

    let user = optional("userData.json")?;
    let user = if user["userData"].is_object() { &user["userData"] } else { &user };
    out.folders =
        list(user, "musicFolders").iter().map(|f| PathBuf::from(string(&f["path"]))).collect();
    out.folders.retain(|f| f.is_absolute());
    let theme = &user["theme"];
    out.theme = theme.is_object().then(|| match (&theme["useSystemTheme"], &theme["isDarkMode"]) {
        (Value::Bool(true), _) => ThemeChoice::System,
        (_, Value::Bool(true)) => ThemeChoice::Dark,
        _ => ThemeChoice::Light,
    });
    Ok(out)
}

/// The song paths in an .m3u or .m3u8 file.
pub fn read_m3u(path: &Path) -> Result<Vec<PathBuf>> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let base = path.parent().unwrap_or(Path::new(""));
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        // Tidies "..\Music" so it matches the library.
        .filter_map(|l| std::path::absolute(base.join(l)).ok())
        .collect())
}

pub fn write_m3u(path: &Path, songs: &[&Song]) -> Result<()> {
    let mut out = String::from("#EXTM3U\r\n");
    for s in songs {
        out += &format!(
            "#EXTINF:{},{} - {}\r\n{}\r\n",
            s.duration.round(),
            s.artists.join(", "),
            s.title,
            s.path.display()
        );
    }
    Ok(fs::write(path, out)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_old_data() {
        let dir = crate::test_dir("import");
        let write = |name: &str, v: Value| fs::write(dir.join(name), v.to_string()).unwrap();
        let song = |id: &str| {
            serde_json::json!({"songId": id, "title": id, "path": format!("C:\\M\\{id}.opus"),
                "artists": [{"artistId": "x", "name": "Ann"}], "album": {"name": "Al"},
                "duration": 61.5, "year": 2001, "bitrate": 251166.3, "addedDate": 1773619785075i64})
        };
        write(
            "songs.json",
            serde_json::json!({"version": "3", "songs": [song("a"), song("a"), song("b")]}),
        );
        let record = |n: u32| {
            serde_json::json!({"songId": "b", "skips": n, "fullListens": 1,
            "listens": [{"year": 2026, "listens": [[1773619785075i64, n], [1773619785075i64, 1]]}]})
        };
        write(
            "listening_data.json",
            serde_json::json!({"listeningData": [record(2), record(5), {}]}),
        );
        write(
            "playlists.json",
            serde_json::json!({"playlists": [
            {"playlistId": "History", "name": "History", "songs": ["a"]},
            {"playlistId": "p1", "name": "Mine", "songs": ["b", "gone", "a"]}]}),
        );
        write(
            "blacklist.json",
            serde_json::json!({"blacklist": {"songBlacklist": ["a"], "folderBlacklist": []}}),
        );
        write(
            "userData.json",
            serde_json::json!({"userData": {
            "theme": {"isDarkMode": true, "useSystemTheme": false},
            "musicFolders": [{"path": "C:\\M"}]}}),
        );

        let got = read(&dir).unwrap();
        assert_eq!(got.songs.len(), 2);
        assert_eq!((got.songs[1].bitrate, got.songs[1].modified), (251, 0));
        assert_eq!(got.stats[&1].skips, 5, "duplicates aren't added up");
        assert_eq!(got.stats[&1].total(), 6);
        assert_eq!(got.playlists.len(), 1);
        assert_eq!(got.playlists[0].0.songs, [1, 0]);
        assert_eq!((got.blocked_songs, got.theme), (vec![0], Some(ThemeChoice::Dark)));
        assert_eq!(got.folders, [PathBuf::from("C:\\M")]);
        assert!(read(&dir.join("nothing")).is_err());
        fs::write(dir.join("playlists.json"), "{\"playlists\": [").unwrap();
        assert!(read(&dir).is_err(), "half a file isn't an empty one");
    }

    #[test]
    fn playlists_keep_their_order() {
        let dir = crate::test_dir("m3u");
        let songs =
            ["C:\\b.mp3", "C:\\ä.mp3"].map(|p| Song { path: p.into(), ..Default::default() });
        let file = dir.join("x.m3u8");
        write_m3u(&file, &[&songs[0], &songs[1]]).unwrap();
        assert_eq!(read_m3u(&file).unwrap(), [songs[0].path.clone(), songs[1].path.clone()]);
        fs::write(&file, "\u{feff}..\\up.mp3\n").unwrap();
        assert_eq!(read_m3u(&file).unwrap(), [dir.parent().unwrap().join("up.mp3")]);
    }
}
