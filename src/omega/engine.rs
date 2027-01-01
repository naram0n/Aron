//! Everything except the window: link checks, yt-dlp command lines, Spotify track lists, running downloads.
use super::tools;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROGRESS: &str = "OMEGA-PROGRESS|";
const SAVED: &str = "OMEGA-SAVED|";

pub const VIDEO: [&str; 6] = ["Best video", "2160p", "1440p", "1080p", "720p", "480p"];
pub const AUDIO: [&str; 4] = ["Opus", "M4A", "MP3", "Original audio"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Site {
    YouTube,
    SoundCloud,
    Bandcamp,
    Spotify,
}

impl Site {
    pub const ALL: [Site; 4] = [Site::YouTube, Site::SoundCloud, Site::Bandcamp, Site::Spotify];

    pub fn name(self) -> &'static str {
        match self {
            Site::YouTube => "YouTube",
            Site::SoundCloud => "SoundCloud",
            Site::Bandcamp => "Bandcamp",
            Site::Spotify => "Spotify",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Site::YouTube => "Enter a video, playlist or channel URL to add to the queue",
            Site::SoundCloud => "Enter a track, set or artist URL to add to the queue",
            Site::Bandcamp => "Enter a track, album or artist URL (artist = whole discography)",
            Site::Spotify => "Enter a track, album or public playlist URL",
        }
    }

    pub fn formats(self) -> Vec<&'static str> {
        match self {
            Site::YouTube => [&VIDEO[..], &AUDIO[..]].concat(),
            _ => AUDIO.to_vec(),
        }
    }

    fn domains(self) -> &'static [&'static str] {
        match self {
            Site::YouTube => &["youtube.com", "youtu.be"],
            Site::SoundCloud => &["soundcloud.com"],
            Site::Bandcamp => &["bandcamp.com"],
            Site::Spotify => &["spotify.com"],
        }
    }

    /// Folder and file name templates for yt-dlp. Spotify names its own files.
    fn template(self) -> (&'static str, &'static str) {
        match self {
            Site::YouTube => ("%(playlist_title|.)s", "%(title)s [%(id)s].%(ext)s"),
            Site::SoundCloud => ("%(playlist_title|.)s", "%(uploader)s - %(title)s [%(id)s].%(ext)s"),
            Site::Bandcamp => (
                "%(album_artist,artist,uploader)s/%(album|Singles)s",
                "%(track_number&{:02d} |)s%(track,title)s.%(ext)s",
            ),
            Site::Spotify => (".", "%(title)s.%(ext)s"),
        }
    }
}

pub fn check_url(site: Site, url: &str) -> Result<(), String> {
    let uri = url.parse::<ureq::http::Uri>().ok();
    let host = uri
        .filter(|u| matches!(u.scheme_str(), Some("http" | "https")))
        .and_then(|u| u.host().map(str::to_lowercase))
        .ok_or_else(|| format!("Not a web link: {url}"))?;
    let owner = Site::ALL.into_iter().find(|s| {
        s.domains().iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|rest| rest.ends_with('.')))
    });
    match owner {
        Some(owner) if owner == site => Ok(()),
        Some(owner) => Err(format!("That is a {} link. Select {} first.", owner.name(), owner.name())),
        // Bandcamp artists can use their own domain, so an unknown host is allowed there.
        None if site == Site::Bandcamp => Ok(()),
        None => Err(format!("Not a {} link: {url}", site.name())),
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub site: Site,
    pub url: String,
    pub format: &'static str,
    pub folder: PathBuf,
    pub playlist: bool,
    pub subs: bool,
    pub tags: bool,
    pub cover: bool,
}

