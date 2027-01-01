//! MilkDrop 3 rebuilt in Rust, as a part of Bassed: visuals for whatever Windows is playing.
//!
//! Everything here runs on one thread with a window of its own. Bassed shows the picture itself while
//! that window is hidden; popped out, the window draws straight to the screen.

mod audio;
mod edit;
mod eel;
mod image;
mod milkpanel;
pub mod panel;
mod pattern;
mod player;
mod playlist;
mod preset;
mod render;
mod shader;

use audio::{Capture, Sound};
use edit::Doc;
use eframe::egui::{self, ColorImage, TextureHandle, TextureId, TextureOptions, Vec2};
use panel::Panel;
use pattern::Pattern;
use player::Player;
use preset::{Frame, Image, Loader, Scene};
use render::{GpuScene, Renderer};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::WindowsProgramming::WritePrivateProfileStringW;
pub use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

type Res<T> = Result<T, String>;

/// Rows of the controls that are for the music. Not real keys, those reach Bassed by themselves.
pub const PLAY: VIRTUAL_KEY = VIRTUAL_KEY(0x101);
pub const NEXT_SONG: VIRTUAL_KEY = VIRTUAL_KEY(0x102);
pub const PREVIOUS_SONG: VIRTUAL_KEY = VIRTUAL_KEY(0x103);

/// What the visuals want Bassed to do.
pub enum Ask {
    PlayPause,
    Next,
    Previous,
    Fullscreen,
}

#[derive(Clone, Default, PartialEq)]
pub struct Status {
    /// The frame rate and the effect's name, as far as they are switched on.
    pub info: String,
    /// Keys whose row in the controls is switched on.
    pub on: Vec<VIRTUAL_KEY>,
    /// The controls are open.
    pub controls: bool,
    pub popped: bool,
    /// Why there is no picture and won't be one.
    pub problem: Option<String>,
}

#[derive(Default)]
struct Shared {
    /// The size Bassed shows the picture at, while it does.
    want: Option<(u32, u32)>,
    /// The next one is drawn once Bassed took this, so the screen sets the pace.
    picture: Option<ColorImage>,
    keys: Vec<VIRTUAL_KEY>,
    song: String,
    status: Status,
}

/// Bassed's end of the visuals.
pub struct Visuals {
    shared: Arc<Mutex<Shared>>,
    thread: std::thread::Thread,
    texture: Option<TextureHandle>,
    shown: bool,
}

/// shortcut: every picture travels through main memory, so 4K is drawn at 1440p and enlarged. Sharing
/// textures between Direct3D and OpenGL would avoid that, if someone sees the difference.
const MOST_PIXELS: f32 = 2560.0 * 1440.0;

fn picture_size(size: Vec2) -> (u32, u32) {
    let k = (MOST_PIXELS / (size.x * size.y).max(1.0)).sqrt().min(1.0);
    ((size.x * k).round().max(16.0) as u32, (size.y * k).round().max(16.0) as u32)
}

impl Visuals {
    /// `window` is Bassed's, or 0.
    pub fn start(ctx: egui::Context, window: isize, ask: impl Fn(Ask) + Send + 'static) -> Self {
        let shared = Arc::<Mutex<Shared>>::default();
        let theirs = shared.clone();
        let run = move || {
            let link = Link { shared: theirs.clone(), ctx: ctx.clone(), window, ask: Box::new(ask) };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(link)));
            let problem = match result {
                Ok(Ok(())) => "MilkDrop stopped.".into(),
                Ok(Err(e)) => e,
                Err(_) => "MilkDrop crashed. The log file says more.".into(),
            };
            log::error!("milkdrop: {problem}");
            theirs.lock().unwrap().status = Status { problem: Some(problem), ..Default::default() };
            ctx.request_repaint();
        };
        let thread = std::thread::spawn(run).thread().clone();
        Visuals { shared, thread, texture: None, shown: false }
    }

    /// The newest picture, for an area of `size` pixels. Call in every frame that shows it.
    pub fn picture(&mut self, ctx: &egui::Context, size: Vec2) -> Option<TextureId> {
        self.shown = true;
        let mut s = self.shared.lock().unwrap();
        if s.status.popped || s.status.problem.is_some() {
            self.texture = None;
            return None;
        }
        s.want = Some(picture_size(size));
        let new = s.picture.take();
        drop(s);
        self.thread.unpark();
        // Drawing without waiting for the next picture lets both threads use the whole frame.
        ctx.request_repaint();
        if let Some(image) = new {
            match &mut self.texture {
                Some(t) => t.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("milkdrop", image, TextureOptions::LINEAR)),
            }
        }
        self.texture.as_ref().map(TextureHandle::id)
    }

    /// Lets the visuals rest if nothing showed them in this frame.
    pub fn end_frame(&mut self) {
        if !std::mem::take(&mut self.shown) {
            let mut s = self.shared.lock().unwrap();
            (s.want, s.picture) = (None, None);
        }
    }

    pub fn press(&self, key: VIRTUAL_KEY) {
        self.shared.lock().unwrap().keys.push(key);
        self.thread.unpark();
    }

    pub fn status(&self) -> Status {
        self.shared.lock().unwrap().status.clone()
    }

    /// The line about the music in the popped out window.
    pub fn set_song(&self, song: String) {
        self.shared.lock().unwrap().song = song;
    }
}

