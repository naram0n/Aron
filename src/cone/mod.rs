//! Cone, the video player: what it is doing right now, and everything a click or key can make it do.
//! From https://github.com/naram0n/Cone, without the window of its own.
mod audio;
mod dialogs;
mod gfx;
mod library;
mod library_ui;
mod player;
mod player_ui;
mod preview;
mod queue;
mod store;
mod subs;
mod theme;

use crate::app::Mode;
use eframe::egui::{self, Key, Modifiers, Rect, Ui};
use library::{Item, Thumbs};
use player::{Event, Player, Source};
use preview::Preview;
use queue::Queue;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use store::{Playlist, Progress, Settings, Store};
use subs::Cue;
use theme::Colors;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

pub fn is_media(path: &Path) -> bool {
    library::is_kind(path, &library::VIDEO)
}

/// What Bassed has to do for Cone.
pub enum Ask {
    Mode(Mode),
    Go(Page),
    /// One was deleted: the numbers in the history no longer fit.
    ForgetPlaylists,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    Open,
    OpenFolder,
    AddFolder,
    Subtitles,
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let name = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Home,
    Videos,
    Folder(PathBuf),
    Network,
    Playlists,
    Playlist(usize),
    Recent,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Panel {
    Playback,
    Video,
    Audio,
    Subtitles,
    Queue,
    Bookmarks,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Dialog {
    Settings(usize),
    Shortcuts,
    NewPlaylist(String, Vec<PathBuf>),
    GoTo(String),
    About,
}

pub enum Message {
    /// The folders that were searched, and what is in them.
    Scanned(Vec<PathBuf>, Vec<Item>),
    /// Files found in an opened folder.
    Found(Vec<PathBuf>),
    /// Started videos that are still there, for the version of `Home`.
    Going((u64, u64), Vec<PathBuf>),
    Picked(Pick, Vec<PathBuf>),
}

/// The rows of the first page. Made anew only when the library or the progress changes.
#[derive(Default)]
pub struct Home {
    version: Option<(u64, u64)>,
    pub going: Vec<PathBuf>,
    pub next: Vec<PathBuf>,
    pub favorites: Vec<PathBuf>,
    pub newest: Vec<PathBuf>,
}

/// How the picture sits in the window. Goes back to normal with every new file.
#[derive(Clone, Copy, PartialEq)]
pub struct Shape {
    pub aspect: Option<f32>,
    pub fill: bool,
    pub zoom: f32,
    pub turns: usize,
    pub mirror: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Self { aspect: None, fill: false, zoom: 1.0, turns: 0, mirror: false }
    }
}

pub const ASPECTS: [(&str, Option<f32>); 5] = [("Auto", None), ("16:9", Some(16.0 / 9.0)), ("4:3", Some(4.0 / 3.0)), ("21:9", Some(2.35)), ("1:1", Some(1.0))];

pub const SHORTCUTS: [(&str, &str); 32] = [
    ("Space", "Play or pause"),
    ("F, F11, double click", "Fullscreen"),
    ("Esc", "Close, or leave fullscreen"),
    ("Left / Right", "Jump back or forward"),
    ("Shift + Left / Right", "Jump 3 seconds"),
    ("Ctrl + Left / Right", "Long jump"),
    ("Up / Down, mouse wheel", "Volume"),
    ("M", "Mute"),
    ("N", "Next"),
    ("P", "Previous"),
    ("S", "Stop"),
    ("E", "Next frame"),
    ("[ and ]", "Slower and faster"),
    ("=", "Normal speed"),
    ("L", "Repeat this file"),
    ("R", "Repeat from A to B"),
    ("T", "Show the time"),
    ("Ctrl + T", "Go to a time"),
    ("A", "Change the aspect ratio"),
    ("C", "Fill the window"),
    ("Z", "Zoom"),
    ("V", "Next subtitles"),
    ("Shift + V", "Subtitles on or off"),
    ("G / H", "Subtitles earlier or later"),
    ("J / K", "Sound earlier or later"),
    ("B", "Next audio track"),
    ("Shift + S", "Save a picture"),
    ("Ctrl + B", "Add a bookmark"),
    ("Ctrl + \\", "Hide the controls"),
    ("I", "Small window on top"),
    ("Ctrl + O", "Open files"),
    ("Ctrl + P", "Cone's settings"),
];

pub struct Cone {
    pub store: Store,
    pub c: Colors,
    gfx: Option<gfx::Gfx>,
    screen: gfx::Screen,
    /// There is a picture the window doesn't show yet.
    fresh: bool,
    pub player: Option<Player>,
    pub video: Option<egui::TextureId>,
    /// Bassed's; changed with `set_mode`.
    pub mode: Mode,
    pub asks: Vec<Ask>,
    pub library: Vec<Item>,
    library_version: u64,
    pub home: Home,
    pub scanning: bool,
    pub thumbs: Thumbs,
    pub preview: Option<Preview>,
    pub messages: Receiver<Message>,
    send: Sender<Message>,
    pub wake: Arc<dyn Fn() + Send + Sync>,