fn build_args(job: &Job, folder: &Path, url: &str, name: Option<&str>) -> Vec<String> {
    let (dir, file) = job.site.template();
    let mut args: Vec<String> = [
        "--newline", "--encoding", "utf-8", "--no-quiet", "--no-simulate", "--progress", "--progress-template",
        &format!(
            "download:{PROGRESS}%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s|\
             %(info.playlist_autonumber)s|%(info.n_entries)s"
        ),
        "--print", &format!("after_move:{SAVED}%(filepath)s"),
        "-P", &folder.to_string_lossy(),
        "-o", &name.map_or(format!("{dir}/{file}"), str::to_string),
    ]
    .map(str::to_string)
    .to_vec();
    let mut add = |more: &[&str]| args.extend(more.iter().map(|s| s.to_string()));

    if AUDIO.contains(&job.format) {
        add(&["-f", "ba/b", "-x"]);
        match job.format {
            // Prefer a source that is already Opus: it is then copied, not re-encoded.
            "Opus" => add(&["-S", "lang,acodec:opus", "--audio-format", "opus"]),
            "M4A" => add(&["--audio-format", "m4a", "--audio-quality", "0"]),
            "MP3" => add(&["--audio-format", "mp3", "--audio-quality", "0"]),
            _ => {}
        }
    } else {
        let res = match job.format.strip_suffix('p') {
            Some(height) => format!("res:{height},fps,ext:mp4:m4a"),
            None => "res,fps,ext:mp4:m4a".into(),
        };
        add(&["-S", &res, "--merge-output-format", "mp4/mkv"]);
        if job.subs {
            // no-keep-subs drops the loose subtitle file once it is embedded
            add(&["--write-subs", "--write-auto-subs", "--sub-langs", "en,en-US,en-GB", "--embed-subs",
                "--compat-options", "no-keep-subs"]);
        }
    }
    if job.tags {
        add(&["--embed-metadata", "--embed-thumbnail"]);
    }
    if job.cover && job.site == Site::Bandcamp {
        add(&["--write-thumbnail", "--convert-thumbnails", "jpg", "-o", &format!("thumbnail:{dir}/cover.%(ext)s")]);
    }
    match job.site {
        Site::YouTube => add(&[if job.playlist { "--yes-playlist" } else { "--no-playlist" }]),
        Site::Spotify => add(&["-I", "1"]), // the first search hit
        _ => {}
    }
    add(&["--", url]);
    args
}

fn yt_dlp() -> Command {
    let mut cmd = Command::new(tools::dir().join("yt-dlp.exe"));
    // yt-dlp looks for ffmpeg and Deno there: Bassed's own come first.
    let mut path = tools::dir().as_os_str().to_owned();
    path.push(";");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    cmd.stdin(Stdio::null()).env("PATH", path).creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[derive(Debug, Default, PartialEq)]
pub struct Info {
    pub title: String,
    pub detail: String,
    pub thumbnail: Option<String>,
}

/// Look up what a link points to, for its card in the queue.
pub fn fetch_info(site: Site, url: &str, playlist: bool) -> Result<Info, String> {
    if site == Site::Spotify {
        return Ok(fetch_spotify(url)?.info);
    }
    // Only the first time, until they have arrived. The page tells how far they are.
    while !tools::ready() {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let _in_use = tools::IN_USE.read().unwrap();
    let mut cmd = yt_dlp();
    cmd.args(["-J", "--flat-playlist", "--encoding", "utf-8"]);
    if site == Site::YouTube {
        cmd.arg(if playlist { "--yes-playlist" } else { "--no-playlist" });
    }
    let out = cmd.args(["--", url]).output().map_err(|e| format!("Could not start yt-dlp: {e}"))?;
    let data: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if !data.is_object() {
        let log = String::from_utf8_lossy(&out.stderr);
        let error = log.lines().rfind(|l| l.starts_with("ERROR")).unwrap_or("yt-dlp returned nothing");
        return Err(error.to_string());
    }
    Ok(parse_info(&data))
}

fn parse_info(data: &Value) -> Info {
    fn count(v: &Value) -> usize {
        v["entries"].as_array().map_or(1, |e| e.iter().map(count).sum())
    }
    fn thumbnail(v: &Value) -> Option<&str> {
        v["thumbnail"]
            .as_str()
            .or_else(|| v["thumbnails"].as_array()?.last()?["url"].as_str())
            .or_else(|| thumbnail(v["entries"].get(0)?))
    }
    let length = match data["entries"].is_array() {
        true => format!("{} items", count(data)),
        false => duration(data["duration"].as_f64().unwrap_or(0.0)),
    };
    let by = data["uploader"].as_str().or(data["channel"].as_str()).unwrap_or("");
    Info {
        title: data["title"].as_str().unwrap_or("Untitled").to_string(),
        detail: [by, &length].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  •  "),
        thumbnail: thumbnail(data).map(str::to_string),
    }
}

fn duration(seconds: f64) -> String {
    let s = seconds as u64;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, 0) => String::new(),
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    }
}