/// The visuals' end.
struct Link {
    shared: Arc<Mutex<Shared>>,
    ctx: egui::Context,
    window: isize,
    ask: Box<dyn Fn(Ask)>,
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap()
    }
}

/// Random number in 0..1 (xorshift64).
pub fn frand() -> f32 {
    thread_local!(static SEED: Cell<u64> = Cell::new({
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        t.as_nanos() as u64 | 1
    }));
    SEED.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x >> 40) as f32 / (1u64 << 24) as f32
    })
}

/// Values from settings.ini, which is shared with the original program, and where that file is.
struct Settings(HashMap<String, String>, PathBuf);

impl Settings {
    fn read(path: &Path) -> Self {
        let text = std::fs::read(path).unwrap_or_default();
        let text = playlist::decode(text);
        let mut section = String::new();
        let mut map = HashMap::new();
        for line in text.lines().map(str::trim) {
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = s.to_ascii_lowercase();
            } else if let Some((k, v)) = line.split_once('=') {
                // Windows uses the first of two equal keys.
                map.entry(format!("{section}.{}", k.trim().to_ascii_lowercase())).or_insert(v.trim().to_string());
            }
        }
        Settings(map, path.to_path_buf())
    }
    /// Changes one line of the file.
    /// shortcut: Windows stores the text in the system's code page, so a path with letters outside
    /// it is not found at the next start; needs our own writer if someone runs into that.
    fn write(&mut self, section: &str, key: &str, value: &str) -> Res<()> {
        let [s, k, v] = [section, key, value].map(HSTRING::from);
        unsafe { WritePrivateProfileStringW(&s, &k, &v, &HSTRING::from(self.1.as_path())) }
            .map_err(|e| format!("Could not write settings.ini: {}", e.message()))?;
        self.0.insert(format!("{section}.{}", key.to_ascii_lowercase()), value.into());
        Ok(())
    }
    fn num(&self, key: &str, default: f64) -> f64 {
        self.0.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
    fn on(&self, key: &str) -> bool {
        self.num(key, 0.0) != 0.0
    }
    fn transition(&self, r: &Renderer) -> Pattern {
        let on: Vec<_> =
            pattern::NAMES.into_iter().filter(|n| self.on(&format!("transitions.{n}"))).collect();
        let name = on.get((frand() * on.len() as f32) as usize).unwrap_or(&"zoom");
        let aspect = frame_at(0.0, r).aspect();
        Pattern::new(name, std::array::from_fn(|_| frand()), frand() < 0.5, aspect)
    }
}

fn frame_at(time: f64, r: &Renderer) -> Frame {
    Frame { time, fps: 60.0, frame: (time * 60.0).round(), progress: 0.0, w: r.w, h: r.h }
}

/// The folder holding `Milkdrop3`, searched upwards from the program and the current folder.
fn find_root() -> Res<PathBuf> {
    let starts = [std::env::current_exe(), std::env::current_dir()];
    starts
        .iter()
        .flatten()
        .flat_map(|p| p.ancestors())
        .flat_map(|p| [p.to_path_buf(), p.join("MilkDrop 3.28")])
        .find(|p| p.join("Milkdrop3/data/include.fx").is_file())
        .ok_or("MilkDrop's presets are missing. Put the folder \"MilkDrop 3.28\" next to Bassed.".into())
}

/// `filter` as in `playlist::wanted`.
fn list_presets(root: &Path, filter: i32) -> Res<Vec<PathBuf>> {
    let dir = root.join("Milkdrop3/presets");
    let mut v = playlist::scan(&dir, filter, false).map_err(|e| format!("{}: {e}", dir.display()))?;
    v.sort_by_key(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
    if v.is_empty() { Err(format!("No presets in {}", dir.display())) } else { Ok(v) }
}

struct Job {
    id: u64,
    path: PathBuf,
    /// The edited text of the playing effect, to recompile it; otherwise the file is loaded.
    edited: Option<Vec<u8>>,
    frame: Frame,
    sound: Sound,
}

struct Loaded {
    id: u64,
    path: PathBuf,
    edited: bool,
    scene: Res<(Scene, Vec<u8>)>,
    images: Vec<(String, Image)>,
}

fn init_com(mode: COINIT) {
    unsafe {
        let _ = CoInitializeEx(None, mode);
    }
}

/// Parsing and shader compilation can take a second, so they happen off the render thread.
fn spawn_loader(mut loader: Loader) -> (Sender<Job>, Receiver<Loaded>) {
    let (job_tx, job_rx) = channel::<Job>();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        init_com(COINIT_MULTITHREADED);
        while let Ok(job) = job_rx.recv() {
            // Only the newest job of each kind still matters.
            let mut jobs = vec![job];
            while let Ok(newer) = job_rx.try_recv() {
                jobs.retain(|j| j.edited.is_some() != newer.edited.is_some());
                jobs.push(newer);
            }
            for Job { id, path, edited, frame, sound } in jobs {
                let is_edit = edited.is_some();
                if !is_edit {
                    loader.new_picks();
                }
                let bytes = edited.map_or_else(|| preset::read(&path), Ok);
                let scene = bytes.map(|b| (loader.parse(&path, &b, &frame, &sound), b));
                let images = loader.take_images();
                if tx.send(Loaded { id, path, edited: is_edit, scene, images }).is_err() {
                    return;
                }
            }
        }
    });
    (job_tx, rx)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Back into Bassed.
            WM_CLOSE => {
                let _ = PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_P.0 as usize), LPARAM(0));
                return LRESULT(0);
            }
            // Only arrives while Windows runs its own loop, such as during a move or resize.
            // An error here shows up again in the main loop's next frame.
            WM_TIMER => _ = with_show(|s| s.frame()),
            _ => {}
        }
        if panel::message(hwnd, msg, wp, lp) {
            return LRESULT(1);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// Clipping children keeps Direct3D from drawing over the controls.
const WINDOWED: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0 | WS_CLIPCHILDREN.0);
const BORDERLESS: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_VISIBLE.0 | WS_CLIPCHILDREN.0);

