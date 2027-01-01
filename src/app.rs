//! The app's state and everything it can do. Drawing lives in `ui`.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui::{self, ViewportCommand};
use notify::Watcher as _;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition};

use crate::{
    audio,
    cone::{self, Cone},
    import,
    library::{Library, fold},
    milkdrop,
    model::*,
    noise::{self, Noise},
    omega::{self, Omega},
    online,
    queue::Queue,
    scan,
    store::{PLAYLISTS, SONGS, STATS, Store},
    system::{self, TaskbarButton},
    tags::{self, CoverEdit, Fields},
    ui::covers::Textures,
};

/// Results of background work and signals from outside the window.
pub enum Msg {
    Audio(audio::Event),
    Scan(scan::Progress),
    FilesChanged,
    /// Bassed was started again, perhaps with files.
    Open(Vec<PathBuf>),
    Media(MediaControlEvent),
    Taskbar(TaskbarButton),
    Visuals(milkdrop::Ask),
    TrayToggle,
    Exit,
    AddFolders(Vec<PathBuf>),
    ArtistPicture(String, Result<Option<Vec<u8>>>),
    Matches(SongId, Result<Vec<online::Match>>),
    Details(SongId, Result<(online::Match, Option<Vec<u8>>)>),
    TagsSaved(Vec<(SongId, Result<Song>)>),
    Picture(PictureFor, Result<Vec<u8>>),
    Imported(Result<import::Imported>, bool),
    PlaylistFile(PathBuf, Result<Vec<PathBuf>>),
    Say(String),
    Problem(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum PictureFor {
    NewPlaylist,
    Playlist(u32),
    Editor(SongId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Search,
    Songs,
    Playlists,
    Playlist(u32),
    Folders,
    Folder(PathBuf),
    Artists,
    Artist(String),
    Albums,
    Album(String),
    Cone(cone::Page),
    Omega,
    MilkDrop,
    Noises,
    Queue,
    SongInfo(SongId),
    Editor(SongId),
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Normal,
    Mini,
    Full,
}

/// Something that needs a yes first.
#[derive(Clone, PartialEq)]
pub enum Action {
    DeletePlaylists(Vec<u32>),
    Blacklist(Vec<SongId>),
    BlacklistFolder(PathBuf),
    RemoveFolder(PathBuf),
    DeleteFiles(Vec<SongId>),
    ClearHistory,
    Reset,
}

pub enum Dialog {
    Confirm { title: String, text: String, button: &'static str, action: Action },
    NewPlaylist { name: String, songs: Vec<SongId>, cover: Option<Vec<u8>> },
    Rename { id: u32, name: String },
    Shortcuts,
}

pub struct Toast {
    pub text: String,
    pub problem: bool,
    pub until: Instant,
}

/// What the current song's listening record will say.
struct Listen {
    song: SongId,
    seconds: f64,
    since: Option<Instant>,
    seeks: Vec<(f32, u32)>,
}

#[derive(Default)]
pub struct ScanState {
    pub running: bool,
    again: bool,
    reread: bool,
    pub done: usize,
    pub total: usize,
    added: usize,
    announce: bool,
}

type Edit = Arc<dyn Fn(&mut Fields) + Send + Sync>;

pub struct Editor {
    pub song: SongId,
    pub original: Fields,
    pub fields: Fields,
    pub artists: String,
    pub album_artists: String,
    pub year: String,
    pub track: String,
    pub cover: CoverEdit,
    pub cover_texture: Option<egui::TextureHandle>,
    pub search: (String, String),
    pub matches: Option<Result<Vec<online::Match>, String>>,
    pub searching: bool,
    pub details: Option<(online::Match, Option<Vec<u8>>, [bool; 6])>,
}

/// A derived list that is kept until its inputs change.
pub struct Memo<T> {
    key: u64,
    value: Option<Rc<T>>,
}
impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self { key: 0, value: None }
    }
}
impl<T> Memo<T> {
    pub fn get(&mut self, key: impl std::hash::Hash, make: impl FnOnce() -> T) -> Rc<T> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let key = BuildHasherDefault::<DefaultHasher>::default().hash_one(key);
        if self.key != key || self.value.is_none() {
            (self.key, self.value) = (key, Some(Rc::new(make())));
        }
        self.value.clone().expect("just set")
    }
}

#[derive(Default)]
pub struct View {
    pub selected: HashSet<SongId>,
    /// Plain clicks add songs to the selection, instead of playing or opening something.
    pub selecting: bool,
    /// Row that shift-click selects from.
    pub anchor: usize,
    pub search: String,
    /// What the page's own search box says.
    pub filter: String,
    /// The same for the "Add to playlist" menu, and when that was last drawn.
    pub menu_filter: (String, u64),
    pub search_filter: u8,
    pub focus_search: bool,
    pub list: Memo<Vec<SongId>>,
    pub names: Memo<Vec<String>>,
    pub found: Memo<crate::library::Found>,
    pub folders: Memo<Vec<crate::library::Folder>>,
    pub playlists: Memo<Vec<u32>>,
    pub open_folders: HashSet<PathBuf>,
    /// Row being dragged in the queue.
    pub dragging: Option<usize>,
    pub scroll_to_current: bool,
    pub seek_drag: Option<f32>,
    pub sizes: Option<(Instant, u64, u64, Option<(u64, u64)>)>,
    pub mouse_moved: Option<Instant>,
}

pub struct App {
    pub ctx: egui::Context,
    pub dir: PathBuf,
    pub store: Store,
    pub lib: Library,
    pub settings: Settings,
    saved_settings: Settings,
    pub queue: Queue,
    pub now: Option<SongId>,
    pub playing: bool,
    pub engine: audio::Engine,
    /// The engine has the current song open, rather than just the interface showing it.
    loaded: bool,
    start_at: f64,
    failures: usize,
    listen: Option<Listen>,

    pub mode: Mode,
    pub history: Vec<Page>,
    pub history_at: usize,
    pub view: View,
    pub editor: Option<Editor>,
    pub dialog: Option<Dialog>,
    pub dont_ask: bool,
    pub toasts: Vec<Toast>,
    pub textures: Textures,
    /// Started when first shown.
    pub visuals: Option<milkdrop::Visuals>,
    /// The video player. Started when first shown.
    pub cone: Option<Cone>,
    /// The video on the page and whether it plays, as Windows was told.
    cone_shown: Option<(String, bool)>,
    /// The downloader. Started when first shown.
    pub omega: Option<Omega>,
    /// Started with the first noise.
    noise: Option<Noise>,
    /// Not remembered: nobody wants a surprise at the next start.
    pub noises_on: [bool; noise::COUNT],
    /// Pictures from Deezer by artist; 0 when there is none.
    pub artist_art: HashMap<String, u64>,
    asking: HashSet<String>,

    pub scan: ScanState,
    stop_scan: Arc<AtomicBool>,
    refresh_after: Option<Instant>,
    waiting_edits: Vec<(SongId, Edit, CoverEdit)>,
    watcher: Option<notify::RecommendedWatcher>,

    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    media: Option<MediaControls>,
    taskbar: Option<system::Taskbar>,
    pub tray: Option<tray_icon::TrayIcon>,
    pub window: isize,
    pub quitting: bool,
    pub hidden: bool,
    awake: bool,
    pub on_battery: bool,
    last_save: Instant,
    last_position_save: Instant,
    last_battery_check: Option<Instant>,
}

/// Sends messages to the app from any thread.
#[derive(Clone)]
pub struct Post {
    tx: Sender<Msg>,
    ctx: egui::Context,
}
impl Post {
    #[cfg(test)]
    pub fn nowhere(ctx: &egui::Context) -> Self {
        Self { tx: channel().0, ctx: ctx.clone() }
    }
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }
}