struct Spotify {
    info: Info,
    /// Album or playlist name; None for a single track.
    collection: Option<String>,
    /// (artists, title)
    tracks: Vec<(String, String)>,
}

fn fetch_spotify(url: &str) -> Result<Spotify, String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let parts: Vec<&str> = path.split('/').collect();
    let (kind, id) = parts
        .windows(2)
        .find(|w| matches!(w[0], "track" | "album" | "playlist") && !w[1].is_empty())
        .map(|w| (w[0], w[1]))
        .ok_or("Only Spotify track, album and playlist links work")?;
    let html = crate::online::agent()
        .get(format!("https://open.spotify.com/embed/{kind}/{id}"))
        .header("User-Agent", "Mozilla/5.0")
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| format!("Could not read from Spotify: {e}"))?;
    parse_spotify(&html).ok_or_else(|| "Spotify returned no track list. Is the link public?".into())
}

/// Read the track list out of a Spotify embed page.
fn parse_spotify(html: &str) -> Option<Spotify> {
    let json = html.split_once("id=\"__NEXT_DATA__\"")?.1.split_once('>')?.1.split_once("</script>")?.0;
    let data: Value = serde_json::from_str(json).ok()?;
    let entity = &data["props"]["pageProps"]["state"]["data"]["entity"];
    let name = entity["name"].as_str()?.to_string();
    let thumbnail = entity["visualIdentity"]["image"]
        .as_array()
        .and_then(|images| images.iter().max_by_key(|i| i["maxWidth"].as_u64()))
        .and_then(|i| i["url"].as_str())
        .map(str::to_string);
    if entity["type"] == "track" {
        let names: Vec<&str> = entity["artists"].as_array()?.iter().filter_map(|a| a["name"].as_str()).collect();
        let artists = names.join(", ");
        let length = duration(entity["duration"].as_f64().unwrap_or(0.0) / 1000.0);
        return Some(Spotify {
            info: Info { title: name.clone(), detail: format!("{artists}  •  {length}"), thumbnail },
            collection: None,
            tracks: vec![(artists, name)],
        });
    }
    let tracks: Vec<_> = entity["trackList"]
        .as_array()?
        .iter()
        .filter_map(|t| Some((t["subtitle"].as_str()?.replace('\u{a0}', " "), t["title"].as_str()?.to_string())))
        .collect();
    // shortcut: the embed page lists at most 100 songs, use the Spotify API for longer playlists
    let limit = if tracks.len() >= 100 { " (Spotify only shows the first 100)" } else { "" };
    let by = entity["subtitle"].as_str().unwrap_or("Spotify");
    let detail = format!("{by}  •  {} songs{limit}", tracks.len());
    Some(Spotify { info: Info { title: name.clone(), detail, thumbnail }, collection: Some(name), tracks })
}

/// Make text one safe Windows file name.
fn safe_name(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .take(150)
        .collect();
    match clean.trim_matches([' ', '.']) {
        "" => "_".into(),
        name => name.into(),
    }
}