/// The window starts hidden.
fn create_window(w: i32, h: i32, ex: WINDOW_EX_STYLE) -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("bassed-milkdrop"),
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            ex,
            class.lpszClassName,
            w!("MilkDrop 3"),
            WINDOWED & !WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right as u32, r.bottom as u32)
}

/// Borderless fullscreen on the window's current monitor; `saved` restores the old placement.
fn toggle_fullscreen(hwnd: HWND, saved: &mut Option<WINDOWPLACEMENT>) {
    unsafe {
        if let Some(p) = saved.take() {
            SetWindowLongPtrW(hwnd, GWL_STYLE, WINDOWED.0 as isize);
            let _ = SetWindowPlacement(hwnd, &p);
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        } else {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if GetWindowPlacement(hwnd, &mut p).is_err() || !GetMonitorInfoW(monitor, &mut m).as_bool() {
                return;
            }
            *saved = Some(p);
            let r = m.rcMonitor;
            SetWindowLongPtrW(hwnd, GWL_STYLE, BORDERLESS.0 as isize);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_FRAMECHANGED);
        }
    }
}

/// Everything tied to one graphics device. Rebuilt from scratch when the device is lost.
struct Stage {
    r: Renderer,
    scenes: Vec<GpuScene>,
    jobs: Sender<Job>,
    loaded: Receiver<Loaded>,
}

impl Stage {
    fn new(hwnd: HWND, data: &Path) -> Res<Self> {
        let (w, h) = client_size(hwnd);
        let r = Renderer::new(hwnd, w.max(16), h.max(16), true, &data.join("data"))?;
        let mut loader = Loader::new(data.to_path_buf())?;
        let idle = loader.idle(&frame_at(0.0, &r), &Sound::default());
        let scenes = vec![r.upload(idle).map_err(|e| e.to_string())?];
        let (jobs, loaded) = spawn_loader(loader);
        Ok(Stage { r, scenes, jobs, loaded })
    }
}

/// Moves the window to the middle of a screen, counted from 1. A missing screen changes nothing.
fn move_to_screen(hwnd: HWND, number: usize) {
    extern "system" fn collect(_: HMONITOR, _: HDC, r: *mut RECT, list: LPARAM) -> windows::core::BOOL {
        unsafe { (*(list.0 as *mut Vec<RECT>)).push(*r) };
        true.into()
    }
    let mut screens: Vec<RECT> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut screens as isize));
        let mut w = RECT::default();
        if let Some(s) = screens.get(number.wrapping_sub(1)).filter(|_| GetWindowRect(hwnd, &mut w).is_ok()) {
            let x = (s.left + s.right - (w.right - w.left)) / 2;
            let y = (s.top + s.bottom - (w.bottom - w.top)) / 2;
            let _ = SetWindowPos(hwnd, None, x, y.max(s.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER);
        }
    }
}

/// How long since the last change a loud beat must wait before it may change the effect.
fn hard_cut(mode: i32, [bass, _, treble]: [f32; 3]) -> Option<f64> {
    match mode {
        1 | 6 if bass > 1.5 => Some(0.2),
        2 if treble > 2.9 => Some(0.5),
        3 if treble > 2.9 => Some(1.0),
        4 if treble > 8.0 => Some(0.0),
        4 if treble > 2.9 => Some(3.0),
        5 if treble > 2.9 => Some(5.0),
        _ => None,
    }
}

/// Writes a copy first, so a full disk or a crash cannot leave half a file.
fn replace_file(path: &Path, bytes: &[u8]) -> Res<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let done = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("Could not write {}: {e}", path.display())
    })
}

pub enum Saved {
    Overwrite,
    /// A new file with the date and time in its name.
    NewCopy,
}

/// Everything one frame or one key press needs.
struct Show {
    link: Link,
    hwnd: HWND,
    /// The window is showing. Otherwise Bassed shows the picture, if it wants one.
    popped: bool,
    root: PathBuf,
    data: PathBuf,
    settings: Settings,
    files: Vec<PathBuf>,
    player: Player,
    stage: Stage,
    /// Only while there is a picture to draw.
    audio: Option<Capture>,
    sound: Sound,
    panel: Panel,
    /// `Status::info`, and when it was made.
    info: String,
    info_at: Option<Instant>,
    name: String,
    t0: Instant,
    last: f64,
    fps: f64,
    frame: f64,
    transition: Option<(Pattern, f64, f64)>,
    started: f64,
    switch_at: f64,
    /// Loudness that triggers a hard cut; decays towards the configured one.
    threshold: f64,
    failures: u32,
    fullscreen: Option<WINDOWPLACEMENT>,
    topmost: bool,
    /// F7 was used, so fullscreen no longer decides about `topmost`.
    pinned: bool,
    show_name: bool,
    show_fps: bool,
    /// The playing preset's file and its text, with MilkPanel's changes.
    path: PathBuf,
    doc: Option<Doc>,
    /// The text and `unsaved` before the shader changes that are still being compiled.
    undo: Option<(Doc, bool)>,
    unsaved: bool,
    /// Goes up whenever `doc` changes, so that MilkPanel knows when to refresh.
    edits: u64,
    /// Number of the newest shader change; answers to older ones are ignored.
    shader: u64,
    /// Something MilkPanel should tell the user.
    message: Option<String>,
    cursor: POINT,
    moved: Instant,
    cursor_shown: bool,
}