    pub page: Page,
    pub search: String,
    /// What is typed on the network page, and whether its field takes the keyboard next.
    pub address: String,
    pub focus_address: bool,
    pub in_player: bool,
    pub panel: Option<Panel>,
    pub dialog: Option<Dialog>,
    pub controls_hidden: bool,
    pub last_move: Instant,

    pub queue: Queue,
    pub failed: Option<String>,
    pub shape: Shape,
    pub cues: Vec<Cue>,
    pub sub_files: Vec<PathBuf>,
    pub sub_file: Option<PathBuf>,
    pub sub_delay: f64,
    pub audio_delay: f32,
    pub loop_from: Option<f64>,
    pub loop_to: Option<f64>,
    pub sleep_at: Option<Instant>,
    pub sleep_after_file: bool,
    pub up_next_dismissed: bool,
    pub osd: Option<(String, Instant)>,
    pub seeking: Option<f64>,
    saved_at: Instant,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// `90`, `1:30`, `1:02:03`
pub fn parse_clock(text: &str) -> Option<f64> {
    let parts: Option<Vec<f64>> = text.trim().split(':').map(|p| p.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)).collect();
    parts.filter(|p| p.len() <= 3).map(|p| p.iter().fold(0.0, |sum, v| sum * 60.0 + v))
}

/// A web address Cone can play, or none.
pub fn stream_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.contains(|c: char| c.is_whitespace() || c == '\\') {
        return None;
    }
    let Some((kind, rest)) = text.split_once("://") else {
        let host = text.split('/').next()?;
        // servers with a port of their own are mostly radio stations without https
        let kind = if host.contains(':') { "http" } else { "https" };
        return (host.contains('.') && !host.starts_with('.')).then(|| format!("{kind}://{text}"));
    };
    let known = ["http", "https", "rtsp", "rtsps", "mms"].contains(&kind.to_lowercase().as_str());
    (known && !rest.is_empty()).then(|| text.to_owned())
}