fn encode_query(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[derive(Debug)]
pub enum Event {
    Log(String),
    /// Fraction of the whole card, and a line of text for its progress bar.
    Progress(f32, String),
    Saved(PathBuf),
}

/// Lets the window stop a running download.
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    pid: Mutex<Option<u32>>,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // The lock is held so the pid cannot be reused while we kill it.
        if let Some(pid) = *self.pid.lock().unwrap() {
            // /T also ends the ffmpeg that yt-dlp may have started
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Download one card. Returns the number of files saved; Err describes what failed.
pub fn download(job: &Job, control: &Control, emit: &dyn Fn(Event)) -> Result<usize, String> {
    let root = job.folder.join(job.site.name());
    if job.site != Site::Spotify {
        return match run(build_args(job, &root, &job.url, None), control, emit, (0, 1))? {
            (0, true) => Err("Nothing was downloaded".into()),
            (saved, true) => Ok(saved),
            (saved, false) => Err(format!("{saved} saved, some items failed. See the log.")),
        };
    }
    let list = fetch_spotify(&job.url)?;
    let folder = list.collection.map_or(root.clone(), |name| root.join(safe_name(&name)));
    let (total, mut saved, mut failed) = (list.tracks.len(), 0, 0);
    for (n, (artists, title)) in list.tracks.iter().enumerate() {
        if control.is_cancelled() {
            break;
        }
        let song = format!("{artists} - {title}");
        emit(Event::Log(format!("[{}/{total}] {song}", n + 1)));
        let search = format!("https://music.youtube.com/search?q={}#songs", encode_query(&format!("{artists} {title}")));
        if let Some(file) = already_saved(&folder, &safe_name(&song), job.format) {
            saved += 1;
            emit(Event::Log("Already saved".into()));
            emit(Event::Saved(file));
            continue;
        }
        let name = safe_name(&song).replace('%', "%%") + ".%(ext)s";
        let (count, ok) = run(build_args(job, &folder, &search, Some(&name)), control, emit, (n, total))?;
        saved += count;
        if count == 0 || !ok {
            failed += 1;
            emit(Event::Log(format!("FAILED: {song}")));
        }
    }
    if control.is_cancelled() && saved < total {
        return Err("Cancelled".into());
    }
    match failed {
        0 if saved > 0 => Ok(saved),
        0 => Err("Nothing was downloaded".into()),
        _ => Err(format!("{saved} of {total} songs saved. See the log.")),
    }
}

/// The finished file of an earlier run, if there is one.
fn already_saved(folder: &Path, name: &str, format: &str) -> Option<PathBuf> {
    if format == "Original audio" {
        return None; // its extension is not known in advance
    }
    let file = folder.join(format!("{name}.{}", format.to_lowercase()));
    // The .webm source is deleted after converting, so finding it means the conversion was cut short.
    if folder.join(format!("{name}.webm")).exists() {
        let _ = std::fs::remove_file(&file);
    }
    file.exists().then_some(file)
}

/// Run yt-dlp once. `part` is (this run, total runs) for a card made of several runs.
fn run(args: Vec<String>, control: &Control, emit: &dyn Fn(Event), part: (usize, usize)) -> Result<(usize, bool), String> {
    let fail = |e: std::io::Error| format!("Could not run yt-dlp: {e}");
    let _in_use = tools::IN_USE.read().unwrap();
    let (reader, writer) = std::io::pipe().map_err(fail)?;
    let mut cmd = yt_dlp();
    cmd.args(args).stdout(writer.try_clone().map_err(fail)?).stderr(writer);
    let mut child = cmd.spawn().map_err(fail)?;
    drop(cmd); // closes our copy of the pipe, so reading ends when yt-dlp does
    *control.pid.lock().unwrap() = Some(child.id());
    if control.is_cancelled() {
        control.cancel(); // Cancel was pressed while the process was starting
    }
    let mut saved = 0;
    for line in BufReader::new(reader).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if let Some(progress) = line.strip_prefix(PROGRESS) {
            let (fraction, text) = parse_progress(progress, part);
            emit(Event::Progress(fraction, text));
        } else if let Some(path) = line.strip_prefix(SAVED) {
            saved += 1;
            emit(Event::Log(format!("Saved {path}")));
            emit(Event::Saved(path.into()));
        } else if !line.is_empty() {
            emit(Event::Log(line.to_string()));
        }
    }
    let status = child.wait();
    *control.pid.lock().unwrap() = None;
    Ok((saved, status.map_err(fail)?.success()))
}

fn parse_progress(line: &str, part: (usize, usize)) -> (f32, String) {
    let mut fields = line.split('|').map(str::trim);
    let mut next = || fields.next().unwrap_or("");
    let (percent, speed, eta, index, count) = (next(), next(), next(), next(), next());
    let (done, total) = match (index.parse::<usize>(), count.parse::<usize>()) {
        _ if part.1 > 1 => part,
        (Ok(index), Ok(count)) if count > 0 => (index.saturating_sub(1), count),
        _ => part,
    };
    // The percentage is missing when the size is unknown, e.g. a live stream.
    let fraction = percent.trim_end_matches('%').parse::<f32>().unwrap_or(0.0) / 100.0;
    let prefix = if total > 1 { format!("{} of {total}  •  ", done + 1) } else { String::new() };
    (((done as f32 + fraction) / total as f32).clamp(0.0, 1.0), format!("{prefix}{percent}  •  {speed}  •  ETA {eta}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(site: Site, url: &str, format: &'static str, folder: &Path) -> Job {
        Job { site, url: url.into(), format, folder: folder.into(), playlist: false, subs: true, tags: true, cover: true }
    }

    #[test]
    fn links_are_checked_against_the_selected_site() {
        assert!(check_url(Site::YouTube, "https://youtu.be/abc").is_ok());
        assert!(check_url(Site::YouTube, "https://music.youtube.com/watch?v=abc").is_ok());
        assert!(check_url(Site::YouTube, "https://open.spotify.com/track/abc").unwrap_err().contains("Spotify"));
        assert!(check_url(Site::YouTube, "https://notyoutube.com/x").is_err());
        assert!(check_url(Site::YouTube, "--exec=calc").is_err());
        assert!(check_url(Site::YouTube, "file://youtube.com/x").is_err());
        assert!(check_url(Site::Bandcamp, "https://music.example.com/album/x").is_ok());
        assert!(check_url(Site::Bandcamp, "https://youtu.be/abc").is_err());
    }

    #[test]
    fn arguments_match_the_format() {
        let has = |args: &[String], want: &str| args.iter().any(|a| a == want);
        let url = "https://youtu.be/abc";
        let video = build_args(&job(Site::YouTube, url, "1080p", Path::new("out")), Path::new("out"), url, None);
        assert!(has(&video, "res:1080,fps,ext:mp4:m4a") && has(&video, "--no-playlist") && has(&video, "--embed-subs"));
        let audio = build_args(&job(Site::YouTube, url, "Opus", Path::new("out")), Path::new("out"), url, None);
        assert!(has(&audio, "opus") && !has(&audio, "--embed-subs") && !has(&audio, "--write-thumbnail"));
        assert_eq!(audio[audio.len() - 2..], ["--", url]);
        assert!(Site::ALL.iter().all(|s| s.formats().iter().find(|f| AUDIO.contains(f)) == Some(&"Opus")));
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("AC/DC: 100%?"), "AC_DC_ 100%_");
        assert_eq!(safe_name("..."), "_");
        assert_eq!(encode_query("a é&"), "a%20%C3%A9%26");
        assert_eq!(duration(3725.0), "1:02:05");
    }

    #[test]
    fn spotify_pages_are_parsed() {
        let page = |entity: &str| {
            format!(r#"<script id="__NEXT_DATA__" type="x">{{"props":{{"pageProps":{{"state":{{"data":{{"entity":{entity}}}}}}}}}}}</script>"#)
        };
        let one = parse_spotify(&page(r#"{"type":"track","name":"T","artists":[{"name":"A"},{"name":"B"}]}"#)).unwrap();
        assert_eq!((one.collection, one.tracks), (None, vec![("A, B".into(), "T".into())]));
        let many = parse_spotify(&page(r#"{"type":"album","name":"X","trackList":[{"title":"T","subtitle":"A,\u00a0B"}]}"#)).unwrap();
        assert_eq!((many.collection, many.tracks), (Some("X".into()), vec![("A, B".into(), "T".into())]));
        assert!(parse_spotify("<html></html>").is_none());
    }

    #[test]
    fn progress_covers_the_whole_card() {
        assert_eq!(parse_progress(" 50.0%| 1MiB/s|00:01|NA|NA", (0, 1)).0, 0.5);
        assert_eq!(parse_progress("50.0%|x|x|2|4", (0, 1)).0, 0.375);
        // A Spotify song is a one-item search, so the song number wins.
        assert_eq!(parse_progress("50.0%|x|x|1|1", (1, 2)).0, 0.75);
        assert_eq!(parse_progress("NA|x|x|NA|NA", (0, 1)).0, 0.0);
    }

    #[test]
    fn finished_songs_are_not_downloaded_again() {
        let dir = std::env::temp_dir().join(format!("omega-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(already_saved(&dir, "A - B", "Opus"), None);
        std::fs::write(dir.join("A - B.opus"), "x").unwrap();
        assert_eq!(already_saved(&dir, "A - B", "Opus"), Some(dir.join("A - B.opus")));
        assert_eq!(already_saved(&dir, "A - B", "MP3"), None);
        std::fs::write(dir.join("A - B.webm"), "x").unwrap();
        assert_eq!(already_saved(&dir, "A - B", "Opus"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Real downloads: cargo test --release -- --ignored
    fn live(site: Site, url: &str, format: &'static str, ext: &str) {
        tools::for_tests();
        let dir = std::env::temp_dir().join(format!("omega-live-{}-{site:?}-{ext}", std::process::id()));
        let info = fetch_info(site, url, false).unwrap();
        println!("{info:?}");
        let saved = Mutex::new(vec![]);
        let result = download(&job(site, url, format, &dir), &Control::default(), &|e| match e {
            Event::Saved(path) => saved.lock().unwrap().push(path),
            Event::Log(line) => println!("{line}"),
            _ => {}
        });
        let saved = saved.into_inner().unwrap();
        assert_eq!(result, Ok(1));
        assert!(saved[0].exists() && saved[0].extension().unwrap() == ext, "{saved:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "network"]
    fn live_cancel() {
        tools::for_tests();
        let dir = std::env::temp_dir().join(format!("omega-live-cancel-{}", std::process::id()));
        let control = Control::default();
        let job = job(Site::YouTube, "https://www.youtube.com/watch?v=aqz-KE-bpKQ", "Best video", &dir);
        // download() only returns once every process holding the output pipe has ended.
        let result = download(&job, &control, &|e| {
            if matches!(e, Event::Progress(..)) && !control.is_cancelled() {
                control.cancel();
            }
        });
        assert!(control.is_cancelled() && result.is_err(), "{result:?}");
        assert_eq!(*control.pid.lock().unwrap(), None);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    #[ignore = "network"]
    fn live_youtube_video() {
        live(Site::YouTube, "https://www.youtube.com/watch?v=jNQXAC9IVRw", "480p", "mp4");
    }
    #[test]
    #[ignore = "network"]
    fn live_youtube_opus() {
        live(Site::YouTube, "https://www.youtube.com/watch?v=jNQXAC9IVRw", "Opus", "opus");
    }
    #[test]
    #[ignore = "network"]
    fn live_soundcloud() {
        live(Site::SoundCloud, "https://soundcloud.com/forss/flickermood", "Opus", "opus");
    }
    #[test]
    #[ignore = "network"]
    fn live_bandcamp() {
        live(Site::Bandcamp, "https://c418.bandcamp.com/track/key", "Opus", "opus");
    }
    #[test]
    #[ignore = "network"]
    fn live_spotify() {
        live(Site::Spotify, "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC", "Opus", "opus");
    }
}