thread_local! {
    /// Lives here so that the window procedure can draw while Windows runs its own message loop.
    static SHOW: RefCell<Option<Show>> = const { RefCell::new(None) };
}

/// Runs `f` on the show. `None` if it is not there or already in use further up the stack.
fn with_show<T>(f: impl FnOnce(&mut Show) -> T) -> Option<T> {
    SHOW.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Show {
    fn set(&self, key: &str, default: f64) -> f64 {
        self.settings.num(&format!("settings.{key}"), default)
    }

    fn is_set(&self, key: &str) -> bool {
        self.set(key, 0.0) != 0.0
    }

    fn toggle_fullscreen(&mut self) {
        toggle_fullscreen(self.hwnd, &mut self.fullscreen);
        if !self.pinned {
            self.default_topmost();
        }
    }

    fn set_topmost(&mut self, on: bool) {
        self.topmost = on;
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// What the settings ask for: always, never, or only in fullscreen.
    fn default_topmost(&mut self) {
        let auto = self.fullscreen.is_some() && !self.is_set("disablealwaysontop");
        self.set_topmost(self.is_set("alwaysontop") || auto);
    }

    /// Starts the program or file chosen in the settings.
    fn launch(&self) {
        let get = |k: &str| self.settings.0.get(k).map_or("", String::as_str);
        let path = get("settings.launchfilepath");
        if !path.is_empty() {
            // Files inside the MilkDrop folder are stored relative to it.
            let full = self.root.join(path);
            let path = if full.exists() { HSTRING::from(full.as_path()) } else { HSTRING::from(path) };
            let args = HSTRING::from(get("settings.launchfileparam"));
            unsafe { ShellExecuteW(None, w!("open"), &path, &args, None, SW_SHOWNORMAL) };
        }
    }

    /// Takes over the changed settings that are not looked up each time. The others keep what the
    /// user chose with the keyboard.
    fn apply_settings(&mut self, changed: impl Fn(&str) -> bool) {
        if changed("SequentialPresetOrder") {
            self.player.sequential = self.is_set("sequentialpresetorder");
        }
        if changed("ShowPresetName") {
            self.show_name = self.is_set("showpresetname");
        }
        if changed("ShowFPS") {
            self.show_fps = self.is_set("showfps");
        }
        if changed("AlwaysOnTop") || changed("DisableAlwaysOnTop") {
            self.pinned = false;
            self.default_topmost();
        }
        self.player.no_repeat = self.is_set("norepeatpreset");
        self.title();
    }

    /// A value of the playing preset; names with `*` live in its shader.
    fn value(&self, key: &str) -> Option<f64> {
        let doc = self.doc.as_ref()?;
        Some(match key {
            "*bright" => doc.brightness(),
            "*red" => doc.rgb()[0],
            "*green" => doc.rgb()[1],
            "*blue" => doc.rgb()[2],
            _ => doc.get(key).unwrap_or_else(|| preset::default(key)),
        })
    }

    fn set_value(&mut self, key: &str, v: f64) {
        let colour = ["*red", "*green", "*blue"].iter().position(|k| *k == key);
        if key == "*bright" {
            return self.edit_shader(|d| d.set_brightness(v));
        } else if let Some(i) = colour {
            return self.edit_shader(|d| {
                let mut rgb = d.rgb();
                rgb[i] = v;
                d.set_rgb(rgb);
            });
        }
        let Some(doc) = &mut self.doc else { return };
        doc.set(key, &if key.starts_with(['b', 'n']) { format!("{v:.0}") } else { format!("{v:.4}") });
        self.unsaved = true;
        self.tune();
    }

    /// Makes the picture follow the plain values in `doc`.
    fn tune(&mut self) {
        self.edits += 1;
        if let (Some(doc), Some(g)) = (&self.doc, self.stage.scenes.last_mut()) {
            g.scene.presets.iter_mut().zip(doc.kvs()).for_each(|(p, kv)| p.tune(&kv));
        }
    }

    /// Changes the shader text and has it compiled; `receive` puts the result on screen.
    fn edit_shader(&mut self, f: impl FnOnce(&mut Doc)) {
        let Some(doc) = &mut self.doc else { return };
        let before = doc.clone();
        f(doc);
        self.undo.get_or_insert((before, self.unsaved));
        self.unsaved = true;
        self.edits += 1;
        self.shader += 1;
        let (r, sound) = (&self.stage.r, self.sound.clone());
        let frame = Frame { time: self.last, fps: self.fps, frame: self.frame, progress: 0.0, w: r.w, h: r.h };
        let job = Job { id: self.shader, path: self.path.clone(), edited: Some(doc.bytes()), frame, sound };
        // If the loader is gone, the next change of effect reports it.
        let _ = self.stage.jobs.send(job);
    }

    fn save_preset(&mut self, how: Saved) -> Res<String> {
        let doc = self.doc.as_ref().ok_or("No preset is playing yet.")?;
        let mut path = self.path.clone();
        if let Saved::NewCopy = how {
            let t = unsafe { GetLocalTime() };
            let (d, c) = ([t.wYear, t.wMonth, t.wDay], [t.wHour, t.wMinute, t.wSecond]);
            let stamp: String = d.iter().chain(&c).map(|n| format!("{n:02}")).collect();
            let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
            path.set_file_name(format!("{}_{stamp}.{}", part(path.file_stem()), part(path.extension())));
        }
        replace_file(&path, &doc.bytes())?;
        self.unsaved = false;
        if let Some((_, unsaved)) = &mut self.undo {
            *unsaved = true; // The file now has the change that may still be undone.
        }
        self.edits += 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Saved::NewCopy = how {
            self.add_file(path);
        }
        Ok(format!("Saved {name}"))
    }

    /// The file's place in the list, which it joins if it is new.
    fn add_file(&mut self, path: PathBuf) -> usize {
        find_or_add(&mut self.files, path, || self.player.grow())
    }

    fn play_file(&mut self, path: &Path) -> Res<()> {
        if !path.is_file() {
            return Err(format!("Not found: {}", path.display()));
        }
        let i = self.add_file(path.to_path_buf());
        self.player.jump(i, self.set("blendtimeuser", 1.7));
        Ok(())
    }

    fn play_list(&mut self, files: Vec<PathBuf>) {
        self.files = files;
        self.player.start(self.files.len(), self.player.sequential.then_some(0));
    }

    fn play_all(&mut self) -> Res<()> {
        self.play_list(list_presets(&self.root, self.set("filtermilkfiles", 1.0) as i32)?);
        Ok(())
    }

    fn title(&self) {
        let lock = if self.player.locked { " [looping]" } else { "" };
        let order = if self.player.sequential { " [in order]" } else { "" };
        let title = HSTRING::from(format!("{}{lock}{order} - MilkDrop 3", self.name));
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &title);
        }
    }

    /// Moves the picture into its own window, or back into Bassed.
    fn pop(&mut self, out: bool) {
        unsafe {
            if out {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
                self.popped = true;
                if self.is_set("fullscreen") {
                    self.toggle_fullscreen();
                }
            } else {
                if self.fullscreen.is_some() {
                    self.toggle_fullscreen();
                }
                if !self.cursor_shown {
                    self.cursor_shown = true;
                    ShowCursor(true);
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.popped = false;
            }
        }
    }

    /// Handles a key press. Returns false for keys that do nothing here.
    fn key(&mut self, key: VIRTUAL_KEY) -> bool {
        let blend = self.set("blendtimeuser", 1.7);
        self.info_at = None;
        // The same as in Bassed's own window, which handles these itself.
        let ctrl = self.popped && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let key = match key {
            VK_SPACE if ctrl => PLAY,
            VK_RIGHT if ctrl => NEXT_SONG,
            VK_LEFT if ctrl => PREVIOUS_SONG,
            _ => key,
        };
        match key {
            PLAY => (self.link.ask)(Ask::PlayPause),
            NEXT_SONG => (self.link.ask)(Ask::Next),
            PREVIOUS_SONG => (self.link.ask)(Ask::Previous),
            VK_P => self.pop(!self.popped),
            // The rest of the window's own keys mean nothing while it is hidden.
            VK_F if !self.popped => (self.link.ask)(Ask::Fullscreen),
            VK_RETURN | VK_F7 | VK_ESCAPE if !self.popped => return false,
            VK_SPACE | VK_RIGHT => self.player.next(blend),
            VK_H => self.player.next(0.0),
            VK_BACK => self.player.back(blend),
            VK_L | VK_OEM_3 => self.player.toggle_lock(),
            VK_R => self.player.sequential = !self.player.sequential,
            VK_C => self.panel.open = !self.panel.open,
            // Alt+Enter; the only one that still works when fullscreen is protected.
            VK_RETURN => self.toggle_fullscreen(),
            VK_F if !self.is_set("protectfullscreen") => self.toggle_fullscreen(),
            VK_F4 => self.show_name = !self.show_name,
            VK_F5 => self.show_fps = !self.show_fps,
            VK_F7 => {
                self.pinned = true;
                self.set_topmost(!self.topmost);
            }
            VK_T if self.is_set("launchfilekey") => self.launch(),
            VK_ESCAPE if self.fullscreen.is_none() => self.pop(false),
            VK_ESCAPE if !self.is_set("protectfullscreen") && !self.is_set("disableesctoexitfs") => {
                self.toggle_fullscreen()
            }
            _ => return false,
        }
        self.title();
        true
    }

    /// Tells Bassed what changed. Call often.
    fn report(&mut self) {
        // The frame rate changes all the time; twice a second is readable.
        if self.info_at.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            self.info_at = Some(Instant::now());
            let fps = if self.show_fps { format!("{:.0} fps   ", self.fps) } else { String::new() };
            self.info = fps + if self.show_name { &self.name } else { "" };
        }
        let status = Status {
            info: self.info.clone(),
            on: self.switched_on(),
            controls: self.panel.open,
            popped: self.popped,
            problem: None,
        };
        let mut s = self.link.lock();
        if s.status != status {
            s.status = status;
            drop(s);
            self.link.ctx.request_repaint();
        }
    }

    fn switched_on(&self) -> Vec<VIRTUAL_KEY> {
        let all = [
            (VK_L, self.player.locked),
            (VK_R, self.player.sequential),
            (VK_F, self.fullscreen.is_some()),
            (VK_F7, self.topmost),
            (VK_M, milkpanel::is_open()),
            (VK_F4, self.show_name),
            (VK_F5, self.show_fps),
        ];
        all.into_iter().filter(|(_, on)| *on).map(|(key, _)| key).collect()
    }

    fn update_panel(&mut self, size: (u32, u32)) {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_ok() && p != self.cursor {
            (self.cursor, self.moved) = (p, Instant::now());
        }
        let active = self.moved.elapsed() < Duration::from_secs(3);
        if self.cursor_shown != (active || self.fullscreen.is_none() || self.is_set("showmouse")) {
            self.cursor_shown = !self.cursor_shown;
            unsafe { ShowCursor(self.cursor_shown) };
        }
        self.panel.update(size, self.cursor, active, &self.switched_on());
        let song = if active || self.panel.open { self.link.lock().song.clone() } else { String::new() };
        self.panel.info(size, [&self.info, &song]);
    }

    /// Draws one frame. Returns whether anyone could see it.
    fn frame(&mut self) -> Res<bool> {
        let err = |e: windows::core::Error| e.to_string();
        let size = if self.popped {
            client_size(self.hwnd)
        } else {
            let s = self.link.lock();
            s.want.filter(|_| s.picture.is_none()).unwrap_or_default()
        };
        if size.0 < 16 || size.1 < 16 {
            return Ok(false); // Minimised, or not wanted now.
        }
        if size != (self.stage.r.w, self.stage.r.h) {
            self.stage.r.resize(size.0, size.1).map_err(err)?;
        }
        if self.popped {
            self.update_panel(size);
        }

        let now = self.t0.elapsed().as_secs_f64();
        let dt = (now - self.last).clamp(0.0001, 1.0);
        self.last = now;
        self.fps += (1.0 / dt - self.fps) * 0.05;
        self.frame += 1.0;
        self.sound.update(self.audio.get_or_insert_with(Capture::start).read(), self.fps as f32);
        let progress = ((now - self.started) / (self.switch_at - self.started)).clamp(0.0, 1.0);
        let f = Frame { time: now, fps: self.fps, frame: self.frame, progress, w: size.0, h: size.1 };

        self.change_effect(now);
        if let Some((id, index)) = self.player.request() {
            let job = Job { id, path: self.files[index].clone(), edited: None, frame: f, sound: self.sound.clone() };
            self.stage.jobs.send(job).map_err(|_| "loader stopped")?;
        }
        while let Ok(l) = self.stage.loaded.try_recv() {
            self.receive(l, now)?;
        }

        let Stage { r, scenes, .. } = &mut self.stage;
        if self.transition.as_ref().is_some_and(|(_, at, len)| now >= at + len) {
            scenes.drain(..scenes.len() - 1);
            self.transition = None;
        }
        let t = self.transition.as_ref().map(|(p, at, len)| {
            let x = ((now - at) / len) as f32;
            (p, 0.5 - 0.5 * (x * std::f32::consts::PI).cos())
        });
        r.render(scenes, t, &f, &self.sound).map_err(err)?;
        if self.popped {
            return r.present().map_err(err);
        }
        let picture = r.capture().map_err(err)?;
        let mut s = self.link.lock();
        // Bassed may have moved on to something else meanwhile.
        s.picture = s.want.is_some().then_some(picture);
        Ok(true)
    }

    /// Starts a change when a loud beat or the timer asks for one.
    fn change_effect(&mut self, now: f64) {
        // Someone is working on this one.
        if self.unsaved && milkpanel::is_open() {
            return;
        }
        let cut = hard_cut(self.set("autohardcutmode", 0.0) as i32, self.sound.imm_rel);
        if cut.is_some_and(|gap| now - self.started >= gap) {
            self.player.auto(0.0);
        }
        let base = self.set("hardcutloudnessthresh", 2.5);
        if self.transition.is_none() {
            let loud = self.sound.imm_rel.iter().sum::<f32>() as f64;
            if self.set("hardcutsdisabled", 1.0) == 0.0 && loud > self.threshold * 3.0 {
                if self.player.auto(0.0) {
                    self.threshold *= 2.0;
                }
            } else if now > self.switch_at {
                self.player.auto(self.set("blendtimeauto", 2.7));
            }
        }
        let decay = (-1.3863 / (self.set("hardcuthalflife", 60.0) * self.fps)).exp();
        self.threshold = (self.threshold - base) * decay + base;
    }

    /// Puts a loaded effect on screen, or asks for another one if it did not load.
    fn receive(&mut self, l: Loaded, now: f64) -> Res<()> {
        let err = |e: windows::core::Error| e.to_string();
        let Stage { r, scenes, .. } = &mut self.stage;
        r.add_images(l.images).map_err(err)?;
        if l.edited {
            if let (true, Ok((new, _)), Some(g)) = (l.id == self.shader, l.scene, scenes.last_mut()) {
                if new.log.iter().any(|e| e.contains("comp shader:")) {
                    if let Some((doc, unsaved)) = self.undo.take() {
                        (self.doc, self.unsaved) = (Some(doc), unsaved);
                    }
                    self.message = Some("This preset's shader does not work with that change, so it was undone.".into());
                    self.tune();
                } else {
                    r.swap_comp(g, new).map_err(err)?;
                    self.undo = None;
                }
            }
            return Ok(());
        }
        if !self.player.expects(l.id) {
            return Ok(());
        }
        let uploaded = l.scene.and_then(|(mut s, bytes)| {
            s.log.iter().for_each(|e| log::debug!("{}: {e}", s.name));
            s.presets.iter_mut().for_each(|p| p.start = now);
            Ok((r.upload(s).map_err(err)?, bytes))
        });
        match uploaded {
            Ok((g, bytes)) => {
                (self.doc, self.undo, self.path) = (Some(Doc::new(&bytes)), None, l.path);
                self.unsaved = false;
                self.edits += 1;
                self.shader += 1;
                self.failures = 0;
                self.name = g.scene.name.clone();
                let blend = self.player.arrived();
                if blend > 0.0 {
                    scenes.drain(..scenes.len() - 1);
                    self.transition = Some((self.settings.transition(r), now, blend));
                } else {
                    scenes.clear();
                    self.transition = None;
                }
                scenes.push(g);
                let hold = self.set("timebetweenpresets", 16.0)
                    + self.set("timebetweenpresetsrand", 10.0) * frand() as f64;
                (self.started, self.switch_at) = (now, now + blend + hold);
                self.title();
            }
            Err(e) => {
                log::warn!("{e}");
                self.failures += 1;
                if self.failures > 10 {
                    return Err(format!("Ten presets in a row failed to load. Last error: {e}"));
                }
                self.player.failed();
            }
        }
        Ok(())
    }

    /// Windows resets the graphics driver after a hang or an update; start again on a new device.
    fn recover(&mut self) -> Res<()> {
        let mut result = Err(String::new());
        for _ in 0..10 {
            std::thread::sleep(Duration::from_secs(1));
            result = Stage::new(self.hwnd, &self.data);
            if result.is_ok() {
                break;
            }
        }
        self.stage = result?;
        self.transition = None;
        // shortcut: unsaved MilkPanel changes are lost here, keep `doc` if resets turn out common.
        // An effect that breaks the device soon after it starts would do so again.
        self.player.reload(self.last - self.started < 10.0);
        Ok(())
    }
}