impl Cone {
    /// `window` is false in tests, which should not look at real videos.
    pub fn new(ctx: egui::Context, dir: &Path, window: bool) -> Self {
        let mut store = Store::open(dir.join("cone.json"));
        if window && store.data == store::Data::default() {
            store.data.folders.extend(known_folder(&FOLDERID_Videos));
        }
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        });
        let (send, messages) = channel();
        let mut app = Self {
            c: Colors::new(&ctx),
            store,
            gfx: None,
            screen: Default::default(),
            fresh: false,
            player: None,
            video: None,
            mode: Mode::Normal,
            asks: Vec::new(),
            library: Vec::new(),
            library_version: 0,
            home: Home::default(),
            scanning: false,
            thumbs: Thumbs::new(wake.clone()),
            preview: None,
            messages,
            send,
            wake,
            page: Page::Home,
            search: String::new(),
            address: String::new(),
            focus_address: false,
            in_player: false,
            panel: None,
            dialog: None,
            controls_hidden: false,
            last_move: Instant::now(),
            queue: Queue::default(),
            failed: None,
            shape: Shape::default(),
            cues: Vec::new(),
            sub_files: Vec::new(),
            sub_file: None,
            sub_delay: 0.0,
            audio_delay: 0.0,
            loop_from: None,
            loop_to: None,
            sleep_at: None,
            sleep_after_file: false,
            up_next_dismissed: false,
            osd: None,
            seeking: None,
            saved_at: Instant::now(),
        };
        app.rescan();
        if app.store.locked {
            app.say("Another program blocks Cone's settings. Changes are not saved this time.");
        }
        app
    }

    pub fn set(&mut self) -> &mut Settings {
        &mut self.store.data.settings
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.osd = Some((text.into(), Instant::now()));
    }

    pub fn rescan(&mut self) {
        let (folders, send, wake) = (self.store.data.folders.clone(), self.send.clone(), self.wake.clone());
        self.scanning = true;
        std::thread::spawn(move || {
            let items = library::scan(&folders);
            let _ = send.send(Message::Scanned(folders, items));
            wake();
        });
    }

    pub fn sort_library(&mut self) {
        library::sort(&mut self.library, self.store.data.settings.sort);
        self.library_version += 1;
    }

    pub fn refresh_home(&mut self) {
        let version = (self.library_version, self.store.version);
        if self.home.version == Some(version) {
            return;
        }
        self.home.version = Some(version);
        let recent = self.recent();
        let is = |path: &Path, test: fn(&Progress) -> bool| self.store.progress(path).is_some_and(test);
        let finished: Vec<PathBuf> = recent.iter().take(20).filter(|p| is(p, |p| p.fraction() > 0.9)).cloned().collect();
        let next = queue::watch_next(&self.library, &finished, |p| is(p, |p| p.last_played > 0));
        let favorites = self.library.iter().filter(|i| is(&i.path, |p| p.favorite)).map(|i| i.path.clone()).collect();
        let mut newest: Vec<&Item> = self.library.iter().collect();
        newest.sort_by_key(|i| std::cmp::Reverse(i.modified));
        let newest = newest.into_iter().take(12).map(|i| i.path.clone()).collect();
        let started: Vec<PathBuf> = recent.into_iter().filter(|p| is(p, Progress::resumable)).collect();
        (self.home.next, self.home.favorites, self.home.newest) = (next, favorites, newest);
        // a sleeping network drive takes seconds to answer
        let (send, wake) = (self.send.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let there = started.into_iter().filter(|p| p.exists()).take(12).collect();
            let _ = send.send(Message::Going(version, there));
            wake();
        });
    }

    /// Asks for files on a thread of its own, so the video keeps playing.
    pub fn pick(&self, what: Pick) {
        let (send, wake) = (self.send.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let files = match what {
                Pick::Open => dialog.add_filter("Videos and sound", &[&library::VIDEO[..], &library::AUDIO[..]].concat()).add_filter("All files", &["*"]).pick_files(),
                Pick::Subtitles => dialog.add_filter("Subtitles", &subs::EXTENSIONS).add_filter("All files", &["*"]).pick_file().map(|f| vec![f]),
                Pick::OpenFolder | Pick::AddFolder => dialog.pick_folder().map(|f| vec![f]),
            };
            let _ = send.send(Message::Picked(what, files.unwrap_or_default()));
            wake();
        });
    }

    /// Before each picture: what came in from other threads and from the player.
    pub fn tick(&mut self) {
        while let Ok(message) = self.messages.try_recv() {
            match message {
                // the folders changed meanwhile: a newer search is on its way
                Message::Scanned(folders, _) if folders != self.store.data.folders => {}
                Message::Scanned(_, items) => {
                    self.scanning = false;
                    self.library = items;
                    self.sort_library();
                }
                Message::Found(files) => self.play_found(&files),
                Message::Going(version, files) => {
                    if self.home.version == Some(version) {
                        self.home.going = files;
                    }
                }
                Message::Picked(Pick::Subtitles, files) => files.iter().take(1).for_each(|f| self.choose_subtitles(f)),
                Message::Picked(Pick::AddFolder, files) => files.into_iter().for_each(|f| self.add_folder(f)),
                Message::Picked(_, files) => self.open_paths(files),
            }
        }
        let events = self.player.as_mut().map(|p| p.poll()).unwrap_or_default();
        for event in events {
            match event {
                Event::Loaded => {
                    self.apply_sound();
                    if let Some(Source::File(path)) = self.source().cloned() {
                        let length = self.duration();
                        if self.store.data.settings.keep_history {
                            let p = self.store.change_progress(&path);
                            (p.duration, p.last_played) = (length, now());
                        }
                    }
                }
                Event::Ended => self.ended(),
                Event::Failed(why) => {
                    if !self.in_player {
                        self.say(format!("Can't play {}", self.title()));
                    }
                    self.failed = Some(why);
                }
            }
        }
        if let (Some(from), Some(to), Some(p)) = (self.loop_from, self.loop_to, &self.player) && p.position() >= to {
            p.seek(from);
        }
        if self.sleep_at.is_some_and(|at| Instant::now() >= at) {
            self.sleep_at = None;
            self.stop();
        }
        if let (Some(player), Some(gfx)) = (&mut self.player, &mut self.gfx) {
            // also without a window to draw: Windows reports the end only when the last pictures were taken
            self.fresh |= player.update(gfx).unwrap_or(false);
            if gfx.lost() {
                self.remember();
                self.player = None;
                self.in_player = false;
                self.say("The graphics card was reset. Open the video again to go on.");
            }
        }
        if self.saved_at.elapsed() > Duration::from_secs(20) {
            self.save();
        }
    }

    /// Brings the newest picture into Bassed's window. Before drawing, while its OpenGL context is current.
    pub fn show_picture(&mut self, frame: &mut eframe::Frame) {
        let changed = self.player.as_mut().is_some_and(|p| std::mem::take(&mut p.picture_changed));
        if self.player.is_some() && !changed && !std::mem::take(&mut self.fresh) {
            return;
        }
        let picture = self.player.as_ref().and_then(|p| p.picture());
        self.video = match (picture, &self.gfx, frame.gl().cloned()) {
            (Some(picture), Some(gfx), _) => self.screen.show(gfx, frame, picture).inspect_err(|e| log::warn!("Cone: {e}")).ok(),
            (_, _, Some(gl)) if self.gfx.is_some() && self.player.is_none() => {
                self.screen.close(&gl);
                self.gfx = None;
                None
            }
            (_, _, Some(gl)) => {
                self.screen.clear(&gl);
                None
            }
            _ => None,
        };
    }

    pub fn save(&mut self) {
        self.saved_at = Instant::now();
        self.remember();
        if let Err(error) = self.store.save() {
            self.say(format!("Settings can't be saved: {error}"));
        }
    }

    // ---- what is playing

    pub fn source(&self) -> Option<&Source> {
        self.player.as_ref().and_then(|p| p.source.as_ref())
    }
    pub fn position(&self) -> f64 {
        self.player.as_ref().map_or(0.0, |p| p.position())
    }
    pub fn duration(&self) -> f64 {
        self.player.as_ref().map_or(0.0, |p| p.duration())
    }
    pub fn playing(&self) -> bool {
        self.source().is_some() && self.failed.is_none() && self.player.as_ref().is_some_and(|p| !p.paused() && !p.ended())
    }
    pub fn title(&self) -> String {
        self.source().map_or("Cone".into(), |s| s.title())
    }

    pub fn has_video(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.has_video())
    }
    /// The player is open, not the library.
    pub fn shows_player(&self) -> bool {
        self.in_player && self.source().is_some()
    }
    pub fn pause(&mut self) {
        if let Some(player) = self.player.as_ref().filter(|p| p.source.is_some()) {
            player.pause();
        }
    }

    /// Keeps the place in the current file.
    fn remember(&mut self) {
        let Some(player) = self.player.as_ref().filter(|p| p.loaded) else { return };
        let Some(Source::File(path)) = &player.source else { return };
        if !self.store.data.settings.keep_history || self.failed.is_some() {
            return;
        }
        let (position, duration, ended) = (player.position(), player.duration(), player.ended());
        let path = path.clone();
        let entry = self.store.change_progress(&path);
        entry.position = if ended { duration } else { position };
        entry.duration = duration;
    }

    pub fn play(&mut self, queue: Queue) {
        self.queue = queue;
        self.in_player = true;
        self.start();
    }

    /// One file: its folder comes after it.
    pub fn play_file(&mut self, path: &Path) {
        self.play(Queue::around(path, library::neighbors(path)));
    }

    pub fn play_files(&mut self, files: &[PathBuf], at: usize) {
        self.play(Queue::new(files.iter().cloned().map(Source::File).collect(), at));
    }

    fn start(&mut self) {
        self.remember();
        let Some(source) = self.queue.current().cloned() else { return };
        (self.failed, self.shape, self.up_next_dismissed, self.seeking) = (None, Shape::default(), false, None);
        (self.loop_from, self.loop_to, self.sub_delay, self.audio_delay) = (None, None, 0.0, 0.0);
        (self.cues, self.sub_file, self.sub_files) = (Vec::new(), None, Vec::new());
        self.last_move = Instant::now();
        let mut start_at = 0.0;
        if let Some(path) = source.path() {
            if let Some(p) = self.store.progress(path).filter(|p| p.resumable() && self.store.data.settings.resume) {
                start_at = p.position;
                self.say(format!("Resumed at {}", clock(start_at)));
            }
            self.sub_files = subs::beside(path);
            if let Some(first) = self.sub_files.first().cloned() {
                self.load_subtitles(&first);
            }
        }
        if self.player.is_none() {
            // a lost graphics device is still there until the window let go of it
            let made = gfx::Gfx::new().and_then(|gfx| Ok((Player::new(&gfx.device, self.wake.clone())?, gfx)));
            match made {
                Ok((player, gfx)) => (self.player, self.gfx) = (Some(player), Some(gfx)),
                Err(e) => log::error!("Cone: {e}"),
            }
        }
        let Some(player) = &mut self.player else {
            self.failed = Some("Windows' media player parts are missing. On Windows N, install the Media Feature Pack.".into());
            return;
        };
        if let Err(error) = player.open(source.clone(), start_at) {
            let missing = source.path().is_some_and(|p| !p.exists());
            self.failed = Some(if missing { "The file is gone.".into() } else { format!("The file can't be opened: {}", error.message()) });
        }
        self.apply_sound();
    }

    fn ended(&mut self) {
        self.remember();
        if self.sleep_after_file {
            self.sleep_after_file = false;
            self.stop();
        } else if self.store.data.settings.loop_file {
            self.seek_to(0.0);
            self.player.as_ref().unwrap().play();
        } else if self.store.data.settings.autoplay_next && !self.up_next_dismissed && self.queue.next().is_some() {
            self.skip(1);
        } else {
            self.last_move = Instant::now();
        }
    }

    pub fn skip(&mut self, by: isize) {
        let to = self.queue.at() as isize + by;
        // like everyone does it: "previous" first goes back to the start
        if by < 0 && (self.position() > 5.0 || to < 0) {
            self.seek_to(0.0);
        } else {
            self.skip_to(to.max(0) as usize);
        }
    }

    pub fn skip_to(&mut self, row: usize) {
        if self.queue.go(row) {
            self.start();
        }
    }

    pub fn toggle_play(&mut self) {
        let Some(player) = self.player.as_ref().filter(|p| p.source.is_some()) else { return };
        if self.failed.is_some() {
            self.start();
        } else if player.ended() {
            player.seek(0.0);
            player.play();
        } else if player.paused() {
            player.play();
        } else {
            player.pause();
        }
    }

    pub fn stop(&mut self) {
        self.remember();
        if let Some(player) = &mut self.player {
            player.close();
        }
        self.failed = None;
        self.set_mode(Mode::Normal);
        self.in_player = false;
        self.panel = None;
    }

    pub fn seek_to(&mut self, to: f64) {
        if let Some(player) = &self.player {
            player.seek(to);
        }
    }

    pub fn seek_by(&mut self, by: f64) {
        let to = (self.position() + by).max(0.0);
        self.seek_to(to);
        let end = self.duration();
        self.say(if end > 0.0 { format!("{} / {}", clock(to.min(end)), clock(end)) } else { clock(to) });
    }

    pub fn apply_sound(&mut self) {
        let s = &self.store.data.settings;
        if let Some(player) = &self.player {
            player.set_sound(s.volume, s.muted, s.eq_on.then_some(s.eq), self.audio_delay);
        }
    }

    pub fn change_volume(&mut self, by: f32) {
        let s = self.set();
        s.volume = (((s.volume + by) * 100.0).round() / 100.0).clamp(0.0, 2.0);
        s.muted = false;
        let text = format!("Volume {:.0} %", s.volume * 100.0);
        self.apply_sound();
        self.say(text);
    }

    pub fn toggle_mute(&mut self) {
        let s = self.set();
        s.muted = !s.muted;
        let text = if s.muted { "Muted" } else { "Sound on" };
        self.apply_sound();
        self.say(text);
    }

    pub fn set_rate(&mut self, rate: f64) {
        let rate = (rate * 100.0).round().clamp(25.0, 400.0) / 100.0;
        if let Some(player) = &mut self.player {
            player.set_rate(rate);
        }
        self.say(format!("Speed {rate}x"));
    }

    /// The user wants these, so subtitles go on.
    pub fn choose_subtitles(&mut self, file: &Path) {
        if self.load_subtitles(file) {
            self.set().sub_on = true;
        }
    }

    fn load_subtitles(&mut self, file: &Path) -> bool {
        match subs::load(file) {
            Ok(cues) if !cues.is_empty() => {
                if !self.sub_files.iter().any(|f| f == file) {
                    self.sub_files.push(file.to_path_buf());
                }
                (self.cues, self.sub_file) = (cues, Some(file.to_path_buf()));
                true
            }
            _ => {
                self.say("No subtitles found in this file");
                false
            }
        }
    }

    fn next_subtitles(&mut self) {
        if self.sub_files.is_empty() {
            return self.say("No subtitles");
        }
        let at = self.sub_files.iter().position(|f| Some(f) == self.sub_file.as_ref());
        let next = if self.store.data.settings.sub_on { at.map_or(0, |i| i + 1) } else { 0 };
        if let Some(file) = self.sub_files.get(next).cloned() {
            self.choose_subtitles(&file);
            self.say(format!("Subtitles: {}", file.file_name().unwrap_or_default().to_string_lossy()));
        } else {
            self.set().sub_on = false;
            self.say("Subtitles off");
        }
    }

    pub fn add_bookmark(&mut self) {
        let at = self.position();
        if let Some(path) = self.source().and_then(|s| s.path()).map(Path::to_path_buf) {
            let marks = &mut self.store.change_progress(&path).bookmarks;
            if !marks.iter().any(|m| (m - at).abs() < 0.5) {
                marks.push(at);
                marks.sort_by(f64::total_cmp);
            }
            self.say(format!("Bookmark added at {}", clock(at)));
        }
    }

    pub fn step_loop(&mut self) {
        let at = self.position();
        match (self.loop_from, self.loop_to) {
            (None, _) => {
                self.loop_from = Some(at);
                self.say(format!("Repeat from {}", clock(at)));
            }
            (Some(from), None) if at > from + 0.2 => {
                self.loop_to = Some(at);
                self.say(format!("Repeat {} to {}", clock(from), clock(at)));
            }
            _ => {
                (self.loop_from, self.loop_to) = (None, None);
                self.say("Repeat off");
            }
        }
    }

    // ---- opening things

    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        if let [one] = &paths[..] && library::is_kind(one, &subs::EXTENSIONS) {
            return if self.source().is_some() { self.choose_subtitles(one) } else { self.say("Open a video first") };
        }
        // a second start without files only brings the window up
        if paths.is_empty() {
            return;
        }
        if !paths.iter().any(|p| p.is_dir()) {
            return self.play_found(&paths.into_iter().filter(|p| p.is_file()).collect::<Vec<_>>());
        }
        self.say("Looking for videos…");
        let (send, wake) = (self.send.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = send.send(Message::Found(Self::find(paths)));
            wake();
        });
    }

    fn find(paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for path in paths {
            if path.is_dir() {
                let mut items = library::scan(&[path]);
                items.sort_by(|a, b| library::natural(&a.path.to_string_lossy(), &b.path.to_string_lossy()));
                files.extend(items.into_iter().map(|i| i.path));
            } else if path.is_file() {
                files.push(path);
            }
        }
        files
    }

    fn play_found(&mut self, files: &[PathBuf]) {
        match files {
            [] => self.say("No videos found"),
            [one] => self.play_file(one),
            _ => self.play_files(files, 0),
        }
    }

    pub fn add_folder(&mut self, folder: PathBuf) {
        if !self.store.data.folders.contains(&folder) {
            self.store.data.folders.push(folder);
            self.rescan();
        }
    }

    pub fn open_stream(&mut self, url: String) {
        if self.store.data.settings.keep_history {
            let streams = &mut self.store.data.streams;
            streams.retain(|s| *s != url);
            streams.insert(0, url.clone());
        }
        self.play(Queue::new(vec![Source::Url(url)], 0));
    }

    pub fn new_playlist(&mut self, name: &str, items: Vec<PathBuf>) {
        let mut list = Playlist { name: name.trim().to_owned(), items: Vec::new() };
        items.into_iter().for_each(|i| list.add(i));
        self.store.data.playlists.push(list);
    }

    pub fn recent(&self) -> Vec<PathBuf> {
        let mut recent: Vec<(&PathBuf, &Progress)> = self.store.all_progress().iter().filter(|(_, p)| p.last_played > 0).collect();
        recent.sort_by_key(|(_, p)| std::cmp::Reverse(p.last_played));
        recent.into_iter().map(|(path, _)| path.clone()).collect()
    }

    pub fn go(&mut self, page: Page) {
        self.asks.push(Ask::Go(page));
    }

    /// Bassed went to another page, perhaps one of its own.
    pub fn page_changed(&mut self, page: Option<Page>) {
        self.in_player = false;
        self.panel = None;
        self.search.clear();
        self.focus_address = page == Some(Page::Network);
        self.thumbs.forget_waiting();
        match page {
            Some(page) => self.page = page,
            None => self.pause(),
        }
    }

    // ---- the window

    pub fn set_mode(&mut self, mode: Mode) {
        if mode != self.mode {
            self.asks.push(Ask::Mode(mode));
        }
    }
    pub fn fullscreen(&self) -> bool {
        self.mode == Mode::Full
    }
    pub fn set_fullscreen(&mut self, on: bool) {
        self.set_mode(if on { Mode::Full } else { Mode::Normal });
    }

    /// Bassed's mini window, with the video in it.
    pub fn toggle_small(&mut self) {
        if self.source().is_some() {
            (self.in_player, self.panel) = (true, None);
            self.set_mode(if self.mode == Mode::Mini { Mode::Normal } else { Mode::Mini });
        }
    }

    fn snapshot(&mut self) {
        let Some((picture, gfx)) = self.player.as_ref().and_then(|p| p.picture()).zip(self.gfx.as_ref()) else { return };
        let [width, height] = picture.size;
        let saved = gfx.read(picture).ok().and_then(|mut pixels| {
            for p in pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            let dir = known_folder(&FOLDERID_Pictures)?.join("Cone");
            std::fs::create_dir_all(&dir).ok()?;
            let stem = Path::new(&self.title()).file_stem()?.to_string_lossy().replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "_");
            let time = clock(self.position()).replace(':', "-");
            let free = (1..1000).map(|i| dir.join(if i == 1 { format!("{stem} {time}.png") } else { format!("{stem} {time} ({i}).png") })).find(|f| !f.exists())?;
            image::save_buffer(&free, &pixels, width, height, image::ExtendedColorType::Rgba8).ok()?;
            Some(free)
        });
        self.say(saved.map_or("The picture can't be saved".into(), |f| format!("Saved {}", f.display())));
    }

    // ---- keys

    pub fn keys(&mut self, ui: &Ui) {
        let pressed = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        const NONE: Modifiers = Modifiers::NONE;
        const CTRL: Modifiers = Modifiers::CTRL;
        const SHIFT: Modifiers = Modifiers::SHIFT;

        // an open menu closes itself first
        if !egui::Popup::is_any_open(ui.ctx()) && pressed(NONE, Key::Escape) {
            if self.dialog.is_some() {
                self.dialog = None;
            } else if ui.egui_wants_keyboard_input() {
                ui.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
            } else if self.panel.is_some() {
                self.panel = None;
            } else if self.controls_hidden {
                self.controls_hidden = false;
            } else if self.mode != Mode::Normal {
                self.set_mode(Mode::Normal);
            } else if self.in_player {
                self.in_player = false;
            }
        }
        if self.dialog.is_some() || ui.egui_wants_keyboard_input() {
            return;
        }
        // modified keys first: plain ones also match with Shift held
        if pressed(CTRL, Key::O) {
            self.pick(Pick::Open);
        }
        if pressed(CTRL, Key::P) {
            self.dialog = Some(Dialog::Settings(0));
        }
        if self.source().is_none() {
            return;
        }
        if pressed(CTRL, Key::T) {
            self.dialog = Some(Dialog::GoTo(String::new()));
        }
        if pressed(CTRL, Key::B) {
            self.add_bookmark();
        }
        if pressed(CTRL, Key::Backslash) {
            self.controls_hidden = !self.controls_hidden;
            self.panel = None;
        }
        if pressed(SHIFT, Key::S) {
            self.snapshot();
        }
        if pressed(SHIFT, Key::V) {
            let s = self.set();
            s.sub_on = !s.sub_on;
            let text = if s.sub_on { "Subtitles on" } else { "Subtitles off" };
            self.say(text);
        }
        let (short, long) = (self.set().skip_short, self.set().skip_long);
        for (m, by) in [(CTRL, long), (SHIFT, 3.0), (NONE, short)] {
            if pressed(m, Key::ArrowLeft) {
                self.seek_by(-by);
            }
            if pressed(m, Key::ArrowRight) {
                self.seek_by(by);
            }
        }
        if pressed(NONE, Key::ArrowUp) {
            self.change_volume(0.05);
        }
        if pressed(NONE, Key::ArrowDown) {
            self.change_volume(-0.05);
        }
        if ui.input(|i| i.modifiers.ctrl || i.modifiers.alt) {
            return;
        }
        // a focused button gets Space itself
        if ui.memory(|m| m.focused().is_none()) && pressed(NONE, Key::Space) {
            self.toggle_play();
        }
        if pressed(NONE, Key::F) {
            self.in_player = true;
            self.set_fullscreen(!self.fullscreen());
        }
        if pressed(NONE, Key::M) {
            self.toggle_mute();
        }
        if pressed(NONE, Key::N) {
            self.skip(1);
        }
        if pressed(NONE, Key::P) {
            self.skip(-1);
        }
        if pressed(NONE, Key::S) {
            self.stop();
            return;
        }
        if pressed(NONE, Key::E) && let Some(player) = &self.player {
            player.step(true);
        }
        let rate = self.player.as_ref().map_or(1.0, |p| p.rate);
        if pressed(NONE, Key::OpenBracket) {
            self.set_rate(rate - 0.1);
        }
        if pressed(NONE, Key::CloseBracket) {
            self.set_rate(rate + 0.1);
        }
        if pressed(NONE, Key::Equals) {
            self.set_rate(1.0);
        }
        if pressed(NONE, Key::L) {
            let s = self.set();
            s.loop_file = !s.loop_file;
            let text = if s.loop_file { "Repeat this file" } else { "Repeat off" };
            self.say(text);
        }
        if pressed(NONE, Key::R) {
            self.step_loop();
        }
        if pressed(NONE, Key::T) {
            self.seek_by_text();
        }
        if pressed(NONE, Key::A) {
            let at = ASPECTS.iter().position(|a| a.1 == self.shape.aspect).unwrap_or(0);
            let (name, aspect) = ASPECTS[(at + 1) % ASPECTS.len()];
            self.shape.aspect = aspect;
            self.say(format!("Aspect ratio: {name}"));
        }
        if pressed(NONE, Key::C) {
            self.shape.fill = !self.shape.fill;
            self.say(if self.shape.fill { "Fill the window" } else { "Whole picture" });
        }
        if pressed(NONE, Key::Z) {
            self.shape.zoom = if self.shape.zoom >= 2.0 { 1.0 } else { self.shape.zoom + 0.25 };
            self.say(format!("Zoom {:.0} %", self.shape.zoom * 100.0));
        }
        if pressed(NONE, Key::V) {
            self.next_subtitles();
        }
        for (key, by) in [(Key::G, -0.05), (Key::H, 0.05)] {
            if pressed(NONE, key) {
                self.sub_delay += by;
                self.say(format!("Subtitle delay {:.0} ms", self.sub_delay * 1000.0));
            }
        }
        for (key, by) in [(Key::J, -0.05), (Key::K, 0.05)] {
            if pressed(NONE, key) {
                self.audio_delay = (self.audio_delay + by).clamp(0.0, 5.0);
                self.apply_sound();
                self.say(format!("Audio delay {:.0} ms", self.audio_delay * 1000.0));
            }
        }
        if pressed(NONE, Key::B) && let Some(player) = &self.player {
            let tracks = player.audio_tracks();
            if tracks.len() > 1 {
                let next = &tracks[(tracks.iter().position(|t| t.on).unwrap_or(0) + 1) % tracks.len()];
                player.select_audio(next.stream);
                self.say(format!("Audio track: {}", next.name));
            } else {
                self.say("Only one audio track");
            }
        }
        if pressed(NONE, Key::I) {
            self.toggle_small();
        }
    }

    fn seek_by_text(&mut self) {
        let text = format!("{} / {}", clock(self.position()), clock(self.duration()));
        self.say(text);
    }

    /// The bars stay while something needs them.
    pub fn controls_visible(&self) -> bool {
        if self.controls_hidden {
            return false;
        }
        !self.playing() || !self.has_video() || self.panel.is_some() || self.seeking.is_some() || self.last_move.elapsed().as_secs_f32() < self.store.data.settings.hide_after
    }

    pub fn video_rect(&self, area: Rect) -> Rect {
        let mut aspect = self.shape.aspect.unwrap_or_else(|| self.player.as_ref().map_or(1.78, |p| p.aspect()));
        if self.shape.turns % 2 == 1 {
            aspect = 1.0 / aspect;
        }
        fit(area, aspect, self.shape.fill, self.shape.zoom)
    }
}