impl App {
    pub fn new(ctx: egui::Context, dir: PathBuf, store: Store, window: isize) -> Result<Self> {
        let settings: Settings = store.meta("settings").unwrap_or_default();
        let mut lib = Library::new(
            store.load(SONGS)?.into_iter().collect(),
            store.load(STATS)?.into_iter().collect(),
            store.load(PLAYLISTS)?.into_iter().collect(),
        );
        lib.refresh(&settings);
        let session: Session = store.meta("session").unwrap_or_default();
        let mut queue = Queue::restore(&session);
        queue.retain(|id| lib.songs.contains_key(&id));

        let (tx, rx) = channel();
        let post = Post { tx: tx.clone(), ctx: ctx.clone() };
        let engine = audio::Engine::start({
            let post = post.clone();
            move |event| post.send(Msg::Audio(event))
        });
        let start = match settings.start_page {
            StartPage::Songs => Page::Songs,
            StartPage::Search => Page::Search,
            StartPage::Playlists => Page::Playlists,
            StartPage::Folders => Page::Folders,
            StartPage::Artists => Page::Artists,
            StartPage::Albums => Page::Albums,
        };
        let mut app = Self {
            textures: Textures::new(ctx.clone(), store.covers()),
            visuals: None,
            cone: None,
            cone_shown: None,
            omega: None,
            noise: None,
            noises_on: Default::default(),
            artist_art: store.meta("artist_art").unwrap_or_default(),
            now: queue.current(),
            start_at: store.meta("position").unwrap_or(session.position),
            ctx,
            dir,
            store,
            lib,
            saved_settings: settings.clone(),
            settings,
            queue,
            playing: false,
            engine,
            loaded: false,
            failures: 0,
            listen: None,
            mode: Mode::Normal,
            history: vec![start],
            history_at: 0,
            view: View::default(),
            editor: None,
            dialog: None,
            dont_ask: false,
            toasts: Vec::new(),
            asking: HashSet::new(),
            scan: ScanState::default(),
            stop_scan: Arc::default(),
            refresh_after: None,
            waiting_edits: Vec::new(),
            watcher: None,
            tx,
            rx,
            media: None,
            taskbar: None,
            tray: None,
            window,
            quitting: false,
            hidden: false,
            awake: false,
            on_battery: false,
            last_save: Instant::now(),
            last_position_save: Instant::now(),
            last_battery_check: None,
        };
        app.apply_volume();
        app.engine.set_speed(app.settings.speed);
        if window != 0 {
            app.connect_windows();
        }
        app.first_start();
        app.watch();
        app.rescan(false, false);
        app.show_media();
        Ok(app)
    }

    pub fn post(&self) -> Post {
        Post { tx: self.tx.clone(), ctx: self.ctx.clone() }
    }