fn find_or_add(files: &mut Vec<PathBuf>, path: PathBuf, added: impl FnOnce()) -> usize {
    let same = |p: &PathBuf| p.file_name() == path.file_name() && p.parent() == path.parent();
    files.iter().position(same).unwrap_or_else(|| {
        files.push(path);
        added();
        files.len() - 1
    })
}

/// Handles a key press, also MilkPanel's. Returns false for keys that do nothing here.
fn press(key: VIRTUAL_KEY) -> bool {
    if key != VK_M {
        return with_show(|s| s.key(key)).unwrap_or(false);
    }
    // Outside `with_show`, which the new window needs for itself. It stays above its owner.
    let owner = with_show(|s| if s.popped { s.hwnd } else { HWND(s.link.window as _) });
    if let Some(Err(e)) = owner.map(milkpanel::toggle) {
        log::warn!("MilkPanel: {e}");
    }
    true
}

fn run(link: Link) -> Res<()> {
    // Windows' file dialogs need this mode on the thread that opens them.
    init_com(COINIT_APARTMENTTHREADED);
    let root = &find_root()?;
    let settings = Settings::read(&root.join("settings.ini"));
    let list = settings.0.get("settings.startplaylist").map(|p| root.join(p)).filter(|p| p.is_file());
    let listed = list.and_then(|p| playlist::read(&p).ok()).unwrap_or_default();
    let mut files: Vec<_> = listed.iter().map(|l| root.join(l)).filter(|f| f.is_file()).collect();
    if files.is_empty() {
        files = list_presets(root, settings.num("settings.filtermilkfiles", 1.0) as i32)?;
    }
    let first = settings.0.get("settings.startpreset").map(|p| root.join(p));
    let first = first.filter(|p| p.is_file()).map(|f| find_or_add(&mut files, f, || ()));
    let on = |k: &str| settings.on(&format!("settings.{k}"));
    let sequential = on("sequentialpresetorder");
    let mut player = Player::new(sequential, on("presetlockonatstartup"), on("norepeatpreset"));
    player.start(files.len(), first.or((sequential && !listed.is_empty()).then_some(0)));

    render::set_grid(settings.num("settings.meshsize", 64.0) as usize);
    let ex = if on("hideintaskbar") { WS_EX_TOOLWINDOW } else { WINDOW_EX_STYLE(0) };
    let hwnd = create_window(1280, 760, ex).map_err(|e| e.to_string())?;
    let screen = settings.num("settings.screennumber", 1.0) as usize;
    if screen > 1 {
        move_to_screen(hwnd, screen);
    }
    let data = root.join("Milkdrop3");
    let mut show = Show {
        link,
        hwnd,
        popped: false,
        root: root.to_path_buf(),
        player,
        files,
        stage: Stage::new(hwnd, &data)?,
        data,
        audio: None,
        sound: Sound::default(),
        panel: Panel::new(hwnd).map_err(|e| e.to_string())?,
        info: String::new(),
        info_at: None,
        name: "Loading".into(),
        t0: Instant::now(),
        last: 0.0,
        fps: 60.0,
        frame: 0.0,
        transition: None,
        started: 0.0,
        switch_at: f64::MAX,
        threshold: settings.num("settings.hardcutloudnessthresh", 2.5) * 2.0,
        settings,
        failures: 0,
        fullscreen: None,
        topmost: false,
        pinned: false,
        show_name: false,
        show_fps: false,
        path: PathBuf::new(),
        doc: None,
        undo: None,
        unsaved: false,
        edits: 0,
        shader: 0,
        message: None,
        cursor: POINT::default(),
        moved: Instant::now(),
        cursor_shown: true,
    };
    show.apply_settings(|_| true);
    if show.is_set("launchfilestart") {
        show.launch();
    }
    SHOW.set(Some(show));
    unsafe { SetTimer(Some(hwnd), 1, 10, None) };
    let result = message_loop(hwnd);
    drop(SHOW.take());
    result
}