pub fn fit(area: Rect, aspect: f32, fill: bool, zoom: f32) -> Rect {
    let wide = area.width() / area.height() > aspect;
    let size = if wide != fill { egui::vec2(area.height() * aspect, area.height()) } else { egui::vec2(area.width(), area.width() / aspect) };
    Rect::from_center_size(area.center(), size * zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(clock(3723.9), "01:02:03");
        assert_eq!((parse_clock("1:02:03"), parse_clock(" 90 "), parse_clock("1:x"), parse_clock("")), (Some(3723.0), Some(90.0), None, None));
    }

    #[test]
    fn only_real_streams() {
        assert!(stream_url(" https://example.com/a.m3u8 ").is_some());
        assert_eq!(stream_url("example.com/live").unwrap(), "https://example.com/live");
        assert_eq!(stream_url("1.2.3.4:8000/radio").unwrap(), "http://1.2.3.4:8000/radio");
        for bad in ["", "example", "C:/x.mp4", r"C:\x.mp4", "file:///C:/x", "http://", "https://a b", r"\\server\x"] {
            assert!(stream_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn picture_fits() {
        let area = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1000.0));
        assert_eq!(fit(area, 2.0, false, 1.0).size(), egui::vec2(1000.0, 500.0));
        assert_eq!(fit(area, 2.0, true, 1.0).size(), egui::vec2(2000.0, 1000.0));
        assert_eq!(fit(area, 0.5, false, 2.0).size(), egui::vec2(1000.0, 2000.0));
    }
}