    /// Runs slow work away from the interface.
    pub fn background(&self, work: impl FnOnce() -> Msg + Send + 'static) {
        let post = self.post();
        std::thread::spawn(move || post.send(work()));
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast(text.into(), false);
    }
    pub fn problem(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::warn!("{text}");
        self.toast(text, true);
    }
    fn toast(&mut self, text: String, problem: bool) {
        self.toasts.retain(|t| t.text != text);
        if self.toasts.len() >= 4 {
            self.toasts.remove(0);
        }
        let seconds = if problem { 9 } else { 5 };
        self.toasts.push(Toast {
            text,
            problem,
            until: Instant::now() + Duration::from_secs(seconds),
        });
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------ Windows

    fn connect_windows(&mut self) {
        let post = self.post();
        let hwnd = Some(self.window as *mut std::ffi::c_void);
        let config = souvlaki::PlatformConfig { display_name: "Bassed", dbus_name: "bassed", hwnd };
        match MediaControls::new(config) {
            Ok(mut media) => {
                let post = post.clone();
                if let Err(e) = media.attach(move |event| post.send(Msg::Media(event))) {
                    log::warn!("Media keys: {e:?}");
                }
                self.media = Some(media);
            }
            Err(e) => log::warn!("Media keys: {e:?}"),
        }
        let on_click = {
            let post = post.clone();
            move |button| post.send(Msg::Taskbar(button))
        };
        match system::Taskbar::new(self.window, on_click) {
            Ok(taskbar) => self.taskbar = Some(taskbar),
            Err(e) => log::warn!("Taskbar buttons: {e:#}"),
        }
        system::listen(&self.dir, move |files| post.send(Msg::Open(files)));
        match self.make_tray() {
            Ok(tray) => self.tray = Some(tray),
            Err(e) => log::warn!("Tray icon: {e:#}"),
        }
    }

    fn make_tray(&self) -> Result<tray_icon::TrayIcon> {
        use tray_icon::{MouseButton, TrayIconEvent, menu::*};
        let menu = Menu::new();
        let toggle = MenuItem::new("Show or hide Bassed", true, None);
        let exit = MenuItem::new("Exit", true, None);
        menu.append_items(&[&toggle, &PredefinedMenuItem::separator(), &exit])?;
        let exit_id = exit.id().clone();
        let post = self.post();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            post.send(if event.id == exit_id { Msg::Exit } else { Msg::TrayToggle });
        })));
        let post = self.post();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } = event {
                post.send(Msg::TrayToggle);
            }
        }));
        let image = image::load_from_memory(crate::ui::theme::LOGO)?
            .resize_exact(32, 32, image::imageops::FilterType::CatmullRom)
            .into_rgba8();
        Ok(tray_icon::TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Bassed")
            .with_icon(tray_icon::Icon::from_rgba(image.into_raw(), 32, 32)?)
            .build()?)
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden && let Some(cone) = &mut self.cone {
            cone.pause();
        }
        self.hidden = hidden;
        self.ctx.send_viewport_cmd(ViewportCommand::Visible(!hidden));
        if !hidden {
            self.ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if mode == self.mode {
            return;
        }
        self.remember_window();
        if self.mode == Mode::Full {
            self.ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        let (was, now) = (self.mode, mode);
        self.mode = mode;
        let min =
            if now == Mode::Mini { egui::vec2(270.0, 200.0) } else { egui::vec2(720.0, 500.0) };
        self.ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(min));
        match now {
            Mode::Mini => {
                self.ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                match self.settings.mini_window {
                    Some(at) => system::place_window(self.window, at),
                    None => {
                        self.ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                            340.0, 252.0,
                        )));
                    }
                }
            }
            _ if was == Mode::Mini => {
                if let Some(at) = self.settings.window {
                    system::place_window(self.window, at);
                }
                self.ctx.send_viewport_cmd(ViewportCommand::Maximized(self.settings.maximized));
            }
            _ => {}
        }
        if now == Mode::Full {
            self.ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        }
        self.apply_on_top();
    }

    pub fn apply_on_top(&self) {
        let level = if self.mode == Mode::Mini && self.settings.mini_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        self.ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
    }

    fn remember_window(&mut self) {
        let Some((place, maximized)) = system::window_place(self.window) else { return };
        match self.mode {
            Mode::Normal => {
                (self.settings.window, self.settings.maximized) = (Some(place), maximized);
            }
            Mode::Mini => self.settings.mini_window = Some(place),
            Mode::Full => {}
        }
    }

    // ------------------------------------------------------------ pages

    pub fn page(&self) -> &Page {
        &self.history[self.history_at]
    }

    pub fn go(&mut self, page: Page) {
        if *self.page() == page {
            return;
        }
        self.history.truncate(self.history_at + 1);
        self.history.push(page);
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.history_at = self.history.len() - 1;
        self.page_changed();
    }
    pub fn go_back(&mut self) {
        if self.history_at > 0 {
            self.history_at -= 1;
            self.page_changed();
        }
    }
    pub fn go_forward(&mut self) {
        if self.history_at + 1 < self.history.len() {
            self.history_at += 1;
            self.page_changed();
        }
    }
    fn page_changed(&mut self) {
        let video_page = match self.page() {
            Page::Cone(page) => Some(page.clone()),
            _ => None,
        };
        if let Some(cone) = &mut self.cone {
            cone.page_changed(video_page);
        }
        self.view.selected.clear();
        self.view.selecting = false;
        self.view.filter.clear();
        self.view.anchor = 0;
        self.view.dragging = None;
        self.view.scroll_to_current = *self.page() == Page::Queue;
        self.view.focus_search = *self.page() == Page::Search;
    }

    // ------------------------------------------------------------ videos

    pub fn cone(&mut self) -> &mut Cone {
        self.cone.get_or_insert_with(|| Cone::new(self.ctx.clone(), &self.dir, self.window != 0))
    }

    pub fn omega(&mut self) -> &mut Omega {
        let post = self.post();
        self.omega.get_or_insert_with(|| {
            if self.window != 0 {
                omega::tools::keep_updated(self.dir.join("tools"), self.ctx.clone());
            }
            Omega::new(&self.ctx, post)
        })
    }

    /// Cone's player is open, rather than its library or a page of Bassed.
    pub fn shows_video(&self) -> bool {
        matches!(self.page(), Page::Cone(_)) && self.cone.as_ref().is_some_and(Cone::shows_player)
    }

    /// Media keys are for the video, unless music plays.
    fn video_first(&mut self) -> Option<&mut Cone> {
        if self.playing || self.cone_shown.is_none() { None } else { self.cone.as_mut() }
    }

    fn tick_cone(&mut self) {
        let mut shown = None;
        let on_page = matches!(self.page(), Page::Cone(_));
        if let Some(cone) = &mut self.cone {
            cone.tick();
            if on_page && cone.source().is_some() {
                shown = Some((cone.title(), cone.playing()));
            }
        }
        self.answer_cone();
        if shown == self.cone_shown {
            return;
        }
        let started =
            shown.as_ref().is_some_and(|s| s.1) && !self.cone_shown.as_ref().is_some_and(|s| s.1);
        self.cone_shown = shown;
        if started && self.playing {
            self.toggle_play();
        }
        self.show_media();
    }

    /// Does what Cone asked for.
    pub fn answer_cone(&mut self) {
        let asks = self.cone.as_mut().map(|c| std::mem::take(&mut c.asks)).unwrap_or_default();
        for ask in asks {
            match ask {
                cone::Ask::Mode(mode) => self.set_mode(mode),
                cone::Ask::Go(page) => self.go_video(page),
                cone::Ask::ForgetPlaylists => {
                    let mut i = 0;
                    self.history.retain(|page| {
                        let keep = !matches!(page, Page::Cone(cone::Page::Playlist(_)));
                        self.history_at -= usize::from(!keep && i < self.history_at);
                        i += 1;
                        keep
                    });
                }
            }
        }
        if let Some(cone) = &mut self.cone {
            cone.mode = self.mode;
        }
    }

    /// Also leaves the player when its page is already open.
    pub fn go_video(&mut self, page: cone::Page) {
        self.cone().in_player = false;
        self.go(Page::Cone(page));
    }

    pub fn open_videos(&mut self, files: Vec<PathBuf>) {
        if !matches!(self.page(), Page::Cone(_)) {
            self.go_video(cone::Page::Home);
        }
        if self.mode == Mode::Mini {
            self.set_mode(Mode::Normal);
        }
        self.cone().open_paths(files);
    }

    // ------------------------------------------------------------ playback

    pub fn position(&self) -> f64 {
        let at = if self.loaded { self.engine.position() } else { self.start_at };
        at.min(self.duration())
    }
    pub fn duration(&self) -> f64 {
        self.now.and_then(|id| self.lib.song(id)).map_or(0.0, |s| f64::from(s.duration))
    }

    /// Plays a list from `first`, or from the top.
    pub fn play_list(&mut self, ids: &[SongId], first: Option<SongId>, shuffle: bool) {
        let mut ids: Vec<SongId> = ids
            .iter()
            .copied()
            .filter(|id| !self.lib.blocked.contains(id) || Some(*id) == first)
            .collect();
        if ids.is_empty() {
            // Everything is blacklisted, but the user asked for it.
            ids = first.into_iter().collect();
        }
        if shuffle {
            self.settings.shuffle = true;
        }
        self.queue.set(ids, first, self.settings.shuffle);
        self.play_current(0.0);
    }

    fn play_current(&mut self, position: f64) {
        self.finish_listen();
        self.now = self.queue.current();
        let Some(id) = self.now else { return self.stop() };
        let Some(song) = self.lib.song(id) else { return };
        self.engine.load(song.path.clone(), position, true);
        self.loaded = true;
        self.start_at = position;
        self.playing = true;
        if let Some(cone) = &mut self.cone {
            cone.pause();
        }
        self.listen =
            Some(Listen { song: id, seconds: 0.0, since: Some(Instant::now()), seeks: Vec::new() });
        if id < EXTERNAL {
            *self.lib.stats.entry(id).or_default().listens.entry(today()).or_insert(0) += 1;
            self.save_stats(id);
        }
        self.save_session();
        self.show_media();
        self.save_waiting_edits();
        if *self.page() == Page::Queue && self.settings.queue_follows {
            self.view.scroll_to_current = true;
        }
    }

    pub fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
            self.engine.pause();
            self.stop_clock();
            self.save_position();
        } else if self.now.is_none() {
            let page_songs = self.lib.songs.keys().copied().collect::<Vec<_>>();
            let mut ids = page_songs;
            self.lib.sort(&mut ids, self.settings.song_sort);
            if !ids.is_empty() {
                self.play_list(&ids, None, false);
            }
            return;
        } else if self.loaded {
            self.playing = true;
            self.engine.play();
            if let Some(cone) = &mut self.cone {
                cone.pause();
            }
            if let Some(l) = &mut self.listen {
                l.since = Some(Instant::now());
            }
        } else {
            return self.play_current(self.start_at);
        }
        self.show_media();
    }

    pub fn next(&mut self, auto: bool) {
        match self.queue.next(self.settings.repeat, auto) {
            Some(_) => self.play_current(0.0),
            None => self.stop(),
        }
    }

    pub fn previous(&mut self) {
        if self.position() > 5.0 {
            self.seek(0.0);
        } else if self.queue.previous().is_some() {
            self.play_current(0.0);
        }
    }

    pub fn play_at(&mut self, i: usize) {
        if i < self.queue.ids.len() {
            self.queue.at = i;
            self.play_current(0.0);
        }
    }

    /// Stops at the start of the current song.
    fn stop(&mut self) {
        self.finish_listen();
        self.engine.stop();
        self.loaded = false;
        self.start_at = 0.0;
        self.playing = false;
        self.now = self.queue.current();
        self.save_session();
        self.show_media();
        self.save_waiting_edits();
    }

    pub fn seek(&mut self, seconds: f64) {
        let seconds = seconds.clamp(0.0, self.duration());
        if self.loaded {
            self.engine.seek(seconds);
        } else {
            self.start_at = seconds;
        }
        if let Some(listen) = &mut self.listen {
            let at = seconds as f32;
            match listen.seeks.iter_mut().find(|(p, _)| (p - at).abs() < 5.0) {
                Some(near) => near.1 += 1,
                None => listen.seeks.push((at, 1)),
            }
        }
        self.show_media();
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.settings.speed = ((speed * 20.0).round() / 20.0).clamp(0.25, 4.0);
        self.stop_clock();
        self.engine.set_speed(self.settings.speed);
        if let Some(l) = self.listen.as_mut().filter(|_| self.playing) {
            l.since = Some(Instant::now());
        }
    }
    pub fn set_volume(&mut self, volume: f32) {
        self.settings.volume = volume.clamp(0.0, 1.0);
        self.settings.muted = false;
        self.apply_volume();
    }
    pub fn toggle_mute(&mut self) {
        self.settings.muted = !self.settings.muted;
        self.apply_volume();
    }
    fn apply_volume(&self) {
        self.engine.set_volume(if self.settings.muted { 0.0 } else { self.settings.volume });
    }
    pub fn noise_volume(&self, index: usize) -> f32 {
        self.settings.noise_volumes.get(noise::SOUNDS[index].0).copied().unwrap_or(0.5)
    }
    /// Switches a noise, or passes on its new volume.
    pub fn set_noise(&mut self, index: usize, on: bool) {
        self.noises_on[index] = on;
        // Tests have no window, and should stay quiet.
        if self.window == 0 {
            return;
        }
        let post = self.post();
        let volume = if on { self.noise_volume(index) } else { 0.0 };
        self.noise
            .get_or_insert_with(|| Noise::start(move |text| post.send(Msg::Problem(text))))
            .set(index, volume);
    }
    pub fn toggle_shuffle(&mut self) {
        self.settings.shuffle = !self.settings.shuffle;
        if self.settings.shuffle {
            self.queue.shuffle()
        } else {
            self.queue.unshuffle()
        }
        self.save_session();
    }
    pub fn next_repeat(&mut self) {
        self.settings.repeat = match self.settings.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    pub fn play_next(&mut self, ids: &[SongId]) {
        self.queue.play_next(ids);
        self.queue_changed();
        self.say(format!("Playing {} next", count(ids.len(), "song")));
    }
    pub fn add_to_queue(&mut self, ids: &[SongId]) {
        self.queue.add(ids);
        self.queue_changed();
        self.say(format!("Added {} to the queue", count(ids.len(), "song")));
    }
    /// Call after editing the queue directly.
    pub fn queue_changed(&mut self) {
        if self.queue.current() != self.now {
            if self.playing && self.queue.current().is_some() {
                return self.play_current(0.0);
            }
            return self.stop();
        }
        self.save_session();
    }

    fn stop_clock(&mut self) {
        let speed = self.settings.speed;
        if let Some(l) = &mut self.listen
            && let Some(since) = l.since.take()
        {
            l.seconds += since.elapsed().as_secs_f64() * speed;
        }
    }

    fn finish_listen(&mut self) {
        self.stop_clock();
        let Some(listen) = self.listen.take().filter(|l| l.song < EXTERNAL) else { return };
        let Some(song) = self.lib.songs.get(&listen.song) else { return };
        let part = listen.seconds / f64::from(song.duration.max(1.0));
        let stats = self.lib.stats.entry(listen.song).or_default();
        if part < 0.1 {
            stats.skips += 1;
        } else if part > 0.9 {
            stats.full_listens += 1;
        }
        let seeks: Vec<_> = listen.seeks.into_iter().filter(|s| s.1 >= 3).collect();
        stats.add_seeks(&seeks);
        self.save_stats(listen.song);
    }

    fn save_stats(&self, id: SongId) {
        if let Some(stats) = self.lib.stats.get(&id) {
            self.store.put(STATS, id, stats);
        }
    }
    fn save_position(&mut self) {
        self.last_position_save = Instant::now();
        self.store.put_meta("position", &self.position());
    }
    fn save_session(&mut self) {
        let mut session = self.queue.save(0.0);
        if session.queue.iter().any(|id| *id >= EXTERNAL) {
            let mut queue = self.queue.clone();
            queue.retain(|id| id < EXTERNAL);
            session = queue.save(0.0);
        }
        self.store.put_meta("session", &session);
        self.save_position();
    }

    /// Tells Windows what is playing: media keys overlay, taskbar buttons, window title.
    fn show_media(&mut self) {
        let position = self.position();
        let song = self.now.and_then(|id| self.lib.song(id)).cloned();
        let video = self.cone_shown.clone().filter(|_| !self.playing);
        let title = match (&song, &video) {
            (_, Some((title, _))) => format!("{title} - Bassed"),
            (Some(s), _) if self.playing => format!("{} - {}", s.title, s.artist_line()),
            _ => "Bassed".into(),
        };
        self.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
        if let Some(tray) = &self.tray {
            // Windows cuts this at 127 characters and rejects more.
            let _ = tray.set_tooltip(Some(title.chars().take(100).collect::<String>()));
        }
        if let Some(taskbar) = &self.taskbar {
            taskbar.update(self.playing || video.as_ref().is_some_and(|v| v.1), false);
        }
        let Some(media) = &mut self.media else { return };
        if let Some((title, playing)) = video {
            let _ = media.set_metadata(MediaMetadata { title: Some(&title), ..Default::default() });
            let _ = media.set_playback(if playing {
                MediaPlayback::Playing { progress: None }
            } else {
                MediaPlayback::Paused { progress: None }
            });
            return;
        }
        let Some(song) = song else {
            let _ = media.set_playback(MediaPlayback::Stopped);
            return;
        };
        let cover = self.store.covers().get(song.cover).and_then(|jpeg| {
            let path = self.dir.join("now-playing.jpg");
            std::fs::write(&path, jpeg).ok()?;
            Some(format!("file://{}", path.display()))
        });
        let _ = media.set_metadata(MediaMetadata {
            title: Some(&song.title),
            album: Some(&song.album),
            artist: Some(&song.artist_line()),
            cover_url: cover.as_deref(),
            duration: Some(Duration::from_secs_f32(song.duration.max(0.0))),
        });
        let progress = Some(MediaPosition(Duration::from_secs_f64(position.max(0.0))));
        let _ = media.set_playback(if self.playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        });
    }

    /// Plays files from anywhere, also when they aren't in the library.
    pub fn open_files(&mut self, files: Vec<PathBuf>) {
        let (videos, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| cone::is_media(p));
        if !videos.is_empty() {
            return self.open_videos(videos);
        }
        let mut ids = Vec::new();
        for path in files.into_iter().filter(|p| is_audio(p)) {
            if let Some(id) = self.lib.id_of(&path) {
                ids.push(id);
                continue;
            }
            match scan::read_song(&path, &self.store.covers()) {
                Ok(mut song) => {
                    let known = self.lib.external.values().find(|s| s.path == song.path);
                    song.id = known.map_or(EXTERNAL + self.lib.external.len() as u32, |s| s.id);
                    ids.push(song.id);
                    self.lib.external.insert(song.id, song);
                }
                Err(e) => self.problem(format!("{e:#}")),
            }
        }
        if !ids.is_empty() {
            self.queue.set(ids, None, false);
            self.play_current(0.0);
        }
    }

    // ------------------------------------------------------------ library

    fn first_start(&mut self) {
        if self.store.meta::<bool>("started").is_some() {
            return;
        }
        // The Electron version of Aron, as this was called, kept its files in this same folder.
        if self.dir.join("songs.json").exists() {
            match import::read(&self.dir) {
                Ok(old) => self.take_import(old, true),
                Err(e) => {
                    // Not marked as started, so the next start tries again.
                    return self.problem(format!("Couldn't bring over your old library: {e:#}"));
                }
            }
        }
        self.store.put_meta("started", &true);
    }

    pub fn import_from(&mut self, path: PathBuf) {
        self.say("Importing…");
        self.background(move || {
            let result =
                if path.is_file() { import::read_backup(&path) } else { import::read(&path) };
            Msg::Imported(result, false)
        });
    }

    fn take_import(&mut self, old: import::Imported, first: bool) {
        let mut next = self.lib.next_id();
        let ids: Vec<SongId> = old
            .songs
            .into_iter()
            .map(|mut song| {
                if let Some(id) = self.lib.id_of(&song.path) {
                    return id;
                }
                song.id = next;
                next += 1;
                self.store.put(SONGS, song.id, &song);
                let id = song.id;
                self.lib.songs.insert(id, song);
                id
            })
            .collect();
        for (i, new) in old.stats {
            // Importing twice mustn't count anything twice.
            let stats = self.lib.stats.entry(ids[i]).or_default();
            stats.skips = stats.skips.max(new.skips);
            stats.full_listens = stats.full_listens.max(new.full_listens);
            for (day, n) in new.listens {
                let known = stats.listens.entry(day).or_insert(0);
                *known = n.max(*known);
            }
            if stats.seeks.is_empty() {
                stats.seeks = new.seeks;
            }
            self.store.put(STATS, ids[i], stats);
        }
        let mut playlists = 0;
        for (mut playlist, art) in old.playlists {
            playlist.songs = playlist.songs.iter().map(|i| ids[*i as usize]).collect();
            if self
                .lib
                .playlists
                .values()
                .any(|p| p.name == playlist.name && p.songs == playlist.songs)
            {
                continue;
            }
            playlist.id = self.next_playlist_id();
            if let Some(jpeg) = art {
                playlist.cover = tags::cover_key(&jpeg);
                self.store.covers().put(playlist.cover, jpeg);
            }
            self.store.put(PLAYLISTS, playlist.id, &playlist);
            self.lib.playlists.insert(playlist.id, playlist);
            playlists += 1;
        }
        if let Some(mut settings) = old.settings {
            settings.folders = std::mem::take(&mut self.settings.folders);
            settings.blocked_songs = std::mem::take(&mut self.settings.blocked_songs);
            settings.blocked_folders = std::mem::take(&mut self.settings.blocked_folders);
            self.settings = settings;
            self.apply_volume();
            self.set_speed(self.settings.speed);
        }
        self.settings.blocked_songs.extend(old.blocked_songs.iter().map(|i| ids[*i]));
        self.settings.blocked_folders.extend(old.blocked_folders);
        if let Some(theme) = old.theme.filter(|_| first) {
            self.settings.theme = theme;
        }
        for folder in old.folders {
            if !self.settings.folders.iter().any(|f| path_key(f) == path_key(&folder)) {
                self.settings.folders.push(folder);
            }
        }
        // Without its folders and blacklist the library would be half imported.
        self.save_settings();
        self.lib.refresh(&self.settings);
        self.say(format!(
            "Imported {} and {}",
            count(ids.len(), "song"),
            count(playlists, "playlist")
        ));
        self.watch();
        self.rescan(false, false);
    }

    pub fn add_folders(&mut self, folders: Vec<PathBuf>) {
        for folder in folders {
            if self.settings.folders.iter().any(|f| path_key(f) == path_key(&folder)) {
                self.say("That folder is already in your library");
            } else {
                self.settings.folders.push(folder);
            }
        }
        self.watch();
        self.rescan(false, true);
    }

    pub fn pick_folders(&self) {
        self.background(|| {
            let picked = rfd::FileDialog::new().set_title("Add music folders").pick_folders();
            Msg::AddFolders(picked.unwrap_or_default())
        });
    }

    /// Follows changes that other programs make in the music folders.
    fn watch(&mut self) {
        self.watcher = None;
        let post = self.post();
        let handler = move |event: notify::Result<notify::Event>| match event {
            Ok(e) if e.kind.is_access() => {}
            Ok(e)
                if !e.paths.is_empty()
                    && e.paths.iter().all(|p| p.extension().is_some_and(|x| x == "bassed-tmp")) => {
            }
            Ok(_) => post.send(Msg::FilesChanged),
            Err(e) => log::warn!("Watching folders: {e}"),
        };
        match notify::recommended_watcher(handler) {
            Ok(mut watcher) => {
                for folder in &self.settings.folders {
                    if let Err(e) = watcher.watch(folder, notify::RecursiveMode::Recursive) {
                        log::warn!("Can't watch {}: {e}", folder.display());
                    }
                }
                self.watcher = Some(watcher);
            }
            Err(e) => log::warn!("Watching folders: {e}"),
        }
    }

    /// Looks for changes. `reread` reads unchanged files again; `announce` always says the result.
    pub fn rescan(&mut self, reread: bool, announce: bool) {
        self.scan.reread |= reread;
        self.scan.announce |= announce;
        if self.scan.running {
            self.scan.again = true;
            return;
        }
        if self.settings.folders.is_empty() {
            return;
        }
        let reread = std::mem::take(&mut self.scan.reread);
        (self.scan.running, self.scan.again) = (true, false);
        (self.scan.done, self.scan.total, self.scan.added) = (0, 0, 0);
        self.stop_scan = Arc::default();
        let (folders, stop, post) =
            (self.settings.folders.clone(), self.stop_scan.clone(), self.post());
        let (known, covers) =
            (self.lib.songs.values().cloned().collect::<Vec<_>>(), self.store.covers());
        std::thread::spawn(move || {
            let send = |p| post.send(Msg::Scan(p));
            scan::run(&folders, &known, reread, &covers, &stop, &send);
        });
    }

    fn on_scan(&mut self, progress: scan::Progress) {
        match progress {
            scan::Progress::Step { done, total } => {
                (self.scan.done, self.scan.total) = (done, total)
            }
            scan::Progress::Songs(songs) => {
                let mut next = self.lib.next_id();
                for mut song in songs {
                    if song.id == 0 {
                        // Another scan or an import may have added it meanwhile.
                        song.id = self.lib.id_of(&song.path).unwrap_or_else(|| {
                            next += 1;
                            next - 1
                        });
                        self.scan.added += 1;
                    } else if !self.settings.folders.iter().any(|f| is_inside(&song.path, f)) {
                        continue;
                    }
                    self.textures.forget_song(song.id);
                    self.store.put(SONGS, song.id, &song);
                    self.lib.songs.insert(song.id, song);
                }
                // Regrouping 20,000 songs for every batch would slow the interface down.
                self.refresh_after.get_or_insert(Instant::now() + Duration::from_millis(700));
            }
            scan::Progress::Done { gone, failed } => {
                self.scan.running = false;
                let ids: Vec<SongId> = gone
                    .iter()
                    .filter(|g| self.lib.songs.get(&g.id).is_some_and(|s| s.path == g.path))
                    .map(|g| g.id)
                    .collect();
                if !ids.is_empty() {
                    self.forget(&ids);
                    self.say(format!("Removed {} that no longer exist", count(ids.len(), "song")));
                }
                let (added, announce) = (self.scan.added, std::mem::take(&mut self.scan.announce));
                if added > 0 {
                    self.say(format!("Added {}", count(added, "song")));
                } else if announce && ids.is_empty() {
                    self.say("Your library is up to date");
                }
                if !failed.is_empty() && (announce || added > 0) {
                    let name =
                        failed[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.problem(format!(
                        "Couldn't read {}, for example {name}",
                        count(failed.len(), "file")
                    ));
                }
                if self.refresh_after.take().is_some() {
                    self.lib.refresh(&self.settings);
                }
                if self.scan.again {
                    self.rescan(false, false);
                }
            }
        }
    }

    /// Takes songs out of the library, not off the disk.
    pub fn forget(&mut self, ids: &[SongId]) {
        let ids: HashSet<SongId> = ids.iter().copied().collect();
        for id in &ids {
            self.lib.songs.remove(id);
            self.lib.stats.remove(id);
            self.store.delete(SONGS, *id);
            self.store.delete(STATS, *id);
            self.settings.blocked_songs.remove(id);
        }
        for playlist in self.lib.playlists.values_mut().filter(|p| p.id != UNORGANIZED) {
            if playlist.songs.iter().any(|id| ids.contains(id)) {
                playlist.songs.retain(|id| !ids.contains(id));
                self.store.put(PLAYLISTS, playlist.id, playlist);
            }
        }
        self.view.selected.retain(|id| !ids.contains(id));
        self.lib.refresh(&self.settings);
        if self.queue.ids.iter().any(|id| ids.contains(id)) {
            self.queue.retain(|id| !ids.contains(&id));
            self.queue_changed();
        }
    }

    pub fn set_blocked(&mut self, ids: &[SongId], blocked: bool) {
        for id in ids {
            if blocked {
                self.settings.blocked_songs.insert(*id);
            } else {
                self.settings.blocked_songs.remove(id);
            }
        }
        self.lib.refresh(&self.settings);
    }

    /// Does something risky, after asking.
    pub fn ask(&mut self, action: Action) {
        let songs = |ids: &[SongId]| match ids {
            [one] => format!("“{}”", self.lib.song(*one).map_or("this song", |s| &s.title)),
            many => count(many.len(), "song"),
        };
        let name = |p: &Path| {
            p.file_name().map_or(p.display().to_string(), |n| n.to_string_lossy().into())
        };
        let (title, text, button) = match &action {
            Action::DeletePlaylists(ids) => {
                let what = match ids.as_slice() {
                    [one] => format!("“{}”", self.lib.playlists.get(one).map_or("", |p| &p.name)),
                    many => count(many.len(), "playlist"),
                };
                (format!("Delete {what}?"), "The songs stay in your library.".into(), "Delete")
            }
            Action::Blacklist(_) | Action::BlacklistFolder(_) if !self.settings.confirm_blacklist => {
                return self.run(action);
            }
            Action::Blacklist(ids) => (
                format!("Blacklist {}?", songs(ids)),
                "Blacklisted songs stay in your library, but “Play all” and shuffling leave them out."
                    .into(),
                "Blacklist",
            ),
            Action::BlacklistFolder(path) => (
                format!("Blacklist the folder “{}”?", name(path)),
                "Its songs stay in your library, but “Play all” and shuffling leave them out.".into(),
                "Blacklist",
            ),
            Action::RemoveFolder(path) => (
                format!("Remove “{}” from the library?", name(path)),
                "Its songs also leave your playlists, and their listening history is erased. \
                 The files stay on your computer."
                    .into(),
                "Remove",
            ),
            Action::DeleteFiles(ids) => (
                format!("Delete {}?", songs(ids)),
                "The files go to the recycle bin, and leave your library and playlists.".into(),
                "Delete",
            ),
            Action::ClearHistory => (
                "Clear your listening history?".into(),
                "This erases how often you listened to every song. It can't be undone.".into(),
                "Clear",
            ),
            Action::Reset => (
                "Reset Bassed?".into(),
                "This erases your library, playlists, listening history and settings. It can't be \
                 undone. Your music files are not touched."
                    .into(),
                "Reset",
            ),
        };
        self.dont_ask = false;
        self.dialog = Some(Dialog::Confirm { title, text, button, action });
    }

    pub fn run(&mut self, action: Action) {
        match action {
            Action::DeletePlaylists(ids) => {
                for id in ids {
                    self.lib.playlists.remove(&id);
                    self.store.delete(PLAYLISTS, id);
                }
                self.lib.playlists_changed();
                if matches!(self.page(), Page::Playlist(id) if !self.lib.playlists.contains_key(id))
                {
                    self.go(Page::Playlists);
                }
            }
            Action::Blacklist(ids) => self.set_blocked(&ids, true),
            Action::BlacklistFolder(path) => {
                self.settings.blocked_folders.insert(path);
                self.lib.refresh(&self.settings);
            }
            Action::RemoveFolder(path) => {
                self.settings.folders.retain(|f| *f != path);
                self.settings.blocked_folders.retain(|f| *f != path && !is_inside(f, &path));
                // A running scan still knows the old folders.
                if self.scan.running {
                    self.stop_scan.store(true, Relaxed);
                    self.scan.running = false;
                }
                let folders = &self.settings.folders;
                let ids: Vec<SongId> = self
                    .lib
                    .songs
                    .values()
                    .filter(|s| !folders.iter().any(|f| is_inside(&s.path, f)))
                    .map(|s| s.id)
                    .collect();
                self.forget(&ids);
                self.watch();
                self.rescan(false, false);
                if matches!(self.page(), Page::Folder(_)) {
                    self.go(Page::Folders);
                }
            }
            Action::DeleteFiles(ids) => {
                if self.now.is_some_and(|now| ids.contains(&now)) {
                    // Lets go of the file first.
                    self.engine.stop();
                    self.loaded = false;
                    std::thread::sleep(Duration::from_millis(150));
                }
                let mut deleted = Vec::new();
                for id in ids {
                    let Some(path) = self.lib.song(id).map(|s| s.path.clone()) else { continue };
                    match trash::delete(&path) {
                        Ok(()) => deleted.push(id),
                        Err(e) => self.problem(format!("Couldn't delete {}: {e}", path.display())),
                    }
                }
                self.forget(&deleted);
                if !deleted.is_empty() {
                    self.say(format!("Moved {} to the recycle bin", count(deleted.len(), "song")));
                }
            }
            Action::ClearHistory => {
                self.lib.stats.clear();
                self.store.clear(STATS);
                self.lib.version += 1;
                self.say("Listening history cleared");
            }
            Action::Reset => {
                self.stop_scan.store(true, Relaxed);
                self.scan = ScanState::default();
                self.listen = None;
                self.queue = Queue::default();
                self.stop();
                for table in [SONGS, STATS, PLAYLISTS] {
                    self.store.clear(table);
                }
                self.store.clear_covers();
                self.artist_art.clear();
                self.store.put_meta("artist_art", &self.artist_art);
                let window = (self.settings.window, self.settings.maximized);
                self.settings = Settings::default();
                (self.settings.window, self.settings.maximized) = window;
                let version = self.lib.version;
                self.lib = Library::default();
                self.lib.version = version;
                self.lib.refresh(&self.settings);
                self.textures.clear();
                self.apply_volume();
                self.engine.set_speed(1.0);
                if let Err(e) = system::start_with_windows(false) {
                    self.problem(format!("{e:#}"));
                }
                self.watch();
                (self.history, self.history_at) = (vec![Page::Songs], 0);
                self.say("Bassed is as good as new");
            }
        }
    }

    // ------------------------------------------------------------ playlists

    fn next_playlist_id(&self) -> u32 {
        self.lib.playlists.keys().max().map_or(1, |m| m + 1)
    }

    pub fn create_playlist(
        &mut self,
        name: &str,
        songs: Vec<SongId>,
        cover: Option<Vec<u8>>,
    ) -> u32 {
        let id = self.next_playlist_id();
        let mut playlist =
            Playlist { id, name: name.trim().into(), songs, created: now_ms(), cover: 0 };
        if let Some(jpeg) = cover {
            playlist.cover = tags::cover_key(&jpeg);
            self.store.covers().put(playlist.cover, jpeg);
        }
        self.store.put(PLAYLISTS, id, &playlist);
        self.lib.playlists.insert(id, playlist);
        self.lib.playlists_changed();
        id
    }

    pub fn change_playlist(&mut self, id: u32, change: impl FnOnce(&mut Playlist)) {
        if let Some(playlist) = self.lib.playlists.get_mut(&id) {
            change(playlist);
            self.store.put(PLAYLISTS, id, playlist);
            self.lib.playlists_changed();
        }
    }

    pub fn add_to_playlist(&mut self, id: u32, ids: &[SongId]) {
        let mut added = 0;
        self.change_playlist(id, |p| {
            for id in ids {
                if *id < EXTERNAL && !p.songs.contains(id) {
                    p.songs.push(*id);
                    added += 1;
                }
            }
        });
        let name = self.lib.playlists.get(&id).map_or("", |p| &p.name).to_owned();
        if added == 0 {
            self.say(format!("Already in “{name}”"));
        } else {
            self.say(format!("Added {} to “{name}”", count(added, "song")));
        }
    }

    pub fn pick_playlist_file(&self) {
        self.background(|| {
            let picked =
                rfd::FileDialog::new().add_filter("Playlists", &["m3u8", "m3u"]).pick_file();
            match picked {
                Some(path) => {
                    let songs = import::read_m3u(&path);
                    Msg::PlaylistFile(path, songs)
                }
                None => Msg::AddFolders(Vec::new()),
            }
        });
    }

    fn take_playlist_file(&mut self, path: &Path, songs: Result<Vec<PathBuf>>) {
        let songs = match songs {
            Ok(songs) => songs,
            Err(e) => return self.problem(format!("Couldn't read the playlist: {e:#}")),
        };
        let ids: Vec<SongId> = songs.iter().filter_map(|p| self.lib.id_of(p)).collect();
        if ids.is_empty() {
            return self.problem("None of the songs in that playlist are in your library");
        }
        let missing = songs.len() - ids.len();
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let id = self.create_playlist(&name, ids, None);
        if missing > 0 {
            self.problem(format!("{} not in your library were left out", count(missing, "song")));
        } else {
            self.say(format!("Imported “{name}”"));
        }
        self.go(Page::Playlist(id));
    }

    pub fn export_playlist(&self, id: u32) {
        let Some(playlist) = self.lib.playlists.get(&id) else { return };
        let songs: Vec<Song> =
            playlist.songs.iter().filter_map(|id| self.lib.song(*id)).cloned().collect();
        let name: String = playlist
            .name
            .chars()
            .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
            .collect();
        self.background(move || {
            let picked = rfd::FileDialog::new()
                .add_filter("Playlist", &["m3u8"])
                .set_file_name(format!("{name}.m3u8"))
                .save_file();
            let Some(path) = picked else { return Msg::AddFolders(Vec::new()) };
            match import::write_m3u(&path, &songs.iter().collect::<Vec<_>>()) {
                Ok(()) => Msg::Say("Playlist exported".into()),
                Err(e) => Msg::Problem(format!("Couldn't export the playlist: {e:#}")),
            }
        });
    }

    pub fn pick_picture(&self, purpose: PictureFor) {
        self.background(move || {
            let picked = rfd::FileDialog::new()
                .add_filter("Pictures", &["jpg", "jpeg", "png", "webp", "bmp", "gif"])
                .pick_file();
            match picked {
                Some(path) => {
                    let bytes = std::fs::read(path).map_err(anyhow::Error::from).and_then(|b| {
                        // Playlists only need the small version; songs keep the full picture.
                        let small = tags::shrink_cover(&b)?;
                        Ok(if matches!(purpose, PictureFor::Editor(_)) { b } else { small })
                    });
                    Msg::Picture(purpose, bytes)
                }
                None => Msg::AddFolders(Vec::new()),
            }
        });
    }

    fn take_picture(&mut self, purpose: PictureFor, bytes: Result<Vec<u8>>) {
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(e) => return self.problem(format!("That picture can't be used: {e:#}")),
        };
        match purpose {
            PictureFor::NewPlaylist => {
                if let Some(Dialog::NewPlaylist { cover, .. }) = &mut self.dialog {
                    *cover = Some(bytes);
                }
            }
            PictureFor::Playlist(id) => {
                let key = tags::cover_key(&bytes);
                self.store.covers().put(key, bytes);
                self.change_playlist(id, |p| p.cover = key);
            }
            PictureFor::Editor(id) => self.set_editor_cover(id, bytes),
        }
    }

    // ------------------------------------------------------------ backup

    pub fn export_data(&self) {
        let covers = self.store.covers();
        let backup = import::Backup {
            settings: self.settings.clone(),
            songs: self.lib.songs.values().cloned().collect(),
            stats: self.lib.stats.clone(),
            playlists: self
                .lib
                .playlists
                .values()
                .filter(|p| p.id != UNORGANIZED)
                .cloned()
                .collect(),
            covers: self
                .lib
                .playlists
                .values()
                .filter_map(|p| Some((p.cover, covers.get(p.cover)?)))
                .collect(),
        };
        self.background(move || {
            let name = format!("Bassed {}.bassed", chrono::Local::now().format("%Y-%m-%d"));
            let picked = rfd::FileDialog::new()
                .add_filter("Bassed data", &["bassed"])
                .set_file_name(name)
                .save_file();
            let Some(path) = picked else { return Msg::AddFolders(Vec::new()) };
            let result = serde_json::to_vec(&backup)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| Ok(std::fs::write(path, bytes)?));
            match result {
                Ok(()) => Msg::Say("App data exported".into()),
                Err(e) => Msg::Problem(format!("Couldn't export: {e:#}")),
            }
        });
    }

    // ------------------------------------------------------------ tags

    pub fn open_editor(&mut self, id: SongId) {
        let Some(song) = self.lib.song(id) else { return };
        match tags::read_fields(&song.path) {
            Ok(fields) => {
                let or_empty = |n: u32| if n == 0 { String::new() } else { n.to_string() };
                self.editor = Some(Editor {
                    song: id,
                    artists: fields.artists.join(", "),
                    album_artists: fields.album_artists.join(", "),
                    year: or_empty(fields.year.into()),
                    track: or_empty(fields.track),
                    search: (song.title.clone(), song.artists.join(" ")),
                    original: fields.clone(),
                    fields,
                    cover: CoverEdit::Keep,
                    cover_texture: None,
                    matches: None,
                    searching: false,
                    details: None,
                });
                self.go(Page::Editor(id));
            }
            Err(e) => self.problem(format!("{e:#}")),
        }
    }

    pub fn set_editor_cover(&mut self, id: SongId, bytes: Vec<u8>) {
        let Some(editor) = self.editor.as_mut().filter(|e| e.song == id) else { return };
        match crate::ui::covers::to_texture(&self.ctx, &bytes, 500) {
            Ok(texture) => {
                editor.cover_texture = Some(texture);
                editor.cover = CoverEdit::Set(bytes);
            }
            Err(e) => self.problem(format!("That picture can't be used: {e:#}")),
        }
    }

    /// Changes tags in the files. The playing song waits until it has finished.
    pub fn edit_tags(
        &mut self,
        ids: &[SongId],
        cover: CoverEdit,
        edit: impl Fn(&mut Fields) + Send + Sync + 'static,
    ) {
        let edit: Edit = Arc::new(edit);
        self.waiting_edits.extend(ids.iter().map(|id| (*id, edit.clone(), cover.clone())));
        if self.loaded && self.now.is_some_and(|now| ids.contains(&now)) {
            self.say("The song that's playing will be saved when it ends");
        }
        self.save_waiting_edits();
    }

    fn save_waiting_edits(&mut self) {
        let playing = self.now.filter(|_| self.loaded);
        let (wait, ready): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.waiting_edits).into_iter().partition(|e| Some(e.0) == playing);
        self.waiting_edits = wait;
        let jobs: Vec<_> = ready
            .into_iter()
            .filter_map(|(id, edit, cover)| {
                Some((id, self.lib.song(id)?.path.clone(), edit, cover))
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let covers = self.store.covers();
        self.background(move || {
            Msg::TagsSaved(
                jobs.into_iter()
                    .map(|(id, path, edit, cover)| {
                        let save = || -> Result<Song> {
                            let mut fields = tags::read_fields(&path)?;
                            edit(&mut fields);
                            // The audio engine may need a moment to let go of the file.
                            let mut result = tags::write(&path, &fields, &cover);
                            for _ in 0..10 {
                                if result.is_ok() {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(100));
                                result = tags::write(&path, &fields, &cover);
                            }
                            result?;
                            scan::read_song(&path, &covers)
                        };
                        (id, save())
                    })
                    .collect(),
            )
        });
    }

    fn on_tags_saved(&mut self, results: Vec<(SongId, Result<Song>)>) {
        let mut saved = 0;
        for (id, result) in results {
            match result {
                Ok(mut song) => {
                    saved += 1;
                    self.textures.forget_song(id);
                    song.id = id;
                    if let Some(old) = self.lib.song(id) {
                        song.added = old.added;
                    }
                    if id >= EXTERNAL {
                        self.lib.external.insert(id, song);
                    } else {
                        self.store.put(SONGS, id, &song);
                        self.lib.songs.insert(id, song);
                    }
                }
                Err(e) => self.problem(format!("{e:#}")),
            }
        }
        if saved > 0 {
            self.lib.refresh(&self.settings);
            self.show_media();
            self.say(format!("Saved {}", count(saved, "song")));
        }
    }

    // ------------------------------------------------------------ online

    pub fn want_artist_picture(&mut self, name: &str) {
        if self.artist_art.contains_key(name) || !self.asking.insert(name.to_owned()) {
            return;
        }
        let name = name.to_owned();
        self.background(move || {
            let picture = online::artist_picture(&name);
            Msg::ArtistPicture(name, picture)
        });
    }

    /// Other spellings of an artist's name in the library.
    pub fn same_artist(&self, name: &str) -> Vec<String> {
        let plain = |s: &str| fold(s).chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        let wanted = plain(name);
        if wanted.is_empty() {
            return Vec::new();
        }
        let artists = self.lib.artists.iter();
        artists
            .filter(|a| a.name != name && plain(&a.name) == wanted)
            .map(|a| a.name.clone())
            .collect()
    }

    // ------------------------------------------------------------ every frame

    fn receive(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Audio(audio::Event::Ended) => {
                    self.failures = 0;
                    self.next(true);
                }
                Msg::Audio(audio::Event::Failed { path, error }) => {
                    if self.now.and_then(|id| self.lib.song(id)).is_none_or(|s| s.path != path) {
                        continue;
                    }
                    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    self.problem(format!("Couldn't play “{name}”: {error}"));
                    self.listen = None;
                    self.failures += 1;
                    // Moves on, unless nothing seems to work, for example without a sound device.
                    if self.failures < 5 && self.queue.at + 1 < self.queue.ids.len() {
                        self.next(true);
                    } else {
                        self.failures = 0;
                        self.stop();
                    }
                }
                Msg::Scan(progress) => self.on_scan(progress),
                Msg::FilesChanged => {
                    // Waits for a copy or download to finish.
                    let post = self.post();
                    if !self.scan.again {
                        self.scan.again = true;
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_secs(2));
                            post.send(Msg::AddFolders(Vec::new()));
                        });
                    }
                }
                Msg::AddFolders(folders) if folders.is_empty() => {
                    if self.scan.again && !self.scan.running {
                        self.rescan(false, false);
                    }
                }
                Msg::AddFolders(folders) => self.add_folders(folders),
                Msg::Open(files) => {
                    self.set_hidden(false);
                    self.open_files(files);
                }
                Msg::Media(event) => self.on_media(event),
                Msg::Taskbar(TaskbarButton::Previous) => self.on_media(MediaControlEvent::Previous),
                Msg::Taskbar(TaskbarButton::PlayPause) => self.on_media(MediaControlEvent::Toggle),
                Msg::Taskbar(TaskbarButton::Next) => self.on_media(MediaControlEvent::Next),
                Msg::Visuals(milkdrop::Ask::PlayPause) => self.toggle_play(),
                Msg::Visuals(milkdrop::Ask::Next) => self.next(false),
                Msg::Visuals(milkdrop::Ask::Previous) => self.previous(),
                Msg::Visuals(milkdrop::Ask::Fullscreen) => {
                    self.set_mode(if self.mode == Mode::Full { Mode::Normal } else { Mode::Full });
                }
                Msg::TrayToggle => self.set_hidden(!self.hidden),
                Msg::Exit => {
                    self.quitting = true;
                    self.ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Msg::ArtistPicture(name, Ok(picture)) => {
                    let key = picture.map_or(0, |jpeg| {
                        let key = tags::cover_key(&jpeg);
                        self.store.covers().put(key, jpeg);
                        key
                    });
                    self.artist_art.insert(name, key);
                    self.store.put_meta("artist_art", &self.artist_art);
                }
                Msg::ArtistPicture(name, Err(e)) => log::info!("No picture of {name}: {e:#}"),
                Msg::Matches(id, result) => {
                    if let Some(editor) = self.editor.as_mut().filter(|e| e.song == id) {
                        editor.searching = false;
                        editor.matches = Some(result.map_err(|e| format!("{e:#}")));
                    }
                }
                Msg::Details(id, result) => {
                    let Some(editor) = self.editor.as_mut().filter(|e| e.song == id) else {
                        continue;
                    };
                    editor.searching = false;
                    match result {
                        Ok((found, cover)) => editor.details = Some((found, cover, [true; 6])),
                        Err(e) => self.problem(format!("{e:#}")),
                    }
                }
                Msg::TagsSaved(results) => self.on_tags_saved(results),
                Msg::Picture(purpose, bytes) => self.take_picture(purpose, bytes),
                Msg::Imported(Ok(old), first) => self.take_import(old, first),
                Msg::Imported(Err(e), _) => self.problem(format!("Couldn't import: {e:#}")),
                Msg::PlaylistFile(path, songs) => self.take_playlist_file(&path, songs),
                Msg::Say(text) => self.say(text),
                Msg::Problem(text) => self.problem(text),
            }
        }
    }

    fn on_media(&mut self, event: MediaControlEvent) {
        use souvlaki::SeekDirection::Forward;
        if let Some(cone) = self.video_first() {
            match event {
                MediaControlEvent::Play if !cone.playing() => cone.toggle_play(),
                MediaControlEvent::Pause | MediaControlEvent::Stop => cone.pause(),
                MediaControlEvent::Toggle => cone.toggle_play(),
                MediaControlEvent::Next => cone.skip(1),
                MediaControlEvent::Previous => cone.skip(-1),
                _ => {}
            }
            return;
        }
        match event {
            MediaControlEvent::Play if !self.playing => self.toggle_play(),
            MediaControlEvent::Pause | MediaControlEvent::Stop if self.playing => {
                self.toggle_play()
            }
            MediaControlEvent::Toggle => self.toggle_play(),
            MediaControlEvent::Next => self.next(false),
            MediaControlEvent::Previous => self.previous(),
            MediaControlEvent::SetPosition(MediaPosition(at)) => self.seek(at.as_secs_f64()),
            MediaControlEvent::Seek(way) | MediaControlEvent::SeekBy(way, _) => {
                self.seek(self.position() + if matches!(way, Forward) { 10.0 } else { -10.0 });
            }
            _ => {}
        }
    }

    pub fn save_settings(&mut self) {
        if self.settings != self.saved_settings {
            self.saved_settings = self.settings.clone();
            self.store.put_meta("settings", &self.settings);
        }
    }

    /// Runs before every frame, and while the window is hidden.
    pub fn tick(&mut self) {
        self.receive();
        self.tick_cone();
        if let Some(omega) = &mut self.omega {
            omega.receive(&self.ctx);
        }
        if self.refresh_after.is_some_and(|at| at <= Instant::now()) {
            self.refresh_after = None;
            self.lib.refresh(&self.settings);
        }
        if system::TASKBAR_CREATED.swap(false, Relaxed)
            && let Some(taskbar) = &self.taskbar
        {
            let video = self.cone_shown.as_ref().is_some_and(|v| v.1);
            taskbar.update(self.playing || video, true);
        }
        if let Some(visuals) = &self.visuals {
            let song = self.now.and_then(|id| self.lib.song(id));
            let line = song.map(|s| format!("{} – {}", s.title, s.artist_line()));
            visuals.set_song(line.unwrap_or_default());
        }
        let video = self.cone.as_ref().is_some_and(|c| c.playing());
        let watching = video && self.cone.as_ref().is_some_and(Cone::has_video);
        let awake = watching || (self.playing && self.settings.keep_awake);
        if awake != self.awake {
            self.awake = awake;
            system::keep_awake(awake);
        }
        if self.last_battery_check.is_none_or(|t| t.elapsed().as_secs() > 30) {
            self.last_battery_check = Some(Instant::now());
            self.on_battery = system::on_battery();
        }
        self.toasts.retain(|t| t.until > Instant::now());
        if self.last_save.elapsed().as_secs() >= 1 {
            self.last_save = Instant::now();
            self.save_settings();
        }
        if self.playing && self.last_position_save.elapsed().as_secs() >= 10 {
            self.save_position();
        }
        let wait = match (self.playing || video, self.hidden) {
            (true, false) => 200,
            (true, true) => 5000,
            _ if self.settings != self.saved_settings || !self.toasts.is_empty() => 1000,
            _ => return,
        };
        self.ctx.request_repaint_after(Duration::from_millis(wait));
    }

    pub fn shut_down(&mut self) {
        self.stop_scan.store(true, Relaxed);
        self.remember_window();
        if let Some(cone) = &mut self.cone {
            cone.save();
        }
        if let Some(omega) = &self.omega {
            omega.cancel();
        }
        self.save_session();
        self.finish_listen();
        self.engine.stop();
        self.loaded = false;
        self.save_settings();
        for (id, edit, cover) in std::mem::take(&mut self.waiting_edits) {
            let Some(path) = self.lib.song(id).map(|s| s.path.clone()) else { continue };
            for _ in 0..10 {
                let result = tags::read_fields(&path).and_then(|mut fields| {
                    edit(&mut fields);
                    tags::write(&path, &fields, &cover)
                });
                match result {
                    Ok(()) => break,
                    Err(e) => log::warn!("Saving tags on exit: {e:#}"),
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.store.flush();
        let _ = std::fs::remove_file(self.dir.join("now-playing.jpg"));
    }
}