fn message_loop(hwnd: HWND) -> Res<()> {
    let mut due = Instant::now();
    let mut drawn = due;
    loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if milkpanel::dialog_message(&msg) {
                continue;
            }
            let key = VIRTUAL_KEY(msg.wParam.0 as u16);
            let pressed = match msg.message {
                WM_QUIT => return Ok(()),
                WM_TIMER => continue, // This loop draws by itself.
                // Windows repeats a held key and marks the repeats with bit 30.
                WM_KEYDOWN | WM_SYSKEYDOWN if msg.lParam.0 & 1 << 30 != 0 => continue,
                WM_KEYDOWN if key != VK_RETURN => Some(key),
                WM_SYSKEYDOWN if key == VK_RETURN => Some(key),
                WM_LBUTTONDBLCLK if msg.hwnd == hwnd => Some(VK_F),
                _ => None,
            };
            if !pressed.is_some_and(press) {
                unsafe { DispatchMessageW(&msg) };
            }
        }
        for key in with_show(|s| std::mem::take(&mut s.link.lock().keys)).unwrap_or_default() {
            press(key);
        }
        let visible = with_show(|s| match s.frame() {
            Err(e) if s.stage.r.is_lost() => {
                log::warn!("graphics device lost: {e}");
                s.recover().map(|()| true)
            }
            r => r,
        });
        let visible = visible.unwrap_or(Ok(true))?;
        with_show(Show::report);
        if visible {
            drawn = Instant::now();
        } else {
            if drawn.elapsed() > Duration::from_secs(2) {
                with_show(|s| s.audio = None);
            }
            // Bassed ends this early when it wants a picture. Messages for MilkPanel do not.
            let wait = if milkpanel::is_open() { 10 } else { 50 };
            std::thread::park_timeout(Duration::from_millis(wait));
            continue;
        }
        let limit = with_show(|s| s.set("maxfps", 0.0)).unwrap_or(0.0);
        if limit >= 1.0 {
            // The monitor's own pace may differ a little; leave a millisecond to it.
            let now = Instant::now();
            due = (due + Duration::from_secs_f64(1.0 / limit)).max(now);
            std::thread::sleep((due - now).saturating_sub(Duration::from_millis(1)));
        }
    }
}

/// Needs the presets and a graphics card. Never shows a window.
#[test]
fn bassed_gets_pictures_of_the_size_it_wants() {
    if find_root().is_err() {
        return;
    }
    let ctx = egui::Context::default();
    let mut v = Visuals::start(ctx.clone(), 0, |_| {});
    let wait_for = |v: &mut Visuals, size: Vec2, done: &dyn Fn(&Visuals) -> bool| {
        let start = Instant::now();
        while !done(v) {
            v.picture(&ctx, size);
            v.end_frame();
            assert_eq!(v.status().problem, None);
            assert!(start.elapsed() < Duration::from_secs(60), "{:?}", v.status().info);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let size = |v: &Visuals| v.texture.as_ref().map(|t| t.resolution());
    wait_for(&mut v, Vec2::new(640.0, 360.0), &|v| size(v) == Some([640, 360]) && !v.status().info.contains("Loading"));
    v.press(VK_L);
    v.press(VK_H);
    wait_for(&mut v, Vec2::new(3840.0, 2160.0), &|v| size(v) == Some([2560, 1440]) && v.status().on.contains(&VK_L));
    // Nobody looks: nothing is drawn.
    v.end_frame();
    std::thread::sleep(Duration::from_millis(200));
    assert!(v.shared.lock().unwrap().picture.is_none());
}

#[test]
fn settings_change_one_line_and_keep_the_rest() {
    let path = std::env::temp_dir().join(format!("milkdrop-rs-test-{}.ini", std::process::id()));
    std::fs::write(&path, "[settings]\r\nMaxFPS=144\r\nOther=a b\r\n\r\n[transitions]\r\nzoom=1\r\n").unwrap();
    let mut s = Settings::read(&path);
    s.write("settings", "MaxFPS", "60").unwrap();
    s.write("transitions", "side", "1").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text, "[settings]\r\nMaxFPS=60\r\nOther=a b\r\n\r\n[transitions]\r\nzoom=1\r\nside=1\r\n");
    assert_eq!(Settings::read(&path).0, s.0);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn hard_cuts_follow_the_mode() {
    assert_eq!(hard_cut(0, [9.0; 3]), None);
    assert_eq!(hard_cut(1, [1.6, 0.0, 0.0]), Some(0.2));
    assert_eq!([hard_cut(4, [0.0, 0.0, 3.0]), hard_cut(4, [0.0, 0.0, 9.0])], [Some(3.0), Some(0.0)]);
    assert_eq!(hard_cut(5, [9.0, 9.0, 2.0]), None);
}
